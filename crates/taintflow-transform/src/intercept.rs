//! Interception of expressions (Babel `visitor/{Member,Call,New,Binary,
//! Logical,Unary}Expression.ts` + `interception/`).
//!
//! Post-order: children are transformed before the parent; the produced
//! `RT.intercept({...}).value` is not revisited.
//!
//! Out of scope here: optional chains (`OptChain`) are lowered before this
//! pass in the pipeline and are left untouched; `super(...)`/`import(...)`
//! calls are left untouched (children still visited).
//!
//! `await`/`yield` never go into a generated arrow (`() => E(x)` would not
//! parse): a node whose subtree holds one outside nested functions (top-level
//! `await` in modules; any `await`/`yield` when lowering is off) is left
//! un-intercepted; its await-free sub-expressions are still instrumented.
//! The flag is propagated up during the post-order walk (`suspends`).
//!
//! With `strict_descriptions`, the description of a member expression, and
//! of a `delete`, in strict code (see `strict`) ends with `strict: true`.
//!
//! With `direct_eval`, a direct eval `eval(a, …)` (callee the unresolved
//! identifier `eval`) becomes `eval(RT.prepareEval(a, …))` and is not
//! intercepted, also when it suspends (no arrow is generated); `eval()` is
//! kept. The arguments are instrumented as usual. In strict code the call
//! is `RT.prepareEvalStrict(a, …)`.
//!
//! With `assign_location`, `location = v` (target the unresolved identifier
//! `location`) becomes `RT.assignLocation(v)`, also when it suspends. In a
//! classic script a top-level `var location` is the global too (see
//! `script_location`): `var location = v` becomes `RT.assignLocation(v);`.
//!
//! With `for_in`, a `for (LEFT in RIGHT) BODY` statement (with its labels)
//! becomes, on exit, `{ const $o = RIGHT; for (const $k in
//! RT.forInObject($o)) { LEFT = RT.forInKey($o, $k); BODY } }`.

use rustc_hash::FxHashSet as HashSet;

use swc_core::atoms::Atom;
use swc_core::common::{Mark, Span, Spanned, SyntaxContext, DUMMY_SP};
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{Visit, VisitMut, VisitMutWith, VisitWith};

use crate::strict::{body_is_strict, has_use_strict, StrictCode};
use crate::{release, TaintConfig};

pub(crate) struct Intercept<'a> {
    config: TaintConfig,
    /// Strict parts of the source; `Some` with `strict_descriptions` or
    /// `direct_eval`.
    strict: Option<&'a StrictCode>,
    /// Inside a function (or class) of this program that is strict by
    /// itself: one with a `"use strict"` directive, e.g. the wrapper of a
    /// lowered class.
    strict_fn: bool,
    /// The nearest enclosing node with a span is strict code.
    strict_here: bool,
    /// Context of unresolved identifiers (globals): references to the
    /// runtime global, the global `eval` of a direct eval.
    rt_ctxt: SyntaxContext,
    /// The expression just visited contains `await`/`yield` that is not inside
    /// a nested function (set bottom-up, reset on entry to each expression).
    suspends: bool,
    /// The statement being entered is the body of a label (`for_in`
    /// rewrites a labelled loop at its outermost label).
    label_body: bool,
    /// Identifier names in use (`for_in` temporaries avoid them; names
    /// handed out are added).
    names: HashSet<Atom>,
    /// Context of the `for_in` temporaries.
    temp_ctxt: SyntaxContext,
    /// With `assign_location`, in a classic script: the context of a
    /// top-level `var location`, which declares nothing new in a browser
    /// (the global object has its own unforgeable `location`), so it is the
    /// global `location` as an unresolved identifier is.
    script_location: Option<SyntaxContext>,
    /// The statement being entered is an element of a statement list (a
    /// `var location = v` is split there rather than put in a block).
    list_item: bool,
}

impl<'a> Intercept<'a> {
    pub(crate) fn new(unresolved_mark: swc_core::common::Mark, config: &TaintConfig, strict: Option<&'a StrictCode>) -> Self {
        Self {
            config: config.clone(),
            strict,
            strict_fn: false,
            strict_here: strict.is_some_and(StrictCode::program),
            rt_ctxt: SyntaxContext::empty().apply_mark(unresolved_mark),
            suspends: false,
            label_body: false,
            names: HashSet::default(),
            temp_ctxt: SyntaxContext::empty().apply_mark(Mark::new()),
            script_location: None,
            list_item: false,
        }
    }

    /// With `assign_location`, records the top-level `var location` of a
    /// classic script (see `script_location`).
    pub(crate) fn find_script_location(&mut self, program: &Program) {
        if let Program::Script(s) = program {
            self.script_location = script_location(s);
        }
    }

    /// The identifier is the global `location`: unresolved, or a top-level
    /// `var location` of a classic script.
    fn is_global_location(&self, i: &Ident) -> bool {
        &*i.sym == "location" && (i.ctxt == self.rt_ctxt || Some(i.ctxt) == self.script_location)
    }

