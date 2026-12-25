//! SWC port of the taintflow Babel instrumentation plugin.
//!
//! `taint_pass` implements the taintflow runtime contract (see README): interception of
//! expressions, release of conditions and the transformation marker.

use swc_core::atoms::Atom;
use swc_core::common::{comments::Comments, Mark};
use swc_core::ecma::ast::{EsReserved, Ident, Pass, Program};
use swc_core::ecma::visit::VisitMutWith;

mod assignments;
mod intercept;
mod is_static;
mod marker;
mod release;
mod strict;

pub use assignments::assignments_pass;
pub use strict::StrictCode;

#[cfg(feature = "test-util")]
pub mod test_util;

/// Default name of the runtime global the instrumented code talks to.
pub const RUNTIME: &str = "taintflow";

/// Configuration of [`taint_pass`]. Fields may be added: start from
/// [`TaintConfig::default`] (the v1 behaviour) and set fields.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TaintConfig {
    // Instrumentation options.
    /// Name of the runtime global in the generated code (`intercept`,
    /// `Identifier`, `RValue`, `Flow.of(…).release()`). Must be a valid
    /// identifier ([`check_runtime_name`]). User references to any name,
    /// `taintflow` included, are instrumented as usual.
    pub runtime_name: Atom,
    /// Members of the runtime object are left alone: a member expression whose
    /// object is an identifier named `runtime_name` (`rt.x`, `rt[k]`, also as
    /// an assignment target; matched by name, as the reference plugin does)
    /// is not intercepted, nor is a call or `new` of such a member
    /// (`rt.f(a)`, `new rt.C(a)`; the arguments are).
    pub skip_runtime_members: bool,
    /// Calls `rt.coercionResult(…)` (`rt` an identifier named
    /// `runtime_name`, matched by name) are not intercepted, nor is their
    /// callee; the arguments are. What the coercion-methods pre-pass
    /// generates; implied by `skip_runtime_members`.
    pub skip_coercion_results: bool,
    /// In strict code, the description of a member expression, and of a
    /// `delete`, gets a last property `strict: true` (the runtime then fails
    /// like the strict original, e.g. on an assignment to a frozen object).
    /// Strictness is that of the source ([`StrictCode`], via [`SourceFacts`]).
    pub strict_descriptions: bool,
    /// A direct eval (a call whose callee is the identifier `eval` with no
    /// binding in scope, also parenthesised) is not intercepted, which would
    /// make it an indirect eval: `eval(a, …)` becomes
    /// `eval(RT.prepareEval(a, …))`, its arguments instrumented, and
    /// `eval()` is kept. `eval?.(x)`, `(0, eval)(x)` and a bound `eval` are
    /// ordinary calls. In strict code (as for `strict_descriptions`) the
    /// runtime function is `prepareEvalStrict` instead.
    pub direct_eval: bool,
    /// The program runs in a strict context: it is strict code as a whole,
    /// as if it began with `"use strict"` (no directive is added). Matters
    /// only with `strict_descriptions` or `direct_eval`.
    pub strict_context: bool,
    /// An assignment `location = v` to the identifier `location` with no
    /// binding in scope (the global, which navigates and cannot be hooked at
    /// run time) becomes `RT.assignLocation(v)`, `v` instrumented; the
    /// runtime does the assignment and returns `v`, the value of the
    /// expression. With [`TaintConfig::classic_script`], a top-level
    /// `var location` is the global too: `var location = v` becomes
    /// `RT.assignLocation(v);`, other declarators kept as `var`s.
    /// Compound assignments arrive lowered by
    /// [`assignments_pass`] (`location = location + x`). A bound `location`,
    /// member targets (`window.location = v`, intercepted as usual) and
    /// other targets (patterns, `location++`, `for (location in o)`) are
    /// unchanged; with [`TaintConfig::for_in`] a `for (location in o)` head
    /// becomes an assignment of the key, which goes through
    /// `RT.assignLocation` too.
    pub assign_location: bool,
    /// The program (a [`Program::Script`]) is a real classic script of a
    /// page: its top-level `var location` declares nothing new in a browser
    /// (the global object's own `location` is unforgeable), so with
    /// `assign_location` it is the global `location`. Not for eval code
    /// (strict eval has its own variables, sloppy eval in a function puts
    /// them in the function), `new Function` bodies, handlers, or modules
    /// parsed as scripts: there a top-level `var location` is a binding,
    /// as without this flag.
    pub classic_script: bool,
    /// A `for (LEFT in RIGHT) BODY` loop enumerates the object a wrapper
    /// stands for, and its keys carry the object's taint:
    /// `{ const $o = RIGHT; for (const $k in RT.forInObject($o)) { LEFT =
    /// RT.forInKey($o, $k); BODY } }`, on exit (RIGHT and BODY are
    /// instrumented already). A declaration head keeps its kind inside the
    /// loop (`var k = RT.forInKey($o, $k)`); any other head is assigned. The
    /// labels of the loop stay on it, the block wraps the outermost label.
    /// The temporaries are block-scoped `const`s with names unused in the
    /// program (`_tfForInObject`, `_tfForInKey`, then numbered).
    pub for_in: bool,
}

impl Default for TaintConfig {
    /// Runtime `taintflow`, every member expression intercepted.
    fn default() -> Self {
        TaintConfig {
            runtime_name: RUNTIME.into(),
            skip_runtime_members: false,
            skip_coercion_results: false,
            strict_descriptions: false,
            direct_eval: false,
            strict_context: false,
            assign_location: false,
            classic_script: false,
            for_in: false,
        }
    }
}

