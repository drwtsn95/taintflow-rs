//! The taintflow instrumentation pipeline (v1 steps):
//! parse → ES5 lowering (+ inline helpers) → (classic scripts,
//! `helper_suffix`) suffix of generated top-level names → `a op= b` →
//! taintflow pass →
//! compact code + sourcemap v3 → optional `try {…} catch` wrapper.

use std::collections::BTreeSet;

use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::sync::Lrc;
use swc_core::common::{FileName, Globals, Mark, SourceMap, SyntaxContext, GLOBALS};
use swc_core::ecma::ast::Program;
use swc_core::ecma::transforms::base::{fixer::fixer, resolver};

// A transform that runs out of its work budget is stopped by unwinding
// (`swc_ecma_compat_es2015::work_budget`), and panics are answered as errors
// (`stack`): neither works with `panic = "abort"`.
#[cfg(panic = "abort")]
compile_error!("taintflow requires panic = \"unwind\"");

mod coerce;
mod dynimport;
mod emit;
mod lower;
mod markers;
#[cfg(feature = "json")]
pub mod options;
mod parse;
mod stack;
mod suffix;
mod timing;

#[cfg(feature = "stage-timings")]
pub use timing::take_stage_timings;
use timing::stage;

/// How the source is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceType {
    Script,
    Module,
}

/// Syntax lowering applied before instrumentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lowering {
    /// `@babel/preset-env` `{modules:false}` without targets: everything down to ES5.
    Es5,
    /// No lowering and no helpers (contract tests, input that is already ES5).
    None,
}

