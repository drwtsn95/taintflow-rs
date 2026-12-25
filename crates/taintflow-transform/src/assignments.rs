//! `a op= b` → `a = a op b` (reference: `plugin-transform-assignments.js`).
//!
//! Operators: `+= -= *= /= %= <<= >>= >>>= |= ^= &=` (the reference's
//! `_ASSIGNMENT_OPERATORS`; `**=` and logical assignments are left as is).
//! For a member LHS the object and — if computed — the property are memoised
//! (Babel `scope.maybeGenerateMemoised`) unless static (see [`crate::is_static`]):
//! `f().p += 1` → `(_t1 = f()).p = _t1.p + 1`.
//!
//! Babel visits the assignment on enter and then traverses the replacement, so
//! nested assignments are rewritten outer-first; here the pass runs on its own
//! before `taint_pass` and mirrors that order.
//!
//! Temporaries get names unused anywhere in the program (`_t<n>`), so no hygiene
//! pass is needed afterwards, and are declared with `var` at the top of the
//! nearest function body / program (after directives; appended to a leading
//! `var` statement if there is one). Babel may instead declare them in the
//! nearest block scope — equivalent, since `var` hoists to the function.
//! Temporaries created in parameter lists go to the enclosing function/program
//! (body `var`s are not visible to parameter initialisers); an arrow with an
//! expression body gets a block body `{var …; return e}` (as in Babel).

use rustc_hash::FxHashSet as HashSet;

use swc_core::atoms::Atom;
use swc_core::common::util::take::Take;
use swc_core::common::{Mark, Span, Spanned, SyntaxContext, DUMMY_SP};
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{Visit, VisitMut, VisitMutWith, VisitWith};

use crate::is_static::Bindings;

/// The `a op= b` lowering. Requires `resolver` to have run.
pub fn assignments_pass(unresolved_mark: Mark) -> impl Pass {
    assignments_pass_with_suffix(unresolved_mark, None)
}

/// [`assignments_pass`] whose temporaries declared at the top level of the
/// program are named `_t<n><top_level_suffix>` (other temporaries keep
/// `_t<n>`), still unused anywhere in the program.
pub fn assignments_pass_with_suffix(unresolved_mark: Mark, top_level_suffix: Option<String>) -> impl Pass {
    AssignmentsPass { unresolved_mark, top_level_suffix }
}

struct AssignmentsPass {
    unresolved_mark: Mark,
    top_level_suffix: Option<String>,
}

impl Pass for AssignmentsPass {
    fn process(&mut self, program: &mut Program) {
        let bindings = Bindings::collect(program, self.unresolved_mark);
        let mut names = Names::default();
        program.visit_with(&mut names);
        program.visit_mut_with(&mut Assignments {
            bindings,
            used: names.0,
            next: 1,
            ctxt: SyntaxContext::empty().apply_mark(Mark::new()),
            scopes: vec![],
            top_level_suffix: self.top_level_suffix.take(),
        });
    }
}

/// All identifier names of the program.
#[derive(Default)]
pub(crate) struct Names(pub(crate) HashSet<Atom>);

impl Visit for Names {
    fn visit_ident(&mut self, i: &Ident) {
        self.0.insert(i.sym.clone());
    }
}

struct Assignments {
    bindings: Bindings,
    used: HashSet<Atom>,
    next: u32,
    /// Context of the temporaries (`private_ident!`-style fresh mark).
    ctxt: SyntaxContext,
    /// Temporaries per enclosing function / program.
    scopes: Vec<Vec<Ident>>,
    /// Appended to the names of the program's own temporaries.
    top_level_suffix: Option<String>,
}

fn binary_op(op: AssignOp) -> Option<BinaryOp> {
    use AssignOp::*;
    Some(match op {
        AddAssign => BinaryOp::Add,
        SubAssign => BinaryOp::Sub,
        MulAssign => BinaryOp::Mul,
        DivAssign => BinaryOp::Div,
        ModAssign => BinaryOp::Mod,
        LShiftAssign => BinaryOp::LShift,
        RShiftAssign => BinaryOp::RShift,
        ZeroFillRShiftAssign => BinaryOp::ZeroFillRShift,
        BitOrAssign => BinaryOp::BitOr,
        BitXorAssign => BinaryOp::BitXor,
        BitAndAssign => BinaryOp::BitAnd,
        Assign | ExpAssign | AndAssign | OrAssign | NullishAssign => return None,
    })
}

fn assign(span: Span, left: AssignTarget, right: Expr) -> Expr {
    AssignExpr { span, op: AssignOp::Assign, left, right: Box::new(right) }.into()
}

