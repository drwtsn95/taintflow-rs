use std::mem;

use swc_common::{util::take::Take, Mark, SyntaxContext, DUMMY_SP};
use swc_ecma_ast::*;
use swc_ecma_utils::{alias_ident_for, quote_ident, ExprFactory};
use swc_ecma_visit::{noop_visit_mut_type, VisitMut, VisitMutWith};

use crate::temporary_vars::{
    declare_inline_temps, visit_mut_temp_scopes, ScopedVisitor, TempScope, TempVarVisitor,
};

/// Not a public API and may break any time. Don't use it directly.
pub fn optional_chaining_impl(c: Config, unresolved_mark: Mark) -> OptionalChaining {
    OptionalChaining {
        c,
        unresolved_ctxt: SyntaxContext::empty().apply_mark(unresolved_mark),
        ..Default::default()
    }
}

#[derive(Default)]
pub struct OptionalChaining {
    vars: Vec<VarDeclarator>,
    temp_scope: TempScope,
    unresolved_ctxt: SyntaxContext,
    c: Config,
}

impl OptionalChaining {
    pub fn take_vars(&mut self) -> Vec<VarDeclarator> {
        mem::take(&mut self.vars)
    }
}

impl ScopedVisitor for OptionalChaining {
    fn temp_scope(&mut self) -> &mut TempScope {
        &mut self.temp_scope
    }
}

impl TempVarVisitor for OptionalChaining {
    fn temp_vars(&mut self) -> &mut Vec<VarDeclarator> {
        &mut self.vars
    }
}

/// Not a public API and may break any time. Don't use it directly.
#[derive(Debug, Clone, Copy, Default)]
pub struct Config {
    pub no_document_all: bool,
    pub pure_getter: bool,
}

impl VisitMut for OptionalChaining {
    noop_visit_mut_type!(fail);

    visit_mut_temp_scopes!();

    fn visit_mut_arrow_function_body(&mut self, body: &mut ArrowFunctionBody) {
        self.visit_arrow_body_with_temps(body);
    }

    fn visit_mut_expr(&mut self, e: &mut Expr) {
        match e {
            // foo?.bar -> foo == null ? void 0 : foo.bar
            Expr::OptChain(v) => *e = self.lower(v.take(), false),

            Expr::Unary(UnaryExpr {
                arg,
                op: op!("delete"),
                ..
            }) => {
                match unparen(arg) {
                    // delete foo?.bar -> foo == null ? true : delete foo.bar
                    // taintflow-rs patch: also `delete (foo?.bar)` (was
                    // `&mut **arg`): the parentheses keep the reference, so
                    // upstream deleted nothing.
                    Expr::OptChain(v) => *e = self.lower(v.take(), true),
                    _ => e.visit_mut_children_with(self),
                }
            }

            // taintflow-rs patch: `(a?.b)()` and ``(a?.b)`t` `` call `a.b` with
            // `this` = `a`, like `a.b()`: lowered to `(… : _a.b.bind(_a))()`, as
            // Babel does. Upstream lowered the callee alone, losing `this`.
            Expr::Call(CallExpr {
                callee: Callee::Expr(callee),
                ..
            })
            | Expr::TaggedTpl(TaggedTpl { tag: callee, .. })
                if is_paren_opt_member(callee) =>
            {
                let chain = unparen(callee);
                *chain = self.lower_bound(chain.take());
                e.visit_mut_children_with(self);
            }

            e => e.visit_mut_children_with(self),
        }
    }

    fn visit_mut_module_items(&mut self, n: &mut Vec<ModuleItem>) {
        self.visit_stmts_with_temps(n);
    }

    fn visit_mut_stmts(&mut self, n: &mut Vec<Stmt>) {
        self.visit_stmts_with_temps(n);
    }
}