/// Construct with [`Options::new`] (fields may be added after v1), then set
/// the public fields.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Options {
    pub source_type: SourceType,
    /// `sources[0]` of the sourcemap.
    pub filename: String,
    pub lowering: Lowering,
    pub source_map: bool,
    /// Wraps the output in `try {…\n} catch(e) {console.log(e.stack);}`.
    pub wrap_try_catch: bool,
    /// Maximum length of `Output::code` in bytes; longer output fails with
    /// [`Error::Limit`]. Enforced while the code is generated, so work stops
    /// (and memory stays bounded) as soon as the budget is exceeded.
    pub max_output_bytes: Option<usize>,
    /// Maximum length of the generated program relative to the length of
    /// the source (both in UTF-8 bytes): `Output::code` without the parts
    /// every output has (hashbang line, marker comment, `try`/`catch`
    /// wrapper) may be at most `floor(ratio × len)` bytes, so an empty
    /// source passes any ratio. Must be finite and non-negative. Combined
    /// with `max_output_bytes`, both apply. The source map is not counted.
    pub max_output_ratio: Option<f64>,

    // Instrumentation options (the taint pass).
    /// Name of the runtime global in the generated code; `None` is
    /// `taintflow`. Must be an identifier that is not a reserved word nor
    /// one of `taintflow_transform::RESERVED_RUNTIME_NAMES` (`arguments`,
    /// `eval`, …), else the transform fails with [`Error::Transform`]. When given (even as
    /// `taintflow`), members of the runtime object (`rt.x`, `rt.f(…)`,
    /// `new rt.C(…)`, with `rt` the identifier of that name) are not intercepted;
    /// without it every member expression is, as in v1.
    pub runtime_name: Option<String>,
    /// In strict code (module code; a script, function or arrow with a
    /// `"use strict"` directive; class bodies, decided on the source as
    /// ECMAScript does), the description of every member expression and of
    /// every `delete` gets a last property `strict: true`.
    pub strict_descriptions: bool,
    /// A direct eval (`eval(a, …)`, the callee the identifier `eval` with no
    /// binding in scope) is not intercepted, so it stays direct and sees the
    /// caller's scope: it becomes `eval(rt.prepareEval(a, …))`, the
    /// arguments instrumented. `eval()` is kept; `eval?.(x)`, `(0, eval)(x)`
    /// and a bound `eval` are ordinary calls. In strict code (decided as for
    /// `strict_descriptions`) the call is `rt.prepareEvalStrict(a, …)`.
    pub direct_eval: bool,
    /// The program runs in a strict context: all of it is strict code, as
    /// if it began with `"use strict"`, for `strict_descriptions`,
    /// `direct_eval` and lowering (no Annex B.3.3 `var` for a function
    /// declared in a block; the text gets no directive).
    pub strict_context: bool,
    /// An assignment to the global `location` (`location = v`, also the
    /// lowered compound forms, the identifier with no binding in scope)
    /// becomes `rt.assignLocation(v)`, `v` instrumented; the runtime assigns
    /// and returns `v`. With [`Options::classic_script`] a top-level
    /// `var location` is the global (`var location = v` becomes
    /// `rt.assignLocation(v);`). A bound `location` and member targets
    /// (`window.location = v`, intercepted as usual) are unchanged.
    pub assign_location: bool,
    /// The source is a real classic script of a page (inline without
    /// `type=module`, or loaded over the network), so with
    /// `assign_location` its top-level `var location` is the global. Never
    /// for eval code, `new Function` bodies, handlers or modules: there it
    /// is a binding (the default).
    pub classic_script: bool,
    /// A `for (k in o)` loop enumerates the object a taint wrapper stands
    /// for, its keys tainted like the object: `{ const $o = o; for (const $k
    /// in rt.forInObject($o)) { k = rt.forInKey($o, $k); … } }` (`$o`, `$k`
    /// block-scoped `const`s with fresh names, also in ES5 output).
    pub for_in: bool,

    // Lowering options.
    /// preset-env plugins (names without `@babel/plugin-transform-`) left
    /// out of [`Lowering::Es5`], as Babel's `exclude`: `block-scoping` keeps
    /// `let`/`const` (block scoping still applies inside generator and async
    /// function bodies, which are lowered with regenerator); `function-name`
    /// leaves anonymous function expressions unnamed (the engine infers
    /// their `name` from the binding); `reserved-words` keeps identifiers
    /// spelled like ES3-only reserved words (`int`, `double`, …) instead of
    /// renaming them to `_int` etc. Another name fails the transform with
    /// [`Error::Transform`]. Each name is announced as
    /// `lowering-exclude:<name>` in [`FEATURES`].
    pub lowering_exclude: BTreeSet<String>,

    // Pre-pass options.
    /// Source markers for `Function.prototype.toString`: every function of
    /// the source gets `/*tf:<scriptId>:<start>:<end>*/` as the first thing
    /// in its body, `start..end` being the UTF-16 range of the function's
    /// text in `source` (of the class, for a class constructor; a class
    /// without a constructor gets the default one written out). `None`: no
    /// markers, the output carries no comment but the transformation marker.
    pub source_markers: Option<SourceMarkers>,
    /// Coercion methods: in every function that is the value of a key
    /// `toString`, `valueOf`, `toJSON` or `[Symbol.toPrimitive]` (object
    /// method or property, class method or property, right side of `=` to
    /// such a member; not getters or setters), each `return e` of its own
    /// body becomes `return rt.coercionResult(e)`, and the expression body of
    /// an arrow `rt.coercionResult(e)`, with `rt` the runtime name. Those
    /// calls are not instrumented. Not applied to a program that is already
    /// transformed.
    pub coercion_methods: bool,
    /// Dynamic import: every `import(spec[, opts])` becomes a call of the
    /// global `helper`, `helper(spec, opts, "<scriptUrl>")` in a script and
    /// `helper(spec, opts, import.meta.resolve)` in a module (the resolver,
    /// not called: the helper resolves), with `opts`
    /// the identifier `undefined` when the call has a single argument. The
    /// call is instrumented as any other. Also applied to a program that is
    /// already transformed. A spread argument (`import(...a)`) is an
    /// [`Error::Parse`]. `None`: `import(…)` stays as it is and is not
    /// intercepted (its arguments are not instrumented either).
    pub dynamic_import: Option<DynamicImport>,

    // Post-pass options.
    /// Classic scripts: appended to the name of every top-level binding of
    /// the output that is not a top-level binding of the source (inlined
    /// helpers, lowering temporaries, the `_t<n>` memo variables of compound
    /// assignments, block-scoped bindings hoisted to the top level), at its
    /// declaration and every reference, so that the scripts of one page do
    /// not share them; a top-level `let`/`const` that declares only such
    /// bindings becomes a `var`. Where the suffixed name is taken, `<name><n>`
    /// with the suffix (`n` = 2, 3, …). User bindings are never renamed
    /// (block-scoped ones hoisted by lowering count as generated, unless
    /// the source text contains `eval`).
    /// Ignored for modules. Must be a non-empty string of identifier-part
    /// characters (`$h1`, `_a7`, …), else [`Error::Transform`].
    pub helper_suffix: Option<String>,

    // Source options.
}