    /// `var …, location = v, …` with `location` the global
    /// ([`Self::is_global_location`]) → the other declarators as `var`
    /// statements and `RT.assignLocation(v);` in their order; `location`
    /// without an initializer is dropped. `None` if there is no such
    /// declarator (or `assign_location` is off).
    fn split_location_decl(&self, d: &mut VarDecl) -> Option<Vec<Stmt>> {
        if !self.config.assign_location || d.kind != VarDeclKind::Var {
            return None;
        }
        let global = |x: &VarDeclarator| matches!(&x.name, Pat::Ident(i) if self.is_global_location(&i.id));
        if !d.decls.iter().any(global) {
            return None;
        }
        let mut out = vec![];
        let mut run: Vec<VarDeclarator> = vec![];
        for x in std::mem::take(&mut d.decls) {
            if !global(&x) {
                run.push(x);
                continue;
            }
            if !run.is_empty() {
                out.push(Stmt::Decl(Decl::Var(Box::new(VarDecl { decls: std::mem::take(&mut run), ..d.clone() }))));
            }
            if let Some(init) = x.init {
                let call = self.rt_call("assignLocation", vec![*init]);
                out.push(Stmt::Expr(ExprStmt { span: x.span, expr: Box::new(call) }));
            }
        }
        if !run.is_empty() {
            out.push(Stmt::Decl(Decl::Var(Box::new(VarDecl { decls: run, ..d.clone() }))));
        }
        Some(out)
    }

    /// Records the identifier names of `program` (and the runtime name) for
    /// fresh temporaries.
    pub(crate) fn collect_names(&mut self, program: &Program) {
        let mut names = crate::assignments::Names::default();
        program.visit_with(&mut names);
        self.names = names.0;
        self.names.insert(self.config.runtime_name.clone());
    }

    /// A name `_<base>`, `_<base>2`, `_<base>3`, … not used in the program
    /// (Babel `generateUid`), from then on in use.
    fn fresh(&mut self, base: &str) -> Ident {
        let mut i = 1u32;
        let name = loop {
            let name: Atom = if i == 1 { format!("_{base}").into() } else { format!("_{base}{i}").into() };
            if !self.names.contains(&name) {
                break name;
            }
            i += 1;
        };
        self.names.insert(name.clone());
        Ident::new(name, DUMMY_SP, self.temp_ctxt)
    }

    /// Whether a node with this span, at the current position, is strict
    /// code; `false` without `strict_descriptions` and `direct_eval`.
    fn is_strict(&self, span: Span) -> bool {
        match self.strict {
            None => false,
            Some(_) if self.strict_fn => true,
            Some(c) if !span.is_dummy() => c.contains(span),
            Some(_) => self.strict_here,
        }
    }

    /// Enters a node with this span: returns the state to restore on exit.
    fn enter(&mut self, span: Span) -> bool {
        let outer = self.strict_here;
        if let Some(c) = self.strict {
            if !span.is_dummy() {
                self.strict_here = c.contains(span);
            }
        }
        outer
    }

    /// Enters a function (or class) that is strict by itself if `strict`.
    fn enter_fn(&mut self, span: Span, strict: bool) -> (bool, bool) {
        let outer = (self.strict_fn, self.enter(span));
        self.strict_fn |= strict && self.strict.is_some();
        outer
    }

    fn leave_fn(&mut self, (strict_fn, strict_here): (bool, bool)) {
        self.strict_fn = strict_fn;
        self.strict_here = strict_here;
    }

