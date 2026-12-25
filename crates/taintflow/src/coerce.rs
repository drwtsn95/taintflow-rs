//! Coercion methods (`Options::coercion_methods`): the results of the
//! methods the engine and natives call to turn an object into a primitive
//! or into JSON go through `<runtime>.coercionResult(…)`, which gives back
//! the plain value of a taint wrapper (a wrapper is an object: returned from
//! `toString` it makes the conversion throw, and `JSON.stringify` would
//! serialise it).
//!
//! A pre-pass on the program as parsed (after the source markers). A
//! coercion method is a function expression, arrow or method that is the
//! value of the key `toString`, `valueOf`, `toJSON` (an identifier or a
//! string, also a computed string literal) or `[Symbol.toPrimitive]`:
//!
//! - an object method (not a getter or setter) or an object property value;
//! - a class method (not a getter, setter or constructor; static or not) or
//!   a class property value;
//! - the right side of `=` to such a member (`o.toString = function …`,
//!   `o["valueOf"] = …`, `o[Symbol.toPrimitive] = …`).
//!
//! Each `return <arg>` of its own body (not of nested functions) becomes
//! `return <runtime>.coercionResult(<arg>)`; the expression body of an arrow
//! becomes `<runtime>.coercionResult(<body>)`. The calls are not
//! instrumented (`TaintConfig::skip_coercion_results`).

use swc_core::atoms::Atom;
use swc_core::common::DUMMY_SP;
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{VisitMut, VisitMutWith};

use crate::markers::Markers;

/// Name of the runtime function the results go through.
pub(crate) const COERCION_RESULT: &str = "coercionResult";

/// Rewrites the coercion methods of `program`; `runtime` is the name of the
/// runtime global. An arrow with an expression body is reported to
/// `markers` (its marker goes before the original expression, inside the
/// call).
pub(crate) fn pre_pass(program: &mut Program, runtime: &str, markers: Option<&mut Markers>) {
    program.visit_mut_with(&mut Coerce { runtime: runtime.into(), markers });
}

struct Coerce<'a> {
    runtime: Atom,
    markers: Option<&'a mut Markers>,
}

/// Whether `name` is one of the coercion method names (not `Symbol.toPrimitive`).
fn is_coercion_name(name: &str) -> bool {
    matches!(name, "toString" | "valueOf" | "toJSON")
}

fn is_coercion_str(s: &Str) -> bool {
    s.value.as_str().is_some_and(is_coercion_name)
}

/// `Symbol.toPrimitive` (by name).
fn is_to_primitive(e: &Expr) -> bool {
    matches!(e, Expr::Member(MemberExpr { obj, prop: MemberProp::Ident(p), .. })
        if &*p.sym == "toPrimitive" && matches!(&**obj, Expr::Ident(i) if &*i.sym == "Symbol"))
}

/// A computed key `[k]`: a string literal of a coercion name, or `Symbol.toPrimitive`.
fn is_coercion_computed(e: &Expr) -> bool {
    match unparen(e) {
        Expr::Lit(Lit::Str(s)) => is_coercion_str(s),
        e => is_to_primitive(e),
    }
}

fn is_coercion_key(key: &PropName) -> bool {
    match key {
        PropName::Ident(i) => is_coercion_name(&i.sym),
        PropName::Str(s) => is_coercion_str(s),
        PropName::Computed(c) => is_coercion_computed(&c.expr),
        _ => false,
    }
}

fn unparen(mut e: &Expr) -> &Expr {
    while let Expr::Paren(p) = e {
        e = &p.expr;
    }
    e
}

fn unparen_mut(mut e: &mut Expr) -> &mut Expr {
    while let Expr::Paren(p) = e {
        e = &mut p.expr;
    }
    e
}

/// The target of `=` names a coercion method: `o.toString`, `o["toJSON"]`,
/// `o[Symbol.toPrimitive]`, also on `super` or parenthesized.
fn is_coercion_target(t: &AssignTarget) -> bool {
    match t {
        AssignTarget::Simple(SimpleAssignTarget::Member(m)) => is_coercion_member(&m.prop),
        AssignTarget::Simple(SimpleAssignTarget::SuperProp(m)) => is_coercion_super_prop(&m.prop),
        AssignTarget::Simple(SimpleAssignTarget::Paren(p)) => match unparen(&p.expr) {
            Expr::Member(m) => is_coercion_member(&m.prop),
            Expr::SuperProp(m) => is_coercion_super_prop(&m.prop),
            _ => false,
        },
        _ => false,
    }
}