/// [`Options::source_markers`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceMarkers {
    /// Id of the source text in the markers: 1 to 64 characters of
    /// `[A-Za-z0-9_-]`, else the transform fails with [`Error::Transform`].
    pub script_id: String,
}

/// [`Options::dynamic_import`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DynamicImport {
    /// Name of the global helper: an identifier that is not a reserved word,
    /// one of `taintflow_transform::RESERVED_RUNTIME_NAMES` nor the runtime
    /// name (`taintflow` by default), else the transform fails with
    /// [`Error::Transform`].
    pub helper: String,
    /// URL of the script, the third argument of the helper in a script
    /// (the base of relative specifiers); not used in a module. Not checked.
    pub script_url: String,
}

impl DynamicImport {
    pub fn new(helper: impl Into<String>, script_url: impl Into<String>) -> Self {
        DynamicImport { helper: helper.into(), script_url: script_url.into() }
    }
}

impl SourceMarkers {
    pub fn new(script_id: impl Into<String>) -> Self {
        SourceMarkers { script_id: script_id.into() }
    }
}

impl Options {
    /// ES5 lowering, sourcemap on, no `try`/`catch` wrapper.
    pub fn new(source_type: SourceType, filename: impl Into<String>) -> Self {
        Options {
            source_type,
            filename: filename.into(),
            lowering: Lowering::Es5,
            source_map: true,
            wrap_try_catch: false,
            max_output_bytes: None,
            max_output_ratio: None,
            // Instrumentation options.
            runtime_name: None,
            strict_descriptions: false,
            direct_eval: false,
            strict_context: false,
            assign_location: false,
            classic_script: false,
            for_in: false,
            // Lowering options.
            lowering_exclude: BTreeSet::new(),
            // Pre-pass options.
            source_markers: None,
            coercion_methods: false,
            dynamic_import: None,
            // Post-pass options.
            helper_suffix: None,
            // Source options.
        }
    }
}

impl Default for Options {
    /// A script with an empty filename; see [`Options::new`].
    fn default() -> Self {
        Options::new(SourceType::Script, String::new())
    }
}