    /// `fields` with `strict: true` added when `strict`.
    fn with_strict<'f>(&self, mut fields: Vec<(&'f str, Expr)>, strict: bool) -> Vec<(&'f str, Expr)> {
        if strict {
            fields.push(("strict", Expr::Lit(Lit::Bool(Bool { span: DUMMY_SP, value: true }))));
        }
        fields
    }

    fn rt(&self) -> Expr {
        Ident::new(self.config.runtime_name.clone(), DUMMY_SP, self.rt_ctxt).into()
    }

    /// The runtime global itself: an unresolved identifier named like it.
    fn is_rt(&self, e: &Expr) -> bool {
        matches!(e, Expr::Ident(i) if i.sym == self.config.runtime_name && i.ctxt == self.rt_ctxt)
    }

    /// An identifier named like the runtime, bound or not: the object of a
    /// runtime member.
    fn is_rt_name(&self, e: &Expr) -> bool {
        matches!(e, Expr::Ident(i) if i.sym == self.config.runtime_name)
    }

    /// `rt.x` / `rt[k]` that `skip_runtime_members` leaves alone.
    fn is_runtime_member(&self, e: &Expr) -> bool {
        self.config.skip_runtime_members && matches!(e, Expr::Member(m) if self.is_rt_name(&m.obj))
    }

    /// The callee of a call that is not intercepted: a runtime member, or
    /// `rt.coercionResult` with `skip_coercion_results`.
    fn is_exempt_callee(&self, e: &Expr) -> bool {
        self.is_runtime_member(e)
            || (self.config.skip_coercion_results
                && matches!(e, Expr::Member(MemberExpr { obj, prop: MemberProp::Ident(p), .. })
                    if &*p.sym == "coercionResult" && self.is_rt_name(obj)))
    }

    /// A direct eval: a call whose callee is the identifier `eval` without
    /// a binding (parentheses around the callee are already dropped). An
    /// optional call `eval?.(x)` is an `OptChain`, not a `Call`.
    fn is_direct_eval(&self, e: &Expr) -> bool {
        self.config.direct_eval
            && matches!(e, Expr::Call(CallExpr { callee: Callee::Expr(c), .. })
                if matches!(&**c, Expr::Ident(i) if &*i.sym == "eval" && i.ctxt == self.rt_ctxt))
    }

    /// `eval(a, …)` → `eval(RT.prepareEval(a, …))` (`prepareEvalStrict` in
    /// strict code), the new call with the span of the original (it maps to
    /// `eval(`); `eval()` is kept.
    fn prepare_eval(&self, e: &mut Expr) {
        let Expr::Call(c) = e else { unreachable!() };
        if c.args.is_empty() {
            return;
        }
        let prepare = CallExpr {
            span: c.span,
            ctxt: SyntaxContext::empty(),
            callee: Callee::Expr(Box::new(self.rt_member(if self.is_strict(c.span) {
                "prepareEvalStrict"
            } else {
                "prepareEval"
            }))),
            args: std::mem::take(&mut c.args),
            type_args: None,
        };
        c.args = vec![Expr::Call(prepare).into()];
    }

    /// `location = v`, `location` the global (no binding in scope).
    /// Parentheses around the target are already dropped.
    fn is_location_assign(&self, e: &Expr) -> bool {
        self.config.assign_location
            && matches!(e, Expr::Assign(AssignExpr { op: AssignOp::Assign, left: AssignTarget::Simple(SimpleAssignTarget::Ident(i)), .. })
                if self.is_global_location(&i.id))
    }

    /// `location = v` → `RT.assignLocation(v)`, with the span of the
    /// assignment.
    fn assign_location(&self, e: &mut Expr) {
        let Expr::Assign(a) = take(e) else { unreachable!() };
        *e = CallExpr {
            span: a.span,
            ctxt: SyntaxContext::empty(),
            callee: Callee::Expr(Box::new(self.rt_member("assignLocation"))),
            args: vec![a.right.into()],
            type_args: None,
        }
        .into();
    }

    /// `RT.<name>(args)`
    fn rt_call(&self, name: &str, args: Vec<Expr>) -> Expr {
        CallExpr {
            span: DUMMY_SP,
            ctxt: SyntaxContext::empty(),
            callee: Callee::Expr(Box::new(self.rt_member(name))),
            args: args.into_iter().map(Into::into).collect(),
            type_args: None,
        }
        .into()
    }

    /// `for (LEFT in RIGHT) BODY`, `s` the loop or the outermost of its
    /// labels, children already visited →
    /// `{ const $o = RIGHT; for (const $k in RT.forInObject($o)) { LEFT =
    /// RT.forInKey($o, $k); BODY } }`, the labels kept on the loop.
    ///
    /// LEFT: a declaration keeps its kind (`var k = RT.forInKey(…)`); the
    /// initializer of an Annex B `for (var k = init in o)` is evaluated
    /// first, as before, by `var k = init;` ahead of `$o`. Any other head
    /// (identifier, member, pattern) is the target of an assignment
    /// statement; the global `location` goes through `RT.assignLocation`
    /// with `assign_location`. BODY is put in a block unless it is one (so a
    /// `let`-declared head and a body declaration of the same name stay in
    /// separate scopes). A `using` head (not valid JS in for-in) is left as
    /// it is.
    fn rewrite_for_in(&mut self, s: &mut Stmt) {
        let mut inner = &mut *s;
        while let Stmt::Labeled(l) = inner {
            inner = &mut l.body;
        }
        let Stmt::ForIn(f) = inner else { return };
        if matches!(f.left, ForHead::UsingDecl(_)) {
            return;
        }
        let obj = self.fresh("tfForInObject");
        let key = self.fresh("tfForInKey");
        let right = std::mem::replace(&mut f.right, Box::new(self.rt_call("forInObject", vec![obj.clone().into()])));
        let value = self.rt_call("forInKey", vec![obj.clone().into(), key.clone().into()]);
        let const_decl = |name: Ident, init: Option<Box<Expr>>| VarDecl {
            span: DUMMY_SP,
            ctxt: SyntaxContext::empty(),
            kind: VarDeclKind::Const,
            declare: false,
            decls: vec![VarDeclarator { span: DUMMY_SP, name: name.into(), init, definite: false }],
        };
        let head = std::mem::replace(&mut f.left, ForHead::VarDecl(Box::new(const_decl(key, None))));
        // `for (let k in RIGHT)`: RIGHT sees the head's bindings in their
        // temporal dead zone (`for (let k in k)` throws). A `let` of the names
        // RIGHT mentions, after `$o`, keeps that.
        let tdz = match &head {
            ForHead::VarDecl(d) if d.kind != VarDeclKind::Var => {
                let mut names = vec![];
                for x in &d.decls {
                    pat_names(&x.name, &mut names);
                }
                let mut used = crate::assignments::Names::default();
                right.visit_with(&mut used);
                names.retain(|i| used.0.contains(&i.sym));
                (!names.is_empty()).then(|| VarDecl {
                    span: DUMMY_SP,
                    ctxt: SyntaxContext::empty(),
                    kind: VarDeclKind::Let,
                    declare: false,
                    decls: names
                        .into_iter()
                        .map(|i| VarDeclarator { span: DUMMY_SP, name: i.into(), init: None, definite: false })
                        .collect(),
                })
            }
            _ => None,
        };
        let mut prologue = vec![];
        // `for (var location in o)`: the head declares nothing new, the key
        // is assigned to the global.
        let head = match head {
            ForHead::VarDecl(mut d) if self.config.assign_location && d.kind == VarDeclKind::Var && d.decls.len() == 1
                && matches!(&d.decls[0].name, Pat::Ident(i) if self.is_global_location(&i.id)) =>
            {
                let x = d.decls.pop().expect("one declarator");
                if let Some(init) = x.init {
                    prologue.push(Stmt::Expr(ExprStmt { span: x.span, expr: Box::new(self.rt_call("assignLocation", vec![*init])) }));
                }
                ForHead::Pat(Box::new(x.name))
            }
            head => head,
        };
        let assign_stmt = match head {
            ForHead::VarDecl(mut d) => {
                for decl in &mut d.decls {
                    if let Some(init) = decl.init.take() {
                        prologue.push(Stmt::Decl(Decl::Var(Box::new(VarDecl {
                            span: DUMMY_SP,
                            ctxt: d.ctxt,
                            kind: d.kind,
                            declare: false,
                            decls: vec![VarDeclarator { span: decl.span, name: decl.name.clone(), init: Some(init), definite: false }],
                        }))));
                    }
                }
                if let Some(decl) = d.decls.first_mut() {
                    decl.init = Some(Box::new(value));
                }
                Stmt::Decl(Decl::Var(d))
            }
            ForHead::Pat(p) => {
                let left = match AssignTarget::try_from(p) {
                    Ok(t) => t,
                    Err(p) => panic!("for-in head is not an assignment target: {p:?}"),
                };
                let mut e = Expr::Assign(AssignExpr { span: DUMMY_SP, op: AssignOp::Assign, left, right: Box::new(value) });
                if self.is_location_assign(&e) {
                    self.assign_location(&mut e);
                }
                Stmt::Expr(ExprStmt { span: DUMMY_SP, expr: Box::new(e) })
            }
            ForHead::UsingDecl(_) => unreachable!(),
        };
        let body = match *std::mem::take(&mut f.body) {
            Stmt::Block(b) => b,
            Stmt::Empty(_) => BlockStmt::default(),
            other => BlockStmt { stmts: vec![other], ..Default::default() },
        };
        f.body = Box::new(Stmt::Block(BlockStmt { stmts: vec![assign_stmt, Stmt::Block(body)], ..Default::default() }));
        let span = s.span();
        let mut stmts = prologue;
        stmts.push(Stmt::Decl(Decl::Var(Box::new(const_decl(obj, Some(right))))));
        if let Some(d) = tdz {
            stmts.push(Stmt::Decl(Decl::Var(Box::new(d))));
        }
        stmts.push(std::mem::take(s));
        *s = Stmt::Block(BlockStmt { span, ctxt: SyntaxContext::empty(), stmts });
    }

    /// `RT.<name>`
    fn rt_member(&self, name: &str) -> Expr {
        member(self.rt(), name, DUMMY_SP)
    }

    /// `E(x)` — Babel `EvaluatedExpression.ast`.
    fn evaluated(&self, e: Box<Expr>) -> Expr {
        if self.is_interception(&e) {
            match *e {
                Expr::Member(m) => return *m.obj,
                _ => unreachable!(),
            }
        }
        match *e {
            Expr::Ident(id) => self.new_rt("Identifier", arrow(Expr::Ident(id))),
            other => self.new_rt("RValue", other),
        }
    }

    /// `new RT.<class>(arg)`
    fn new_rt(&self, class: &str, arg: Expr) -> Expr {
        NewExpr {
            span: DUMMY_SP,
            ctxt: SyntaxContext::empty(),
            callee: Box::new(self.rt_member(class)),
            args: Some(vec![arg.into()]),
            type_args: None,
        }
        .into()
    }

    /// `() => E(x)`
    fn quoted(&self, e: Box<Expr>) -> Expr {
        arrow(self.evaluated(e))
    }

    /// `RT.intercept({type, ...fields}).value`, carrying the original span.
    fn intercepted(&self, span: Span, ty: &str, fields: Vec<(&str, Expr)>) -> Expr {
        let props = std::iter::once(("type", str_lit(ty)))
            .chain(fields)
            .map(|(k, v)| {
                PropOrSpread::Prop(Box::new(Prop::KeyValue(KeyValueProp {
                    key: PropName::Ident(IdentName::new(k.into(), DUMMY_SP)),
                    value: Box::new(v),
                })))
            })
            .collect();
        let call = CallExpr {
            span,
            ctxt: SyntaxContext::empty(),
            callee: Callee::Expr(Box::new(self.rt_member("intercept"))),
            args: vec![Expr::Object(ObjectLit { span: DUMMY_SP, props }).into()],
            type_args: None,
        };
        member(call.into(), "value", span)
    }

    fn intercept_member(&self, m: MemberExpr) -> Expr {
        let prop = match m.prop {
            MemberProp::Ident(name) => Box::new(str_lit(&name.sym)),
            MemberProp::Computed(c) => c.expr,
            // Private names do not survive ES5 lowering.
            MemberProp::PrivateName(_) => {
                panic!("MemberExpression with a private name is not supported by taintflow")
            }
        };
        let strict = self.config.strict_descriptions && self.is_strict(m.span);
        self.intercepted(
            m.span,
            "MemberExpression",
            self.with_strict(vec![("object", self.quoted(m.obj)), ("property", self.quoted(prop))], strict),
        )
    }

    fn quoted_args(&self, ty: &str, args: Vec<ExprOrSpread>) -> Expr {
        let elems = args
            .into_iter()
            .map(|a| {
                if a.spread.is_some() {
                    panic!(
                        "Some argument of {ty} is not Expression. \
                         Make sure you properly transpiled your source to ES5 before."
                    );
                }
                Some(self.evaluated(a.expr).into())
            })
            .collect();
        arrow(Expr::Array(ArrayLit { span: DUMMY_SP, elems }))
    }

    /// Returns the replacement for an already child-visited expression, if
    /// it is one of the intercepted node types.
    fn intercept_expr(&self, e: &mut Expr) -> Option<Expr> {
        let span = e.span();
        Some(match e {
            Expr::Member(_) if self.is_runtime_member(e) => return None,
            Expr::Call(CallExpr { callee: Callee::Expr(c), .. }) if self.is_exempt_callee(c) => return None,
            Expr::New(n) if self.is_runtime_member(&n.callee) => return None,
            Expr::Member(_) => {
                let Expr::Member(m) = take(e) else { unreachable!() };
                self.intercept_member(m)
            }
            Expr::Call(CallExpr { callee: Callee::Expr(_), .. }) => {
                let Expr::Call(c) = take(e) else { unreachable!() };
                let Callee::Expr(callee) = c.callee else { unreachable!() };
                self.intercepted(
                    span,
                    "CallExpression",
                    vec![
                        ("callee", self.quoted(callee)),
                        ("arguments", self.quoted_args("CallExpression", c.args)),
                    ],
                )
            }
            Expr::New(_) => {
                let Expr::New(n) = take(e) else { unreachable!() };
                self.intercepted(
                    span,
                    "NewExpression",
                    vec![
                        ("callee", self.quoted(n.callee)),
                        ("arguments", self.quoted_args("NewExpression", n.args.unwrap_or_default())),
                    ],
                )
            }
            Expr::Bin(_) => {
                let Expr::Bin(b) = take(e) else { unreachable!() };
                let ty = match b.op {
                    BinaryOp::LogicalAnd | BinaryOp::LogicalOr | BinaryOp::NullishCoalescing => {
                        "LogicalExpression"
                    }
                    _ => "BinaryExpression",
                };
                self.intercepted(
                    span,
                    ty,
                    vec![
                        ("operator", str_lit(b.op.as_str())),
                        ("left", self.quoted(b.left)),
                        ("right", self.quoted(b.right)),
                    ],
                )
            }
            Expr::Unary(_) => {
                let Expr::Unary(u) = take(e) else { unreachable!() };
                let strict = u.op == UnaryOp::Delete && self.config.strict_descriptions && self.is_strict(span);
                self.intercepted(
                    span,
                    "UnaryExpression",
                    self.with_strict(vec![("operator", str_lit(u.op.as_str())), ("argument", self.quoted(u.arg))], strict),
                )
            }
            _ => return None,
        })
    }
}