/// taintflow-rs patch: `callee` is an optional chain ending in a member
/// access, in parentheses.
fn is_paren_opt_member(callee: &Expr) -> bool {
    let Expr::Paren(p) = callee else {
        return false;
    };
    let mut e = &*p.expr;
    while let Expr::Paren(p) = e {
        e = &*p.expr;
    }
    matches!(e, Expr::OptChain(OptChainExpr { base, .. }) if matches!(**base, OptChainBase::Member(_)))
}

/// taintflow-rs patch: `e` is an optional chain in parentheses.
fn is_paren_opt_chain(mut e: &Expr) -> bool {
    if !e.is_paren() {
        return false;
    }
    while let Expr::Paren(p) = e {
        e = &*p.expr;
    }
    e.is_opt_chain()
}

/// taintflow-rs patch: `e` without its parentheses.
fn unparen(mut e: &mut Expr) -> &mut Expr {
    while let Expr::Paren(p) = e {
        e = &mut *p.expr;
    }
    e
}

#[derive(Debug, Clone)]
enum Memo {
    Cache(Ident),
    Raw(Box<Expr>),
}

impl Memo {
    fn into_expr(self) -> Expr {
        match self {
            Memo::Cache(i) => i.into(),
            Memo::Raw(e) => *e,
        }
    }
}

#[derive(Debug)]
enum Gathering {
    Call(CallExpr),
    Member(MemberExpr),
    OptCall(CallExpr, Memo),
    OptMember(MemberExpr, Memo),
}

impl OptionalChaining {
    fn lower(&mut self, chain: OptChainExpr, is_delete: bool) -> Expr {
        self.lower_inner(chain, is_delete, false)
    }

    /// taintflow-rs patch: lowers `chain` (an `Expr::OptChain` ending in a
    /// member access `X.p`) so that `X.p` becomes `X.p.bind(X)`.
    fn lower_bound(&mut self, chain: Expr) -> Expr {
        match chain {
            Expr::OptChain(chain) => self.lower_inner(chain, false, true),
            _ => unreachable!(),
        }
    }

    fn lower_inner(&mut self, chain: OptChainExpr, is_delete: bool, bind: bool) -> Expr {
        let (mut expr, vars) = self.collect_inline_temps(|visitor| {
            let data = visitor.gather(chain, Vec::new());
            visitor.construct(data, is_delete, bind)
        });
        declare_inline_temps(&mut expr, vars);
        expr
    }

    /// Transforms the left-nested structure into a flat vec. The obj/callee
    /// of every node in the chain will be Invalid, to be replaced with a
    /// constructed node in the construct step.
    /// The top member/call will be first, and the deepest obj/callee will be
    /// last.
    fn gather(
        &mut self,
        v: OptChainExpr,
        mut chain: Vec<Gathering>,
    ) -> (Expr, usize, Vec<Gathering>) {
        let mut current = v;
        let mut count = 0;
        loop {
            let OptChainExpr {
                optional, mut base, ..
            } = current;

            if optional {
                count += 1;
            }

            let next;
            match &mut *base {
                OptChainBase::Member(m) => {
                    next = m.obj.take();
                    m.prop.visit_mut_with(self);
                    chain.push(if optional {
                        Gathering::OptMember(m.take(), self.memoize(&next, false))
                    } else {
                        Gathering::Member(m.take())
                    });
                }

                OptChainBase::Call(c) => {
                    // taintflow-rs patch: `(a?.b)?.()` is `a?.b?.()` (calls
                    // `a.b` with `this` = `a`), as in Babel. Was
                    // `next = c.callee.take();`.
                    let mut callee = c.callee.take();
                    next = if optional && is_paren_opt_chain(&callee) {
                        Box::new(unparen(&mut callee).take())
                    } else {
                        callee
                    };
                    c.args.visit_mut_with(self);
                    // I don't know why c is an OptCall instead of a CallExpr.
                    chain.push(if optional {
                        Gathering::OptCall(c.take().into(), self.memoize(&next, true))
                    } else {
                        Gathering::Call(c.take().into())
                    });
                }

                #[cfg(swc_ast_unknown)]
                _ => panic!("unable to access unknown nodes"),
            }

            match *next {
                Expr::OptChain(next) => {
                    current = next;
                }
                mut base => {
                    // taintflow-rs patch: `visit_mut_with` (was
                    // `visit_mut_children_with`), so that a base like
                    // `(a?.b)()` gets `visit_mut_expr`'s `this` handling; for
                    // every other base the two are the same.
                    base.visit_mut_with(self);
                    return (base, count, chain);
                }
            }
        }
    }