impl Assignments {
    fn temp(&mut self) -> Ident {
        // The program's scope is the first one.
        let suffix = match &self.top_level_suffix {
            Some(s) if self.scopes.len() == 1 => s.as_str(),
            _ => "",
        };
        let name = loop {
            let name: Atom = format!("_t{}{suffix}", self.next).into();
            self.next += 1;
            if !self.used.contains(&name) {
                break name;
            }
        };
        let id = Ident::new(name, DUMMY_SP, self.ctxt);
        self.scopes.last_mut().expect("scope").push(id.clone());
        id
    }

    /// Babel `maybeGenerateMemoised`: `(memo for the lhs, memo for the read)`.
    fn memoise(&mut self, e: Box<Expr>) -> (Box<Expr>, Box<Expr>) {
        if self.bindings.is_static(&e) {
            (e.clone(), e)
        } else {
            let t = self.temp();
            let lhs = assign(DUMMY_SP, t.clone().into(), *e);
            (Box::new(lhs), Box::new(t.into()))
        }
    }

    fn memoise_prop(&mut self, p: MemberProp) -> (MemberProp, MemberProp) {
        match p {
            MemberProp::Computed(c) => {
                let (l, r) = self.memoise(c.expr);
                (
                    MemberProp::Computed(ComputedPropName { span: c.span, expr: l }),
                    MemberProp::Computed(ComputedPropName { span: c.span, expr: r }),
                )
            }
            p => (p.clone(), p),
        }
    }

    /// `(lhs target, read expression)` for a compound-assignment target.
    fn split_target(&mut self, t: SimpleAssignTarget) -> Option<(SimpleAssignTarget, Expr)> {
        Some(match t {
            SimpleAssignTarget::Ident(b) => (b.clone().into(), b.id.into()),
            SimpleAssignTarget::Paren(p) => {
                // Babel has no parenthesised nodes: `(a.b) += 1` is `a.b += 1`.
                return self.split_target(SimpleAssignTarget::try_from(p.expr).ok()?);
            }
            SimpleAssignTarget::Member(m) => {
                let (lo, ro) = self.memoise(m.obj);
                let (lp, rp) = self.memoise_prop(m.prop);
                (
                    MemberExpr { span: m.span, obj: lo, prop: lp }.into(),
                    MemberExpr { span: m.span, obj: ro, prop: rp }.into(),
                )
            }
            SimpleAssignTarget::SuperProp(s) => {
                let (lp, rp) = match s.prop {
                    SuperProp::Computed(c) => {
                        let (l, r) = self.memoise(c.expr);
                        (
                            SuperProp::Computed(ComputedPropName { span: c.span, expr: l }),
                            SuperProp::Computed(ComputedPropName { span: c.span, expr: r }),
                        )
                    }
                    p => (p.clone(), p),
                };
                (
                    SuperPropExpr { span: s.span, obj: s.obj, prop: lp }.into(),
                    SuperPropExpr { span: s.span, obj: s.obj, prop: rp }.into(),
                )
            }
            _ => return None,
        })
    }

    /// Rewrites `e` if it is a compound assignment handled by the reference.
    fn rewrite(&mut self, e: &mut Expr) {
        let Expr::Assign(a) = e else { return };
        let Some(op) = binary_op(a.op) else { return };
        let AssignTarget::Simple(target) = &mut a.left else { return };
        if !rewritable(target) {
            return;
        }
        let target = std::mem::replace(target, SimpleAssignTarget::Invalid(Invalid { span: DUMMY_SP }));
        let (lhs, read) = self.split_target(target).expect("rewritable target");
        let right = std::mem::replace(&mut a.right, Expr::dummy().into());
        let bin = BinExpr { span: a.span, op, left: Box::new(read), right };
        *e = assign(a.span, lhs.into(), bin.into());
    }

    /// Runs `f` in a fresh temporaries scope and returns its temporaries.
    fn in_scope(&mut self, f: impl FnOnce(&mut Self)) -> Vec<Ident> {
        self.scopes.push(vec![]);
        f(self);
        self.scopes.pop().expect("scope")
    }
}

/// Targets `split_target` handles (Babel: Identifier / MemberExpression).
fn rewritable(t: &SimpleAssignTarget) -> bool {
    match t {
        SimpleAssignTarget::Ident(_) | SimpleAssignTarget::Member(_) | SimpleAssignTarget::SuperProp(_) => true,
        SimpleAssignTarget::Paren(p) => {
            let mut e = &*p.expr;
            while let Expr::Paren(p) = e {
                e = &p.expr;
            }
            matches!(e, Expr::Ident(_) | Expr::Member(_) | Expr::SuperProp(_))
        }
        _ => false,
    }
}