impl TaintConfig {
    /// The runtime under `name`, its members not intercepted: what an
    /// explicitly given runtime name means (also when it is `taintflow`).
    pub fn with_runtime_name(name: &str) -> Result<Self, String> {
        check_runtime_name(name)?;
        Ok(TaintConfig { runtime_name: name.into(), skip_runtime_members: true, ..TaintConfig::default() })
    }
}

/// Names that are identifiers but cannot hold the runtime: `arguments`
/// (inside a function it is that function's arguments object), `eval`
/// (`eval.intercept` would not be the runtime's, and a direct eval is a
/// special form), the non-writable globals `undefined`, `NaN`, `Infinity`,
/// and `globalThis` (every `globalThis.x` of the code would count as a
/// runtime member and go uninstrumented).
pub const RESERVED_RUNTIME_NAMES: &[&str] = &["arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"];

/// Whether `name` can name the runtime: an IdentifierName (no escapes) that
/// is not a reserved word, also in strict code and modules (`let`, `yield`,
/// `await`, …; `null`, `true` and `false` are reserved too), nor one of
/// [`RESERVED_RUNTIME_NAMES`].
pub fn check_runtime_name(name: &str) -> Result<(), String> {
    check_global_name(name, "runtime name", "the runtime")
}

/// [`check_runtime_name`] for another global the generated code refers to
/// (`what` names it in messages, `held` is what it holds).
pub fn check_global_name(name: &str, what: &str, held: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ident = chars.next().is_some_and(Ident::is_valid_start) && chars.all(Ident::is_valid_continue);
    if !ident {
        return Err(format!("invalid {what} {name:?}: not an identifier"));
    }
    let atom = Atom::from(name);
    if atom.is_reserved() || atom.is_reserved_in_strict_mode(true) {
        return Err(format!("invalid {what} {name:?}: a reserved word"));
    }
    if RESERVED_RUNTIME_NAMES.contains(&name) {
        return Err(format!("invalid {what} {name:?}: a global that cannot hold {held}"));
    }
    Ok(())
}

/// Text of the block comment marking a transformed program
/// (emitted as `/* taintflow:transformed */`).
pub const MARKER: &str = " taintflow:transformed ";

/// Whether the program already carries the marker among the leading comments
/// of its top-level statements (Babel `Program.enter` → `stop()`).
pub fn is_transformed(comments: &dyn Comments, program: &Program) -> bool {
    marker::is_transformed(comments, program)
}

/// What the taint pass needs to know about the source as parsed, before
/// lowering moved or dropped anything: computed with [`SourceFacts::of`] on
/// the program right after parsing, for the configuration it will run with.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SourceFacts {
    /// The strict parts of the source; `Some` with
    /// [`TaintConfig::strict_descriptions`] or [`TaintConfig::direct_eval`].
    strict: Option<StrictCode>,
}

impl SourceFacts {
    /// The facts `config` needs about `program`, which must be the program as
    /// parsed (no lowering, spans of the source).
    pub fn of(program: &Program, config: &TaintConfig) -> Self {
        let strict = config.strict_descriptions || config.direct_eval;
        SourceFacts { strict: strict.then(|| StrictCode::of_in(program, config.strict_context)) }
    }

    /// Declares where positions below the source stand in it (internal
    /// position -> original one), for passes that tagged spans of the
    /// program with such positions after [`SourceFacts::of`].
    pub fn unmark(&mut self, internal: impl IntoIterator<Item = (swc_core::common::BytePos, swc_core::common::BytePos)>) {
        if let Some(s) = &mut self.strict {
            s.unmark(internal.into_iter().collect());
        }
    }
}

/// The taintflow pass: interception + release + marker.
///
/// A program already carrying the marker among the leading comments of its
/// top-level statements is left untouched (Babel `Program.enter` → `stop()`).
///
/// `source`: [`SourceFacts::of`] the program before lowering, with the same
/// `config` (strictness read off the lowered program would be wrong where
/// lowering moved code, e.g. class heritage, computed keys, static members,
/// or dropped a directive). Panics if it was computed for a configuration
/// without [`TaintConfig::strict_descriptions`] and
/// [`TaintConfig::direct_eval`] and `config` has one of them.
pub fn taint_pass<'a>(
    comments: &'a dyn Comments,
    unresolved_mark: Mark,
    config: &'a TaintConfig,
    source: &'a SourceFacts,
) -> impl Pass + 'a {
    TaintPass { comments, unresolved_mark, config, source }
}

struct TaintPass<'a> {
    comments: &'a dyn Comments,
    unresolved_mark: Mark,
    config: &'a TaintConfig,
    source: &'a SourceFacts,
}

impl Pass for TaintPass<'_> {
    fn process(&mut self, program: &mut Program) {
        if marker::is_transformed(self.comments, program) {
            return;
        }
        let strict = match self.config.strict_descriptions || self.config.direct_eval {
            false => None,
            true => Some(
                self.source
                    .strict
                    .as_ref()
                    .expect("taint_pass: strict_descriptions and direct_eval need the SourceFacts of the source"),
            ),
        };
        let mut intercept = intercept::Intercept::new(self.unresolved_mark, self.config, strict);
        if self.config.for_in {
            intercept.collect_names(program);
        }
        if self.config.assign_location && self.config.classic_script {
            intercept.find_script_location(program);
        }
        program.visit_mut_with(&mut intercept);
        marker::add(self.comments, program);
    }
}