#[derive(Debug, Clone)]
pub struct Output {
    pub code: String,
    /// Sourcemap v3 JSON (`sources = [filename]`, no `sourcesContent`).
    pub map: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// `line` is 1-based, `column` 0-based (in chars), as in Babel.
    Parse { message: String, line: u32, column: u32 },
    /// The input cannot be instrumented; also input nested deeper than the
    /// parser's limit (message `input nesting too deep`).
    Transform(String),
    Internal(String),
    /// The output exceeds `Options::max_output_bytes` or
    /// `Options::max_output_ratio`.
    Limit(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Parse { message, line, column } => write!(f, "{message} ({line}:{column})"),
            Error::Transform(m) => write!(f, "transform error: {m}"),
            Error::Internal(m) => write!(f, "internal error: {m}"),
            Error::Limit(m) => write!(f, "limit exceeded: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Crate version (the version of every crate of the workspace).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What this build supports, for clients that negotiate capabilities
/// (the `serve` handshake of the CLI): source types, `source-map`,
/// `wrap-try-catch`, `output-limit` (`max_output_bytes`/`_ratio`), then one
/// entry per option (`runtime-name`: [`Options::runtime_name`],
/// `strict-descriptions`: [`Options::strict_descriptions`],
/// `direct-eval`: [`Options::direct_eval`], `direct-eval-strict`:
/// `prepareEvalStrict` in strict code and [`Options::strict_context`],
/// `assign-location`: [`Options::assign_location`],
/// `assign-location-classic`: [`Options::classic_script`], `for-in`:
/// [`Options::for_in`],
/// `source-markers`: [`Options::source_markers`], `coercion-methods`:
/// [`Options::coercion_methods`], `dynamic-import`:
/// [`Options::dynamic_import`]; `dynamic-import-resolver`: its module form
/// passes `import.meta.resolve` itself;
/// `isolate-helpers`: [`Options::helper_suffix`]).
pub const FEATURES: &[&str] = &[
    "script",
    "module",
    "source-map",
    "wrap-try-catch",
    "output-limit",
    // Instrumentation options.
    "runtime-name",
    "strict-descriptions",
    "direct-eval",
    "direct-eval-strict",
    "assign-location",
    "assign-location-classic",
    "for-in",
    // Lowering options.
    "lowering-exclude:block-scoping",
    "lowering-exclude:function-name",
    "lowering-exclude:reserved-words",
    // Pre-pass options.
    "source-markers",
    "coercion-methods",
    "dynamic-import",
    "dynamic-import-resolver",
    // Post-pass options.
    "isolate-helpers",
    // Source options.
];

/// Instruments `source` for taint analysis.
///
/// Runs on a dedicated big-stack thread (deeply nested input recurses deeply
/// in every pass; see `stack`); a panic becomes `Error::Internal`.
pub fn transform(source: &str, opts: &Options) -> Result<Output, Error> {
    // Checked here: invalid options fail without starting a job.
    output_limit(opts, source.len())?;
    taint_config(opts)?;
    check_pre_passes(opts)?;
    lower_exclude(opts)?;
    helper_suffix(opts)?;
    let reuse = source.len() <= stack::REUSE_MAX;
    // The source file owns its text anyway: one copy, made here.
    let source = source.to_string();
    let opts = opts.clone();
    stack::run_big_stack(reuse, move |max_nesting, reply| transform_inner(source, &opts, max_nesting, reply))
}

/// Calibration of the nesting limit (`examples/depth_calibrate.rs`):
/// [`transform`] on a new thread with a stack of `stack_size` bytes and the
/// given parser nesting limit. Not for production use: a stack too small
/// for the limit overflows.
#[cfg(feature = "calibrate")]
#[doc(hidden)]
pub fn transform_on_stack(source: &str, opts: &Options, stack_size: usize, max_nesting: u32) -> Result<Output, Error> {
    let source = source.to_string();
    let opts = opts.clone();
    stack::run_on_stack(stack_size, move |reply| transform_inner(source, &opts, max_nesting, reply))
}

/// Nesting limit of the parser: input that nests deeper (counted per
/// statement, assignment/unary expression, operand of a binary operator,
/// step of a member/call chain, `else if`, binding pattern) fails with
/// `Error::Transform("input nesting too deep")` instead of overflowing the
/// stack. Babel fails with a stack overflow far earlier (a few hundred to a
/// few thousand levels on Node's default stack).
pub const MAX_NESTING: u32 = stack::MAX_NESTING;

/// Statements nested deeper than this (each statement, block or function
/// body inside another one is a level) fail the same way: some SWC passes
/// take time quadratic in that depth.
pub const MAX_STATEMENT_NESTING: u32 = stack::MAX_STATEMENT_NESTING;

/// Bytes of `fm` that are neither whitespace nor in a comment: what the work
/// budget grows with (`stack::lowering_work`), so that padding the input
/// with comments or blank space does not buy budget.
fn significant_len(fm: &swc_core::common::SourceFile, comments: &SingleThreadedComments) -> usize {
    let src = fm.src.as_bytes();
    let solid = |b: &[u8]| b.iter().filter(|c| !c.is_ascii_whitespace()).count();
    let (leading, trailing) = comments.borrow_all();
    let in_comments: usize = leading
        .values()
        .chain(trailing.values())
        .flatten()
        .map(|c| {
            let lo = (c.span.lo.0.saturating_sub(fm.start_pos.0) as usize).min(src.len());
            let hi = (c.span.hi.0.saturating_sub(fm.start_pos.0) as usize).clamp(lo, src.len());
            solid(&src[lo..hi])
        })
        .sum();
    solid(src).saturating_sub(in_comments)
}

/// The output limits for a source of `source_len` bytes.
fn output_limit(opts: &Options, source_len: usize) -> Result<emit::Limit, Error> {
    let body = match opts.max_output_ratio {
        Some(r) if !(r.is_finite() && r >= 0.0) => {
            return Err(Error::Transform(format!("invalid max_output_ratio {r}")));
        }
        // Saturating conversion; exact for any length a source can have.
        Some(r) => Some((r * source_len as f64).floor() as usize),
        None => None,
    };
    Ok(emit::Limit { total: opts.max_output_bytes, body })
}

/// The configuration of the taint pass for `opts`.
fn taint_config(opts: &Options) -> Result<taintflow_transform::TaintConfig, Error> {
    // Instrumentation options.
    let mut config = match &opts.runtime_name {
        Some(name) => taintflow_transform::TaintConfig::with_runtime_name(name).map_err(Error::Transform)?,
        None => taintflow_transform::TaintConfig::default(),
    };
    config.strict_descriptions = opts.strict_descriptions;
    config.direct_eval = opts.direct_eval;
    config.strict_context = opts.strict_context;
    config.assign_location = opts.assign_location;
    config.classic_script = opts.classic_script && opts.source_type == SourceType::Script;
    config.for_in = opts.for_in;
    // Pre-pass options.
    config.skip_coercion_results = opts.coercion_methods;
    Ok(config)
}

/// Checks the options of the pre-passes.
fn check_pre_passes(opts: &Options) -> Result<(), Error> {
    if let Some(m) = &opts.source_markers {
        markers::check_script_id(&m.script_id).map_err(Error::Transform)?;
    }
    if let Some(d) = &opts.dynamic_import {
        let runtime = opts.runtime_name.as_deref().unwrap_or(taintflow_transform::RUNTIME);
        dynimport::check_helper(&d.helper, runtime).map_err(Error::Transform)?;
    }
    Ok(())
}

/// The plugins [`lower::lower`] leaves out.
fn lower_exclude(opts: &Options) -> Result<lower::Exclude, Error> {
    lower::Exclude::from_names(&opts.lowering_exclude).map_err(Error::Transform)
}

/// The suffix of generated top-level bindings, if the program is a classic
/// script and one is given.
fn helper_suffix(opts: &Options) -> Result<Option<&str>, Error> {
    let Some(s) = &opts.helper_suffix else { return Ok(None) };
    suffix::check_suffix(s).map_err(Error::Transform)?;
    Ok((opts.source_type == SourceType::Script).then_some(s.as_str()))
}

fn transform_inner(source: String, opts: &Options, max_nesting: u32, reply: &mut stack::Reply<Output>) {
    let limit = match output_limit(opts, source.len()) {
        Ok(l) => l,
        Err(e) => return reply.send(Err(e)),
    };
    let taint = match taint_config(opts) {
        Ok(c) => c,
        Err(e) => return reply.send(Err(e)),
    };
    if let Err(e) = check_pre_passes(opts) {
        return reply.send(Err(e));
    }
    let exclude = match lower_exclude(opts) {
        Ok(e) => e,
        Err(e) => return reply.send(Err(e)),
    };
    let helper_suffix = match helper_suffix(opts) {
        Ok(s) => s,
        Err(e) => return reply.send(Err(e)),
    };
    // The source file drops a BOM; offsets into the source count it.
    let bom = source.starts_with('\u{feff}');
    GLOBALS.set(&Globals::new(), || {
        let cm: Lrc<SourceMap> = Default::default();
        // Before the source's file (see `markers`).
        let mut markers = opts.source_markers.as_ref().map(|_| markers::Markers::new(&cm, &source));
        let fm = cm.new_source_file(Lrc::new(FileName::Custom(opts.filename.clone())), source);
        if let Some(m) = &mut markers {
            m.source_file_added(fm.start_pos);
        }
        // Comments of the input are only needed to detect the marker.
        let input_comments = SingleThreadedComments::default();
        let mut program = match stage("parse", || parse::parse(&cm, &fm, opts.source_type, &input_comments, max_nesting, opts.strict_context)) {
            Ok(p) => p,
            Err(e) => return reply.send(Err(e)),
        };
        let transformed = taintflow_transform::is_transformed(&input_comments, &program);
        let significant = significant_len(&fm, &input_comments);
        // What the taint pass needs from the source (strictness), before
        // the pre-passes and lowering.
        let facts = taintflow_transform::SourceFacts::of(&program, &taint);

        // Pre-passes (on the source as parsed).
        // Source markers: skipped when already transformed (the markers
        // the program carries are kept instead).
        if let (Some(m), Some(opt)) = (&mut markers, &opts.source_markers) {
            stage("markers", || match transformed {
                false => markers::pre_pass(m, &fm, &mut program, &opt.script_id, bom),
                true => markers::kept(m, &input_comments, &fm),
            });
        }
        drop(input_comments);
        // Coercion methods: skipped when already transformed.
        if opts.coercion_methods && !transformed {
            let runtime = opts.runtime_name.as_deref().unwrap_or(taintflow_transform::RUNTIME);
            stage("coercion", || coerce::pre_pass(&mut program, runtime, markers.as_mut()));
        }
        // Dynamic import: also when already transformed. The form is that of
        // the program as parsed (script or module).
        if let Some(d) = &opts.dynamic_import {
            if let Err(e) = stage("dynamic_import", || dynimport::pre_pass(&cm, &mut program, &d.helper, &d.script_url)) {
                return reply.send(Err(e));
            }
        }

        // Comments created by the passes (`/*#__PURE__*/`, the marker added by
        // `taint_pass`) are not printed: the output carries no comment but the
        // marker, which `emit` writes first (it must precede inlined helpers).
        let comments = SingleThreadedComments::default();
        let unresolved_mark = Mark::new();
        let top_level_mark = Mark::new();
        stage("resolver", || program.mutate(resolver(unresolved_mark, top_level_mark, false)));
        // Direct `eval` code may name the source's block-scoped bindings that
        // lowering hoists to the top level: those keep their names (the text
        // test is a cheap superset of "has an `eval` reference").
        let keep = match helper_suffix {
            Some(_) if fm.src.contains("eval") => stage("helper_suffix", || suffix::source_bindings(&program)),
            _ => Default::default(),
        };
        if opts.lowering == Lowering::Es5
            && lower::lower(&mut program, unresolved_mark, top_level_mark, &comments, significant, taint.direct_eval, opts.strict_context, exclude)
                .is_err()
        {
            // Too much quadratic work (`stack::lowering_work`), as deep
            // nesting causes; the output would be wrong.
            reply.send(Err(Error::Transform(parse::TOO_DEEP.into())));
            stage("drop", || drop(program));
            return;
        }
        // Post-passes (on the lowered program, before instrumentation; the
        // `a op= b` lowering names its top-level temporaries with the suffix
        // itself).
        if let (Some(sfx), Program::Script(script)) = (helper_suffix, &mut program) {
            let user = SyntaxContext::empty().apply_mark(top_level_mark);
            stage("helper_suffix", || suffix::isolate(script, user, sfx, &keep));
        }
        drop(keep);
        // Already transformed: Babel's taintflow plugin `stop()`s the whole
        // merged traversal, the assignments visitor included.
        if !transformed {
            let temps = helper_suffix.map(String::from);
            stage("assignments", || program.mutate(taintflow_transform::assignments_pass_with_suffix(unresolved_mark, temps)));
            stage("taint", || program.mutate(taintflow_transform::taint_pass(&comments, unresolved_mark, &taint, &facts)));
        }
        stage("fixer", || program.mutate(fixer(None)));
        if let Some(m) = &mut markers {
            stage("markers_place", || m.place(&mut program));
            if let Err(e) = m.check() {
                return reply.send(Err(Error::Transform(e)));
            }
        }
        reply.send(emit::emit(&cm, &mut program, opts, limit, markers.as_ref()));
        // The caller has its result: the AST is freed after that.
        stage("drop", || drop(program));
    })
}