    /// Constructs a rightward nested conditional expression out of our
    /// flattened chain.
    fn construct(
        &mut self,
        data: (Expr, usize, Vec<Gathering>),
        is_delete: bool,
        bind: bool,
    ) -> Expr {
        let (mut current, count, chain) = data;

        // Stores partially constructed CondExprs for us to assemble later on.
        let mut committed_cond = Vec::with_capacity(count);

        // Stores the memo used to construct an optional chain, so that it can
        // be used as the this context of an optional call:
        // foo?.bar?.() ->
        // (_foo = foo) == null
        //   ? void 0
        //   : (_foo_bar = _foo.bar) == null
        //     ?  void 0 : _foo_bar.call(_foo)
        let mut ctx = None;

        // In the first pass, we construct a "current" node and several
        // committed CondExprs. The conditionals will have an invalid alt,
        // waiting for the second pass to properly construct them.
        // We reverse iterate so that we can construct a rightward conditional
        // `(_a = a) == null ? void 0 : (_a_b = _a.b) == null ? void 0 : _a_b.c`
        // instead of a leftward one
        // `(_a_b = (_a = a) == null ? void 0 : _a.b) == null ? void 0 : _a_b.c`
        for v in chain.into_iter().rev() {
            current = match v {
                Gathering::Call(mut c) => {
                    c.callee = current.as_callee();
                    ctx = None;
                    c.into()
                }
                Gathering::Member(mut m) => {
                    m.obj = Box::new(current);
                    ctx = None;
                    m.into()
                }
                Gathering::OptCall(mut c, memo) => {
                    let mut call = false;

                    // foo.bar?.() -> (_foo_bar == null) ? void 0 :
                    // _foo_bar.call(foo)
                    match &mut current {
                        Expr::Member(m) => {
                            call = true;
                            let this = ctx.unwrap_or_else(|| {
                                let this = self.memoize(&m.obj, true);

                                match &this {
                                    Memo::Cache(i) => {
                                        m.obj = AssignExpr {
                                            span: DUMMY_SP,
                                            op: op!("="),
                                            left: i.clone().into(),
                                            right: m.obj.take(),
                                        }
                                        .into();
                                        this
                                    }
                                    Memo::Raw(_) => this,
                                }
                            });
                            c.args.insert(0, this.into_expr().as_arg());
                        }
                        Expr::SuperProp(s) => {
                            call = true;
                            c.args.insert(0, ThisExpr { span: s.obj.span }.as_arg());
                        }
                        _ => {}
                    }

                    committed_cond.push(CondExpr {
                        span: DUMMY_SP,
                        test: init_and_eq_null_or_undefined(&memo, current, self.c.no_document_all),
                        cons: if is_delete {
                            true.into()
                        } else {
                            Expr::undefined(DUMMY_SP)
                        },
                        alt: Take::dummy(),
                    });
                    c.callee = if call {
                        memo.into_expr()
                            .make_member(quote_ident!("call"))
                            .as_callee()
                    } else {
                        memo.into_expr().as_callee()
                    };
                    ctx = None;
                    c.into()
                }
                Gathering::OptMember(mut m, memo) => {
                    committed_cond.push(CondExpr {
                        span: DUMMY_SP,
                        test: init_and_eq_null_or_undefined(&memo, current, self.c.no_document_all),
                        cons: if is_delete {
                            true.into()
                        } else {
                            Expr::undefined(DUMMY_SP)
                        },
                        alt: Take::dummy(),
                    });
                    ctx = Some(memo.clone());
                    m.obj = memo.into_expr().into();
                    m.into()
                }
            };
        }

        // taintflow-rs patch: `_a_b.c` -> `_a_b.c.bind(_a_b)` (`lower_bound`).
        if bind {
            if let Expr::Member(m) = &mut current {
                let this = ctx.unwrap_or_else(|| {
                    let this = self.memoize(&m.obj, true);
                    if let Memo::Cache(i) = &this {
                        m.obj = AssignExpr {
                            span: DUMMY_SP,
                            op: op!("="),
                            left: i.clone().into(),
                            right: m.obj.take(),
                        }
                        .into();
                    }
                    this
                });
                current = CallExpr {
                    span: DUMMY_SP,
                    callee: current.make_member(quote_ident!("bind")).as_callee(),
                    args: vec![this.into_expr().as_arg()],
                    ..Default::default()
                }
                .into();
            }
        }

        // At this point, `current` is the right-most expression `_a_b.c` in
        // `a?.b?.c`
        if is_delete {
            current = UnaryExpr {
                span: DUMMY_SP,
                op: op!("delete"),
                arg: Box::new(current),
            }
            .into();
        }

        // We now need to reverse iterate the conditionals to construct out
        // tree.
        for mut cond in committed_cond.into_iter().rev() {
            cond.alt = Box::new(current);
            current = cond.into()
        }
        current
    }