impl Intercept<'_> {
    /// Visits the children of `e`. A member callee of a call (or the member tag
    /// of a tagged template) is intercepted only if the whole node does not
    /// suspend: an intercepted call keeps the receiver through the runtime,
    /// a plain `o.m(await x)` must keep `o.m` plain so that `this` stays `o`.
    /// Its object and computed property are instrumented either way.
    fn visit_children_keep_this(&mut self, e: &mut Expr) {
        match callee_slot(e) {
            Some(callee) => {
                while let Expr::Paren(p) = &mut **callee {
                    *callee = std::mem::take(&mut p.expr);
                }
                if !callee.is_member() {
                    e.visit_mut_children_with(self);
                    // Not intercepted (it suspends), but its callee was
                    // (`(o.m || 0)(await x)`, `f()(await x)`): called as
                    // `RT.intercept(…).value(…)` it would get the interception
                    // as `this`; `(0, …)` keeps `this` undefined.
                    if self.suspends {
                        if let Some(callee) = callee_slot(e) {
                            if callee.is_member() {
                                let c = take(callee);
                                **callee = Expr::Seq(SeqExpr {
                                    span: DUMMY_SP,
                                    exprs: vec![Box::new(Expr::Lit(Lit::Num(Number::from(0.0)))), Box::new(c)],
                                });
                            }
                        }
                    }
                    return;
                }
            }
            None => return e.visit_mut_children_with(self),
        }
        {
            let Some(callee) = callee_slot(e) else { unreachable!() };
            let Expr::Member(m) = &mut **callee else { unreachable!() };
            m.obj.visit_mut_with(self);
            if let MemberProp::Computed(c) = &mut m.prop {
                c.expr.visit_mut_with(self);
            }
        }
        match e {
            Expr::Call(c) => c.args.visit_mut_with(self),
            Expr::TaggedTpl(t) => t.tpl.visit_mut_with(self),
            _ => unreachable!(),
        }
        if !self.suspends {
            let call = matches!(e, Expr::Call(_));
            let Some(callee) = callee_slot(e) else { unreachable!() };
            if if call { self.is_exempt_callee(callee) } else { self.is_runtime_member(callee) } {
                return;
            }
            let Expr::Member(m) = take(callee) else { unreachable!() };
            **callee = self.intercept_member(m);
        }
    }
}

