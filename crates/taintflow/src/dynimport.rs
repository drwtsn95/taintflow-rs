//! Dynamic import (`Options::dynamic_import`): `import(spec[, opts])` is
//! syntax, so instrumentation cannot observe it; it becomes a call of a
//! global helper that resolves the specifier and imports it:
//!
//! - classic script: `<helper>(spec, opts, "<scriptUrl>")`;
//! - module: `<helper>(import.meta.resolve(spec), opts)`.
//!
//! `opts` is the second argument as written, or the identifier `undefined`
//! when there is none (the helper tells `import(spec)` from
//! `import(spec, opts)` by `opts === undefined`). The call is then
//! instrumented as any other call.
//!
//! A pre-pass on the program as parsed, after the source markers and the
//! coercion methods. It also runs on a program that is already transformed
//! (as lowering does). Phased imports (`import.source(…)`,
//! `import.defer(…)`) are left as they are. A spread argument
//! (`import(...a)`, which the parser accepts) is a parse error, as the
//! parser's own for `import()` with no or three arguments.

use swc_core::atoms::Atom;
use swc_core::common::{BytePos, SourceMap, Span, DUMMY_SP};
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{VisitMut, VisitMutWith};

use crate::Error;

/// Message of the parse error for a spread argument (the parser's for a
/// wrong number of arguments).
const ARGUMENTS: &str = "`import()` requires exactly one or two arguments";

/// Checks the helper name: an identifier that can name a global (as the
/// runtime name), other than the runtime's `runtime`.
pub(crate) fn check_helper(name: &str, runtime: &str) -> Result<(), String> {
    taintflow_transform::check_global_name(name, "dynamic import helper", "the helper")?;
    if name == runtime {
        return Err(format!("invalid dynamic import helper {name:?}: the runtime name"));
    }
    Ok(())
}

/// Rewrites every `import(…)` of `program`: `script_url` is the third
/// argument in a classic script; in a module the specifier is resolved
/// with `import.meta.resolve` instead. Fails on a spread argument (the
/// first one in the source).
pub(crate) fn pre_pass(cm: &SourceMap, program: &mut Program, helper: &str, script_url: &str) -> Result<(), Error> {
    let script_url = matches!(program, Program::Script(_)).then(|| Atom::from(script_url));
    let mut v = DynImport { helper: helper.into(), script_url, spread: None };
    program.visit_mut_with(&mut v);
    match v.spread {
        Some(lo) => {
            let loc = cm.lookup_char_pos(lo);
            Err(Error::Parse { message: ARGUMENTS.into(), line: loc.line as u32, column: loc.col.0 as u32 })
        }
        None => Ok(()),
    }
}

struct DynImport {
    helper: Atom,
    script_url: Option<Atom>,
    /// Start of the first `import(…)` with a spread argument.
    spread: Option<BytePos>,
}

fn arg(expr: Expr) -> ExprOrSpread {
    ExprOrSpread { spread: None, expr: Box::new(expr) }
}

fn ident(sym: Atom, span: Span) -> Expr {
    Expr::Ident(Ident::new_no_ctxt(sym, span))
}

/// `import.meta.resolve(spec)`
fn resolve(spec: ExprOrSpread) -> Expr {
    use swc_core::common::Spanned;
    let span = spec.expr.span();
    let meta = Expr::MetaProp(MetaPropExpr { span: DUMMY_SP, kind: MetaPropKind::ImportMeta });
    let callee = MemberExpr { span: DUMMY_SP, obj: Box::new(meta), prop: MemberProp::Ident(IdentName::new("resolve".into(), DUMMY_SP)) };
    Expr::Call(CallExpr { span, callee: Callee::Expr(Box::new(Expr::Member(callee))), args: vec![spec], ..Default::default() })
}

impl VisitMut for DynImport {
    fn visit_mut_call_expr(&mut self, call: &mut CallExpr) {
        call.visit_mut_children_with(self);
        let Callee::Import(Import { span: keyword, phase: ImportPhase::Evaluation }) = &call.callee else { return };
        let keyword = *keyword;
        // The parser refuses no or three arguments, not a spread one.
        if call.args.iter().any(|a| a.spread.is_some()) {
            self.spread = Some(self.spread.map_or(call.span.lo, |lo| lo.min(call.span.lo)));
            return;
        }
        if !(1..=2).contains(&call.args.len()) {
            return;
        }
        let mut args = std::mem::take(&mut call.args).into_iter();
        let spec = args.next().expect("one argument");
        let opts = args.next().unwrap_or_else(|| arg(ident("undefined".into(), DUMMY_SP)));
        call.args = match &self.script_url {
            Some(url) => vec![spec, opts, arg(Expr::Lit(Lit::Str(Str { span: DUMMY_SP, value: url.clone().into(), raw: None })))],
            None => vec![arg(resolve(spec)), opts],
        };
        call.callee = Callee::Expr(Box::new(ident(self.helper.clone(), keyword)));
    }
}