    fn should_memo(&self, expr: &Expr, is_call: bool) -> bool {
        fn is_simple_member(e: &Expr) -> bool {
            match e {
                Expr::This(..) => true,
                Expr::Ident(_) => true,
                Expr::SuperProp(s) if !s.prop.is_computed() => true,
                Expr::Member(m) if !m.prop.is_computed() => is_simple_member(&m.obj),
                _ => false,
            }
        }

        match expr {
            Expr::Ident(i) if i.ctxt != self.unresolved_ctxt => false,
            _ => {
                if is_call && self.c.pure_getter {
                    !is_simple_member(expr)
                } else {
                    true
                }
            }
        }
    }

    fn memoize(&mut self, expr: &Expr, is_call: bool) -> Memo {
        if self.should_memo(expr, is_call) {
            let memo = alias_ident_for(expr, "_this");
            self.vars.push(VarDeclarator {
                span: DUMMY_SP,
                name: memo.clone().into(),
                init: None,
                definite: false,
            });
            Memo::Cache(memo)
        } else {
            Memo::Raw(Box::new(expr.to_owned()))
        }
    }
}

fn init_and_eq_null_or_undefined(i: &Memo, init: Expr, no_document_all: bool) -> Box<Expr> {
    let lhs = match i {
        Memo::Cache(i) => AssignExpr {
            span: DUMMY_SP,
            op: op!("="),
            left: i.clone().into(),
            right: Box::new(init),
        }
        .into(),
        Memo::Raw(e) => e.to_owned(),
    };

    if no_document_all {
        return BinExpr {
            span: DUMMY_SP,
            left: lhs,
            op: op!("=="),
            right: Box::new(Lit::Null(Null { span: DUMMY_SP }).into()),
        }
        .into();
    }

    let null_cmp = BinExpr {
        span: DUMMY_SP,
        left: lhs,
        op: op!("==="),
        right: Box::new(Lit::Null(Null { span: DUMMY_SP }).into()),
    }
    .into();

    let left_expr = match i {
        Memo::Cache(i) => Box::new(i.clone().into()),
        Memo::Raw(e) => e.to_owned(),
    };

    let void_cmp = BinExpr {
        span: DUMMY_SP,
        left: left_expr,
        op: op!("==="),
        right: Expr::undefined(DUMMY_SP),
    }
    .into();

    BinExpr {
        span: DUMMY_SP,
        left: null_cmp,
        op: op!("||"),
        right: void_cmp,
    }
    .into()
}