fn is_coercion_super_prop(p: &SuperProp) -> bool {
    match p {
        SuperProp::Ident(i) => is_coercion_name(&i.sym),
        SuperProp::Computed(c) => is_coercion_computed(&c.expr),
    }
}

fn is_coercion_member(p: &MemberProp) -> bool {
    match p {
        MemberProp::Ident(i) => is_coercion_name(&i.sym),
        MemberProp::Computed(c) => is_coercion_computed(&c.expr),
        MemberProp::PrivateName(_) => false,
    }
}

impl Coerce<'_> {
    /// `<runtime>.coercionResult(<arg>)`
    fn wrap(&self, arg: Box<Expr>) -> Box<Expr> {
        let callee = MemberExpr {
            span: DUMMY_SP,
            obj: Box::new(Expr::Ident(Ident::new_no_ctxt(self.runtime.clone(), DUMMY_SP))),
            prop: MemberProp::Ident(IdentName::new(COERCION_RESULT.into(), DUMMY_SP)),
        };
        Box::new(Expr::Call(CallExpr {
            span: DUMMY_SP,
            callee: Callee::Expr(Box::new(Expr::Member(callee))),
            args: vec![ExprOrSpread { spread: None, expr: arg }],
            ..Default::default()
        }))
    }

    fn function(&mut self, f: &mut Function) {
        if let Some(body) = &mut f.body {
            body.stmts.visit_mut_with(&mut Returns { c: self });
        }
    }

    fn arrow(&mut self, a: &mut ArrowExpr) {
        match &mut *a.body {
            ArrowFunctionBody::FunctionBody(b) => b.stmts.visit_mut_with(&mut Returns { c: self }),
            ArrowFunctionBody::Expr(e) => {
                let body = std::mem::take(e);
                *e = self.wrap(body);
                if let Some(m) = &mut self.markers {
                    m.coerced(a.span.lo);
                }
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    /// The value of a coercion key: a function expression or an arrow.
    fn value(&mut self, e: &mut Expr) {
        match unparen_mut(e) {
            Expr::Fn(f) => self.function(&mut f.function),
            Expr::Arrow(a) => self.arrow(a),
            _ => {}
        }
    }
}

impl VisitMut for Coerce<'_> {
    fn visit_mut_prop(&mut self, p: &mut Prop) {
        match p {
            Prop::Method(m) if is_coercion_key(&m.key) => self.function(&mut m.function),
            Prop::KeyValue(kv) if is_coercion_key(&kv.key) => self.value(&mut kv.value),
            _ => {}
        }
        p.visit_mut_children_with(self);
    }

    fn visit_mut_class_method(&mut self, m: &mut ClassMethod) {
        if m.kind == MethodKind::Method && is_coercion_key(&m.key) {
            self.function(&mut m.function);
        }
        m.visit_mut_children_with(self);
    }

    fn visit_mut_class_prop(&mut self, p: &mut ClassProp) {
        if is_coercion_key(&p.key) {
            if let Some(v) = &mut p.value {
                self.value(v);
            }
        }
        p.visit_mut_children_with(self);
    }

    fn visit_mut_assign_expr(&mut self, a: &mut AssignExpr) {
        if a.op == AssignOp::Assign && is_coercion_target(&a.left) {
            self.value(&mut a.right);
        }
        a.visit_mut_children_with(self);
    }
}

/// The `return`s of one function body: stops at nested functions.
struct Returns<'a, 'b> {
    c: &'a mut Coerce<'b>,
}

impl VisitMut for Returns<'_, '_> {
    fn visit_mut_return_stmt(&mut self, r: &mut ReturnStmt) {
        if let Some(arg) = r.arg.take() {
            r.arg = Some(self.c.wrap(arg));
        }
    }

    // Nested functions have their own returns; expressions cannot contain a
    // `return` of this function.
    fn visit_mut_expr(&mut self, _: &mut Expr) {}
    fn visit_mut_function(&mut self, _: &mut Function) {}
    fn visit_mut_class(&mut self, _: &mut Class) {}
}
