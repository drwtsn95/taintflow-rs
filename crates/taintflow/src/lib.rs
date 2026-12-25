//! The taintflow instrumentation pipeline (v1 steps):
//! parse → ES5 lowering (+ inline helpers) → `a op= b` → taintflow pass →
//! compact code + sourcemap v3 → optional `try {…} catch` wrapper.

use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::sync::Lrc;
use swc_core::common::{FileName, Globals, Mark, SourceMap, GLOBALS};
use swc_core::ecma::transforms::base::{fixer::fixer, resolver};

mod emit;
mod lower;
#[cfg(feature = "json")]
pub mod options;
mod parse;
mod stack;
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
    /// if it began with `"use strict"`, for `strict_descriptions` and
    /// `direct_eval` (the text gets no directive).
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

    // Pre-pass options.

    // Post-pass options.

    // Source options.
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
            // Pre-pass options.
            // Post-pass options.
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
/// [`Options::for_in`]).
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
    // Pre-pass options.
    // Post-pass options.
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
    Ok(config)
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
    GLOBALS.set(&Globals::new(), || {
        let cm: Lrc<SourceMap> = Default::default();
        let fm = cm.new_source_file(Lrc::new(FileName::Custom(opts.filename.clone())), source);
        // Comments of the input are only needed to detect the marker.
        let input_comments = SingleThreadedComments::default();
        let mut program = match stage("parse", || parse::parse(&cm, &fm, opts.source_type, &input_comments, max_nesting, opts.strict_context)) {
            Ok(p) => p,
            Err(e) => return reply.send(Err(e)),
        };
        let transformed = taintflow_transform::is_transformed(&input_comments, &program);
        // What the taint pass needs from the source (strictness), before lowering.
        let facts = taintflow_transform::SourceFacts::of(&program, &taint);
        drop(input_comments);

        // Pre-passes (on the source as parsed).

        // Comments created by the passes (`/*#__PURE__*/`, the marker added by
        // `taint_pass`) are not printed: the output carries no comment but the
        // marker, which `emit` writes first (it must precede inlined helpers).
        let comments = SingleThreadedComments::default();
        let unresolved_mark = Mark::new();
        let top_level_mark = Mark::new();
        stage("resolver", || program.mutate(resolver(unresolved_mark, top_level_mark, false)));
        if opts.lowering == Lowering::Es5 {
            lower::lower(&mut program, unresolved_mark, top_level_mark, &comments, taint.direct_eval);
        }
        // Post-passes (on the lowered program, before instrumentation).

        // Already transformed: Babel's taintflow plugin `stop()`s the whole
        // merged traversal, the assignments visitor included.
        if !transformed {
            stage("assignments", || program.mutate(taintflow_transform::assignments_pass(unresolved_mark)));
            stage("taint", || program.mutate(taintflow_transform::taint_pass(&comments, unresolved_mark, &taint, &facts)));
        }
        stage("fixer", || program.mutate(fixer(None)));
        reply.send(emit::emit(&cm, &mut program, opts, limit));
        // The caller has its result: the AST is freed after that.
        stage("drop", || drop(program));
    })
}
