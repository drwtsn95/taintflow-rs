//! Release of conditions (Babel `interception/NodeReleaser.ts`):
//! `test` → `RT.Flow.of(test).release()`. The test is not wrapped by `E()`.

use swc_core::common::{SyntaxContext, DUMMY_SP};
use swc_core::ecma::ast::*;

use crate::RUNTIME;

pub(crate) fn release(rt_ctxt: SyntaxContext, test: &mut Box<Expr>) {
    let rt: Expr = Ident::new(RUNTIME.into(), DUMMY_SP, rt_ctxt).into();
    let prop = |obj: Expr, name: &str| -> Expr {
        MemberExpr {
            span: DUMMY_SP,
            obj: Box::new(obj),
            prop: MemberProp::Ident(IdentName::new(name.into(), DUMMY_SP)),
        }
        .into()
    };
    let call = |callee: Expr, args: Vec<ExprOrSpread>| -> Expr {
        CallExpr {
            span: DUMMY_SP,
            ctxt: SyntaxContext::empty(),
            callee: Callee::Expr(Box::new(callee)),
            args,
            type_args: None,
        }
        .into()
    };
    let inner = std::mem::take(test);
    let of = call(prop(prop(rt, "Flow"), "of"), vec![(*inner).into()]);
    **test = call(prop(of, "release"), vec![]);
}