/// The callee of a call / the tag of a tagged template.
fn callee_slot(e: &mut Expr) -> Option<&mut Box<Expr>> {
    match e {
        Expr::Call(CallExpr { callee: Callee::Expr(c), .. }) => Some(c),
        Expr::TaggedTpl(t) => Some(&mut t.tag),
        _ => None,
    }
}

impl VisitMut for Intercept<'_> {
    fn visit_mut_expr(&mut self, e: &mut Expr) {
        // Babel drops parentheses at parse time; `fixer` re-adds needed ones.
        while let Expr::Paren(p) = e {
            *e = *std::mem::take(&mut p.expr);
        }
        let strict_here = self.enter(e.span());
        let outer = std::mem::replace(&mut self.suspends, false);
        self.visit_children_keep_this(e);
        if matches!(e, Expr::Await(_) | Expr::Yield(_)) {
            self.suspends = true;
        }
        if self.is_direct_eval(e) {
            self.prepare_eval(e);
        } else if self.is_location_assign(e) {
            self.assign_location(e);
        } else if !self.suspends {
            if let Some(replacement) = self.intercept_expr(e) {
                *e = replacement;
            }
        }
        self.suspends |= outer;
        self.strict_here = strict_here;
    }

    fn visit_mut_stmts(&mut self, stmts: &mut Vec<Stmt>) {
        let mut i = 0;
        while i < stmts.len() {
            self.list_item = true;
            stmts[i].visit_mut_with(self);
            self.list_item = false;
            if let Stmt::Decl(Decl::Var(d)) = &mut stmts[i] {
                if let Some(split) = self.split_location_decl(d) {
                    let n = split.len();
                    stmts.splice(i..=i, split);
                    i += n;
                    continue;
                }
            }
            i += 1;
        }
    }

    fn visit_mut_stmt(&mut self, s: &mut Stmt) {
        let strict_here = self.enter(s.span());
        let list_item = std::mem::take(&mut self.list_item);
        let label_body = std::mem::take(&mut self.label_body);
        self.label_body = matches!(s, Stmt::Labeled(_));
        s.visit_mut_children_with(self);
        self.label_body = false;
        if self.config.for_in && !label_body {
            self.rewrite_for_in(s);
        }
        // Not in a list (`if (c) var location = v;`): a block of the parts.
        if !list_item {
            if let Stmt::Decl(Decl::Var(d)) = s {
                if let Some(split) = self.split_location_decl(d) {
                    *s = Stmt::Block(BlockStmt { span: d.span, ctxt: SyntaxContext::empty(), stmts: split });
                }
            }
        }
        self.strict_here = strict_here;
    }

    // Function boundaries: an `await`/`yield` inside does not suspend the
    // enclosing expression.
    fn visit_mut_function(&mut self, f: &mut Function) {
        let strict = self.enter_fn(f.span, body_is_strict(f.body.as_ref()));
        let outer = std::mem::replace(&mut self.suspends, false);
        f.visit_mut_children_with(self);
        self.suspends = outer;
        self.leave_fn(strict);
    }

    fn visit_mut_arrow_expr(&mut self, a: &mut ArrowExpr) {
        let directive = matches!(&*a.body, ArrowFunctionBody::FunctionBody(b) if has_use_strict(&b.stmts));
        let strict = self.enter_fn(a.span, directive);
        let outer = std::mem::replace(&mut self.suspends, false);
        a.visit_mut_children_with(self);
        self.suspends = outer;
        self.leave_fn(strict);
    }

    // Classes are gone after lowering; without lowering, a class is strict.
    fn visit_mut_class(&mut self, c: &mut Class) {
        let strict = self.enter_fn(c.span, true);
        let outer = std::mem::replace(&mut self.suspends, false);
        c.visit_mut_children_with(self);
        self.suspends = outer;
        self.leave_fn(strict);
    }

    /// `a.b = c` / `a.b++` targets: SWC keeps them out of `Expr`.
    fn visit_mut_simple_assign_target(&mut self, t: &mut SimpleAssignTarget) {
        while let SimpleAssignTarget::Paren(p) = t {
            match *std::mem::take(&mut p.expr) {
                Expr::Member(m) => *t = SimpleAssignTarget::Member(m),
                Expr::Ident(id) => *t = SimpleAssignTarget::Ident(id.into()),
                Expr::Paren(inner) => *t = SimpleAssignTarget::Paren(inner),
                other => {
                    p.expr = Box::new(other);
                    break;
                }
            }
        }
        let outer = std::mem::replace(&mut self.suspends, false);
        t.visit_mut_children_with(self);
        let suspends = self.suspends;
        self.suspends |= outer;
        if suspends {
            return;
        }
        if let SimpleAssignTarget::Member(m) = t {
            if self.config.skip_runtime_members && self.is_rt_name(&m.obj) {
                return;
            }
            let m = std::mem::replace(m, MemberExpr::default());
            match self.intercept_member(m) {
                Expr::Member(out) => *t = SimpleAssignTarget::Member(out),
                _ => unreachable!(),
            }
        }
    }

    // Release of conditions (Babel `visitor/{If,Conditional,While,DoWhile,For,
    // Switch,SwitchCase}.ts`): on exit, after the test was intercepted.
    fn visit_mut_if_stmt(&mut self, n: &mut IfStmt) {
        n.visit_mut_children_with(self);
        release::release(self.rt(), &mut n.test);
    }

    fn visit_mut_cond_expr(&mut self, n: &mut CondExpr) {
        n.visit_mut_children_with(self);
        release::release(self.rt(), &mut n.test);
    }

    fn visit_mut_while_stmt(&mut self, n: &mut WhileStmt) {
        n.visit_mut_children_with(self);
        release::release(self.rt(), &mut n.test);
    }

    fn visit_mut_do_while_stmt(&mut self, n: &mut DoWhileStmt) {
        n.visit_mut_children_with(self);
        release::release(self.rt(), &mut n.test);
    }

    fn visit_mut_for_stmt(&mut self, n: &mut ForStmt) {
        n.visit_mut_children_with(self);
        // `for (var location = v; …)`: only when every declarator is the
        // global `location`, the init becomes the calls (a mixed list would
        // need its other declarations hoisted; it is left as it is).
        if let Some(VarDeclOrExpr::VarDecl(d)) = &mut n.init {
            let all = d.kind == VarDeclKind::Var
                && d.decls.iter().all(|x| matches!(&x.name, Pat::Ident(i) if self.is_global_location(&i.id)));
            if all {
                if let Some(split) = self.split_location_decl(d) {
                    let exprs: Vec<Box<Expr>> = split
                        .into_iter()
                        .map(|s| match s {
                            Stmt::Expr(e) => e.expr,
                            _ => unreachable!(),
                        })
                        .collect();
                    n.init = match exprs.len() {
                        0 => None,
                        1 => Some(VarDeclOrExpr::Expr(exprs.into_iter().next().unwrap())),
                        _ => Some(VarDeclOrExpr::Expr(Box::new(Expr::Seq(SeqExpr { span: DUMMY_SP, exprs })))),
                    };
                }
            }
        }
        if let Some(t) = &mut n.test {
            release::release(self.rt(), t);
        }
    }

    fn visit_mut_switch_stmt(&mut self, n: &mut SwitchStmt) {
        n.visit_mut_children_with(self);
        release::release(self.rt(), &mut n.discriminant);
    }

    fn visit_mut_switch_case(&mut self, n: &mut SwitchCase) {
        n.visit_mut_children_with(self);
        if let Some(t) = &mut n.test {
            release::release(self.rt(), t);
        }
    }

    /// Leave optional chains as they are (lowered before this pass); still
    /// intercept inside their sub-expressions, as Babel does.
    fn visit_mut_opt_chain_expr(&mut self, o: &mut OptChainExpr) {
        o.visit_mut_children_with(self);
    }
}