fn var_decl(temps: Vec<Ident>) -> Vec<VarDeclarator> {
    temps
        .into_iter()
        .map(|id| VarDeclarator { span: DUMMY_SP, name: id.into(), init: None, definite: false })
        .collect()
}

fn is_directive(s: &Stmt) -> bool {
    matches!(s, Stmt::Expr(ExprStmt { expr, .. }) if matches!(&**expr, Expr::Lit(Lit::Str(_))))
}

/// Declares `temps` after the directives of `stmts`.
fn declare(stmts: &mut Vec<Stmt>, temps: Vec<Ident>) {
    declare_at(stmts, temps, DUMMY_SP)
}

/// Like [`declare`]; a new statement inserted first gets `first_span`.
fn declare_at(stmts: &mut Vec<Stmt>, temps: Vec<Ident>, first_span: Span) {
    if temps.is_empty() {
        return;
    }
    let at = stmts.iter().take_while(|s| is_directive(s)).count();
    if let Some(Stmt::Decl(Decl::Var(v))) = stmts.get_mut(at) {
        if v.kind == VarDeclKind::Var {
            v.decls.extend(var_decl(temps));
            return;
        }
    }
    stmts.insert(at, new_var(temps, if at == 0 { first_span } else { DUMMY_SP }));
}

fn new_var(temps: Vec<Ident>, span: Span) -> Stmt {
    VarDecl {
        span,
        ctxt: SyntaxContext::empty(),
        kind: VarDeclKind::Var,
        declare: false,
        decls: var_decl(temps),
    }
    .into()
}

fn declare_module(items: &mut Vec<ModuleItem>, temps: Vec<Ident>, first_span: Span) {
    if temps.is_empty() {
        return;
    }
    let at = items
        .iter()
        .take_while(|i| matches!(i, ModuleItem::Stmt(s) if is_directive(s)))
        .count();
    if let Some(ModuleItem::Stmt(Stmt::Decl(Decl::Var(v)))) = items.get_mut(at) {
        if v.kind == VarDeclKind::Var {
            v.decls.extend(var_decl(temps));
            return;
        }
    }
    items.insert(at, new_var(temps, if at == 0 { first_span } else { DUMMY_SP }).into());
}

fn declare_body(body: &mut Option<FunctionBody>, temps: Vec<Ident>) {
    if let Some(b) = body {
        declare(&mut b.stmts, temps);
    } else {
        debug_assert!(temps.is_empty());
    }
}

/// Empty span at the program start: a `var` inserted first carries it so the
/// leading comments there (the taintflow marker, added later at
/// `program.span().lo`) are still printed before it.
fn program_start(span: Span) -> Span {
    Span::new(span.lo, span.lo)
}

impl VisitMut for Assignments {
    fn visit_mut_expr(&mut self, e: &mut Expr) {
        self.rewrite(e);
        e.visit_mut_children_with(self);
    }

    fn visit_mut_script(&mut self, n: &mut Script) {
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        declare_at(&mut n.body, temps, program_start(n.span));
    }

    fn visit_mut_module(&mut self, n: &mut Module) {
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        declare_module(&mut n.body, temps, program_start(n.span));
    }

    fn visit_mut_function(&mut self, n: &mut Function) {
        n.decorators.visit_mut_with(self);
        n.params.visit_mut_with(self);
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        declare_body(&mut n.body, temps);
    }

    fn visit_mut_arrow_expr(&mut self, n: &mut ArrowExpr) {
        n.params.visit_mut_with(self);
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        if temps.is_empty() {
            return;
        }
        match &mut *n.body {
            ArrowFunctionBody::FunctionBody(b) => declare(&mut b.stmts, temps),
            ArrowFunctionBody::Expr(e) => {
                let e = std::mem::replace(e, Expr::dummy().into());
                let ret = ReturnStmt { span: e.span(), arg: Some(e) };
                *n.body = ArrowFunctionBody::FunctionBody(FunctionBody {
                    span: DUMMY_SP,
                    stmts: vec![new_var(temps, DUMMY_SP), ret.into()],
                });
            }
        }
    }

    fn visit_mut_constructor(&mut self, n: &mut Constructor) {
        n.key.visit_mut_with(self);
        n.params.visit_mut_with(self);
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        declare_body(&mut n.body, temps);
    }

    fn visit_mut_static_block(&mut self, n: &mut StaticBlock) {
        let temps = self.in_scope(|v| n.body.visit_mut_with(v));
        declare(&mut n.body.stmts, temps);
    }
}