impl Intercept<'_> {
    /// Our own output: `RT.intercept(...).value` (non-computed `value` over a call).
    fn is_interception(&self, e: &Expr) -> bool {
        matches!(e, Expr::Member(MemberExpr { obj, prop: MemberProp::Ident(p), .. })
            if &*p.sym == "value" && matches!(&**obj, Expr::Call(CallExpr {
                callee: Callee::Expr(c), ..
            }) if self.is_rt_intercept(c)))
    }

    fn is_rt_intercept(&self, e: &Expr) -> bool {
        matches!(e, Expr::Member(MemberExpr { obj, prop: MemberProp::Ident(p), .. })
            if &*p.sym == "intercept" && self.is_rt(obj))
    }
}

fn take(e: &mut Expr) -> Expr {
    std::mem::replace(e, Expr::Invalid(Invalid { span: DUMMY_SP }))
}

fn member(obj: Expr, name: &str, span: Span) -> Expr {
    MemberExpr {
        span,
        obj: Box::new(obj),
        prop: MemberProp::Ident(IdentName::new(name.into(), DUMMY_SP)),
    }
    .into()
}

fn str_lit(s: &str) -> Expr {
    Expr::Lit(Lit::Str(Str { span: DUMMY_SP, value: s.into(), raw: None }))
}

/// `() => body`
fn arrow(body: Expr) -> Expr {
    ArrowExpr {
        span: DUMMY_SP,
        ctxt: SyntaxContext::empty(),
        params: vec![],
        body: Box::new(ArrowFunctionBody::Expr(Box::new(body))),
        is_async: false,
        is_generator: false,
        type_params: None,
        return_type: None,
    }
    .into()
}

/// The context of the top-level `var location` of a classic script: a
/// `var` declarator `location` outside functions (not the one of a catch
/// parameter `location`, which a `var` in its block assigns). `None` if
/// there is none, or if the script also has a top-level function, class,
/// `let` or `const` named `location` (a browser refuses to run such a
/// script: the global object's `location` is not configurable).
fn script_location(s: &Script) -> Option<SyntaxContext> {
    let lexical = s.body.iter().any(|st| match st {
        Stmt::Decl(Decl::Fn(f)) => &*f.ident.sym == "location",
        Stmt::Decl(Decl::Class(c)) => &*c.ident.sym == "location",
        Stmt::Decl(Decl::Var(d)) => {
            d.kind != VarDeclKind::Var && d.decls.iter().any(|x| matches!(&x.name, Pat::Ident(i) if &*i.id.sym == "location"))
        }
        _ => false,
    });
    if lexical {
        return None;
    }
    let mut v = TopVars(None);
    s.visit_with(&mut v);
    v.0
}

struct TopVars(Option<SyntaxContext>);

impl Visit for TopVars {
    fn visit_var_decl(&mut self, d: &VarDecl) {
        if d.kind == VarDeclKind::Var {
            for x in &d.decls {
                if let Pat::Ident(i) = &x.name {
                    if &*i.id.sym == "location" {
                        self.0.get_or_insert(i.id.ctxt);
                    }
                }
            }
        }
        d.visit_children_with(self);
    }
    fn visit_catch_clause(&mut self, c: &CatchClause) {
        let binds = matches!(&c.param, Some(Pat::Ident(i)) if &*i.id.sym == "location");
        if !binds {
            c.visit_children_with(self);
        }
    }
    fn visit_function(&mut self, _: &Function) {}
    fn visit_arrow_expr(&mut self, _: &ArrowExpr) {}
    fn visit_class(&mut self, _: &Class) {}
    fn visit_getter_prop(&mut self, _: &GetterProp) {}
    fn visit_setter_prop(&mut self, _: &SetterProp) {}
}

/// The names a binding pattern declares (not those in default values).
fn pat_names(p: &Pat, out: &mut Vec<Ident>) {
    match p {
        Pat::Ident(i) => out.push(i.id.clone()),
        Pat::Array(a) => a.elems.iter().flatten().for_each(|e| pat_names(e, out)),
        Pat::Object(o) => {
            for prop in &o.props {
                match prop {
                    ObjectPatProp::KeyValue(kv) => pat_names(&kv.value, out),
                    ObjectPatProp::Assign(a) => out.push(a.key.id.clone()),
                    ObjectPatProp::Rest(r) => pat_names(&r.arg, out),
                }
            }
        }
        Pat::Rest(r) => pat_names(&r.arg, out),
        Pat::Assign(a) => pat_names(&a.left, out),
        Pat::Expr(_) | Pat::Invalid(_) => {}
    }
}
