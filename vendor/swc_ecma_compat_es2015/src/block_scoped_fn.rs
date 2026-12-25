use rustc_hash::{FxHashMap, FxHashSet};
use swc_atoms::Atom;
use swc_common::{util::take::Take, Mark, SyntaxContext, DUMMY_SP};
use swc_ecma_ast::*;
use swc_ecma_utils::{find_pat_ids, IdentUsageFinder};
use swc_ecma_visit::{noop_visit_mut_type, visit_mut_pass, Visit, VisitMut, VisitMutWith, VisitWith};

pub fn block_scoped_functions() -> impl Pass {
    visit_mut_pass(BlockScopedFns {
        only_generators: false,
        frozen: false,
        ..Default::default()
    })
}

/// taintflow-rs patch: [block_scoped_functions] inside the bodies of
/// generator functions only (not in ordinary functions nested in them), for
/// a pipeline that keeps `let` and runs `generator_block_scoping` next: the
/// `let` it makes becomes a `var` there. Elsewhere a function declared in a
/// block is left to the engine (in sloppy mode it is also a `var` of the
/// enclosing function, which a `let` would not be). Async functions must
/// already be generators.
pub fn generator_block_scoped_functions() -> impl Pass {
    visit_mut_pass(BlockScopedFns {
        only_generators: true,
        frozen: true,
        ..Default::default()
    })
}

thread_local! {
    static ASYNC_DECLARATIONS: std::cell::RefCell<rustc_hash::FxHashSet<swc_common::BytePos>> = Default::default();
}

/// taintflow-rs patch: the start positions of the names of the async
/// function (and async generator) declarations of the program, taken before
/// async lowering makes them plain functions: Annex B.3.3 does not apply to
/// them. By declaration, not binding: the resolver gives a plain function
/// of the same name in the same function the same id. For the passes that
/// follow on this thread; an empty set (the default) for none.
pub fn set_async_declarations(ids: rustc_hash::FxHashSet<swc_common::BytePos>) {
    ASYNC_DECLARATIONS.with(|a| *a.borrow_mut() = ids);
}

thread_local! {
    static STRICT_CONTEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// taintflow-rs patch: the script runs in a strict context (all of it is
/// strict code without a "use strict" directive), for the passes that
/// follow on this thread: Annex B.3.3 never applies. The resolver does not
/// know it and hoists block functions as in sloppy mode code, so they are
/// still made the block's own (as where a `var` would clash). Default
/// `false`.
pub fn set_strict_context(strict: bool) {
    STRICT_CONTEXT.set(strict);
}

#[derive(Default)]
struct BlockScopedFns {
    /// taintflow-rs patch: see [generator_block_scoped_functions].
    only_generators: bool,
    /// taintflow-rs patch: outside a generator function body, with
    /// `only_generators`.
    frozen: bool,

    /// taintflow-rs patch (Annex B.3.3, see [BlockScopedFns::annex_b]): in
    /// strict mode code (a module, a class, a "use strict" function).
    strict: bool,
    /// taintflow-rs patch: a script in a strict context (see
    /// [set_strict_context]).
    strict_context: bool,
    /// taintflow-rs patch: the names declared with `let`, `const`, `class`
    /// or `using`, or bound by a parameter or a destructuring catch
    /// parameter, by the enclosing scopes; those of the current function
    /// (or script) start at `lexical_base`.
    lexical: Vec<Atom>,
    lexical_base: usize,
    /// taintflow-rs patch: the simple catch parameters enclosing the code
    /// in the current function, from `catch_base`.
    catch_params: Vec<Atom>,
    catch_base: usize,
    /// taintflow-rs patch: inside a `with` body of the current function.
    in_with: bool,
    /// taintflow-rs patch: the `var`s to declare in the current function
    /// (or script), see [BlockScopedFns::annex_b].
    vars: Vec<Id>,
    /// taintflow-rs patch: references to rename in the block being visited:
    /// the binding the resolver gave to a function declared in the block
    /// (which is also the `var` of the enclosing function when Annex B
    /// applies) → the block's own binding.
    renames: FxHashMap<Id, Id>,
    /// taintflow-rs patch: where a `var` would clash, the resolver may have
    /// bound references inside the block to the clashing binding around
    /// it: every reference to a name of `free` inside the block that is not
    /// to a binding declared in the block → the block's own binding.
    free: FxHashMap<Atom, (Id, FxHashSet<Id>)>,
    /// taintflow-rs patch: the bindings of such loop heads (see
    /// [BlockScopedFns::annex_b]), not renamed where declared.
    loop_heads: FxHashSet<Id>,
    /// taintflow-rs patch: the block bindings made by `renames`, with the
    /// `var` to assign when the declaration is evaluated (if Annex B
    /// applies) and the function's name in the source.
    block_fns: FxHashMap<Id, (Option<Id>, Atom)>,
}

/// taintflow-rs patch: a generator or async function (made a plain
/// function by async lowering), which Annex B.3.3 leaves alone.
fn not_plain(decl: &FnDecl) -> bool {
    decl.function.is_generator
        || decl.function.is_async
        || ASYNC_DECLARATIONS.with(|a| a.borrow().contains(&decl.ident.span.lo))
}

/// taintflow-rs patch: the names a statement list declares with `let`,
/// `const`, `class` or `using`, and, in a block (`in_block`), with a
/// generator or async function declaration (lexical there, as a plain one
/// is too, but engines let a plain one of an enclosing block not clash).
fn lexical_names(stmts: &[Stmt], in_block: bool, out: &mut Vec<Atom>) {
    for s in stmts {
        match s {
            Stmt::Decl(Decl::Fn(f)) if in_block && not_plain(f) => out.push(f.ident.sym.clone()),
            Stmt::Decl(Decl::Var(v)) if v.kind != VarDeclKind::Var => {
                out.extend(find_pat_ids::<_, Id>(&v.decls).into_iter().map(|i| i.0))
            }
            Stmt::Decl(Decl::Class(c)) => out.push(c.ident.sym.clone()),
            Stmt::Decl(Decl::Using(u)) => {
                out.extend(find_pat_ids::<_, Id>(&u.decls).into_iter().map(|i| i.0))
            }
            _ => {}
        }
    }
}

fn has_use_strict(stmts: &[Stmt]) -> bool {
    stmts
        .iter()
        .take_while(|s| s.can_precede_directive())
        .any(|s| s.is_use_strict())
}

/// taintflow-rs patch: puts `var a, b;` after the directives of `stmts`.
fn declare_vars(stmts: &mut Vec<Stmt>, vars: Vec<Id>) {
    if vars.is_empty() {
        return;
    }
    let at = stmts.iter().take_while(|s| s.can_precede_directive()).count();
    let decl = VarDecl {
        span: DUMMY_SP,
        kind: VarDeclKind::Var,
        decls: vars
            .into_iter()
            .map(|id| VarDeclarator {
                span: DUMMY_SP,
                name: Ident::from(id).into(),
                init: None,
                definite: false,
            })
            .collect(),
        ..Default::default()
    };
    stmts.insert(at, decl.into());
}

impl BlockScopedFns {
    /// taintflow-rs patch: visits a function's children with `frozen` set
    /// as [generator_block_scoped_functions] wants it, as a new `var` scope
    /// whose parameters bind `params` and whose body is `body`. The `var`s
    /// the body needs are declared at its start.
    fn with_fn<T: VisitMutWith<Self>>(
        &mut self,
        is_generator: bool,
        params: Vec<Atom>,
        body: for<'a> fn(&'a mut T) -> Option<&'a mut Vec<Stmt>>,
        n: &mut T,
    ) {
        let old_frozen = self.frozen;
        if self.only_generators {
            self.frozen = !is_generator;
        }
        let old_strict = self.strict;
        let old_lexical = (self.lexical.len(), self.lexical_base);
        let old_catch = (self.catch_params.len(), self.catch_base);
        let old_with = std::mem::take(&mut self.in_with);
        let old_vars = std::mem::take(&mut self.vars);
        self.lexical_base = self.lexical.len();
        self.catch_base = self.catch_params.len();
        self.lexical.extend(params);
        if let Some(stmts) = body(n) {
            self.strict |= has_use_strict(stmts);
            lexical_names(stmts, false, &mut self.lexical);
        }

        n.visit_mut_children_with(self);

        let vars = std::mem::replace(&mut self.vars, old_vars);
        if let Some(stmts) = body(n) {
            declare_vars(stmts, vars);
        }
        self.in_with = old_with;
        self.catch_params.truncate(old_catch.0);
        self.catch_base = old_catch.1;
        self.lexical.truncate(old_lexical.0);
        self.lexical_base = old_lexical.1;
        self.strict = old_strict;
        self.frozen = old_frozen;
    }

    /// taintflow-rs patch: undoes what [BlockScopedFns::annex_b] (or the
    /// `case` clause handling) changed.
    fn restore(&mut self, saved: Saved) {
        for (id, old) in saved.ids.into_iter().rev() {
            match old {
                Some(old) => self.renames.insert(id, old),
                None => self.renames.remove(&id),
            };
        }
        for (sym, old) in saved.free.into_iter().rev() {
            match old {
                Some(old) => self.free.insert(sym, old),
                None => self.free.remove(&sym),
            };
        }
    }

    /// taintflow-rs patch: visits `n` with the names `names` declared in
    /// the block scope it makes.
    fn with_lexical<T: VisitMutWith<Self> + ?Sized>(&mut self, names: Vec<Atom>, n: &mut T) {
        let len = self.lexical.len();
        self.lexical.extend(names);
        n.visit_mut_children_with(self);
        self.lexical.truncate(len);
    }

    /// taintflow-rs patch: Annex B.3.3 (block-level function declarations,
    /// web legacy compatibility). In sloppy mode code, a plain function (not
    /// a generator, not async) declared in a block is also a `var` of the
    /// enclosing function (or script), `undefined` until the declaration is
    /// evaluated, which then assigns it the block's function: unless a
    /// `var` of that name would clash with a `let`, `const`, `class` or
    /// parameter of an enclosing scope.
    ///
    /// The resolver hoists the declaration of every sloppy block function to
    /// the enclosing function, clash or not, with every reference there that
    /// no closer binding takes; where it clashes, it binds references inside
    /// the block to the clashing binding instead. Here, for each such
    /// declaration of `stmts`, the references inside the block get a new
    /// block binding (`renames`, and `free` where it clashes) and the
    /// declaration becomes a `let` of it (named as in the source):
    /// - Annex B applies: `_$f`, `var f` is declared (see [declare_vars])
    ///   and `f = _$f;` put where the declaration was. Where block scoping
    ///   is not applied, or the function refers to its own name, the
    ///   declaration is kept instead and the engine does the same.
    /// - it does not (a clash, a generator, an async function): a new `f`
    ///   (`_$f` where block scoping is not applied); references outside the
    ///   block then name nothing the block declares. Also where block
    ///   scoping is not applied: a kept declaration would be hoisted by the
    ///   engine (as a plain function, or past the clashing binding once
    ///   renamed).
    ///
    /// As engines do, a function of the same name declared in an enclosing
    /// block does not prevent it. Left as before: strict mode code, a name
    /// bound by an enclosing simple catch parameter (B.3.5), `arguments`,
    /// and blocks inside `with`.
    fn annex_b(&mut self, stmts: &[Stmt]) -> Saved {
        let mut saved = Saved::default();
        if self.strict || self.in_with {
            return saved;
        }
        for s in stmts {
            let Stmt::Decl(Decl::Fn(decl)) = s else {
                continue;
            };
            let sym = &decl.ident.sym;
            if decl.declare
                || &**sym == "arguments"
                || self.catch_params[self.catch_base..].contains(sym)
            {
                continue;
            }
            let id = decl.ident.to_id();
            if saved.ids.iter().any(|(i, _)| *i == id) {
                continue;
            }
            // Only plain functions (not generators, not async functions,
            // which async lowering made plain before this pass).
            let plain = !not_plain(decl);
            let applies = plain
                && !self.strict_context
                && !self.lexical[self.lexical_base..].contains(sym);
            // Kept as a declaration, the engine applies Annex B itself.
            if applies && (self.frozen || IdentUsageFinder::find(&decl.ident, &decl.function)) {
                continue;
            }
            let ctxt = SyntaxContext::empty().apply_mark(Mark::fresh(Mark::root()));
            // Where block scoping is not applied, also a new name: a `let`
            // of a lowered loop head can share the block.
            let block_id: Id = if applies || self.frozen {
                (format!("_${sym}").into(), ctxt)
            } else {
                (sym.clone(), ctxt)
            };
            self.block_fns
                .insert(block_id.clone(), (applies.then(|| id.clone()), sym.clone()));
            if !applies && !saved.free.iter().any(|(s, _)| s == sym) {
                let mut declared = Declared { sym, ids: FxHashSet::default() };
                for s in stmts {
                    match s {
                        // A `let` of the block itself named like its function
                        // is a loop head moved into the body by lowering: the
                        // function shadows it there.
                        // (Its declaration keeps its binding.)
                        Stmt::Decl(Decl::Var(v)) if v.kind != VarDeclKind::Var => {
                            for d in &v.decls {
                                match &d.name {
                                    Pat::Ident(i) if i.sym == *sym => {
                                        self.loop_heads.insert(i.to_id());
                                    }
                                    p => p.visit_with(&mut declared),
                                }
                                d.init.visit_with(&mut declared);
                            }
                        }
                        _ => s.visit_with(&mut declared),
                    }
                }
                let old = self.free.insert(sym.clone(), (block_id.clone(), declared.ids));
                saved.free.push((sym.clone(), old));
            }
            let old = self.renames.insert(id.clone(), block_id);
            saved.ids.push((id, old));
        }
        saved
    }
}

impl VisitMut for BlockScopedFns {
    noop_visit_mut_type!(fail);

    fn visit_mut_ident(&mut self, i: &mut Ident) {
        if self.renames.is_empty() {
            return;
        }
        let id = (i.sym.clone(), i.ctxt);
        let to = self.renames.get(&id).or_else(|| match self.free.get(&i.sym) {
            Some((to, declared)) if !declared.contains(&id) => Some(to),
            _ => None,
        });
        if let Some((sym, ctxt)) = to {
            i.sym = sym.clone();
            i.ctxt = *ctxt;
        }
    }

    fn visit_mut_var_declarator(&mut self, n: &mut VarDeclarator) {
        match &n.name {
            Pat::Ident(i) if self.loop_heads.contains(&i.to_id()) => n.init.visit_mut_with(self),
            _ => n.visit_mut_children_with(self),
        }
    }

    fn visit_mut_script(&mut self, n: &mut Script) {
        self.strict = has_use_strict(&n.body);
        self.strict_context = STRICT_CONTEXT.get();
        lexical_names(&n.body, false, &mut self.lexical);
        n.visit_mut_children_with(self);
        let vars = self.vars.take();
        declare_vars(&mut n.body, vars);
    }

    fn visit_mut_module(&mut self, n: &mut Module) {
        self.strict = true;
        n.visit_mut_children_with(self);
    }

    fn visit_mut_class(&mut self, n: &mut Class) {
        let old = self.strict;
        self.strict = true;
        n.visit_mut_children_with(self);
        self.strict = old;
    }

    fn visit_mut_function(&mut self, n: &mut Function) {
        let is_generator = n.is_generator;
        let params = find_pat_ids::<_, Id>(&n.params).into_iter().map(|i| i.0).collect();
        self.with_fn(is_generator, params, |n: &mut Function| n.body.as_mut().map(|b| &mut b.stmts), n);
    }

    fn visit_mut_arrow_expr(&mut self, n: &mut ArrowExpr) {
        let params = find_pat_ids::<_, Id>(&n.params).into_iter().map(|i| i.0).collect();
        self.with_fn(
            false,
            params,
            |n: &mut ArrowExpr| match &mut *n.body {
                ArrowFunctionBody::FunctionBody(b) => Some(&mut b.stmts),
                ArrowFunctionBody::Expr(_) => None,
            },
            n,
        );
    }

    fn visit_mut_constructor(&mut self, n: &mut Constructor) {
        let params = find_pat_ids::<_, Id>(&n.params).into_iter().map(|i| i.0).collect();
        self.with_fn(false, params, |n: &mut Constructor| n.body.as_mut().map(|b| &mut b.stmts), n);
    }

    fn visit_mut_for_stmt(&mut self, n: &mut ForStmt) {
        let names = match &n.init {
            Some(VarDeclOrExpr::VarDecl(v)) if v.kind != VarDeclKind::Var => {
                find_pat_ids::<_, Id>(&v.decls).into_iter().map(|i| i.0).collect()
            }
            _ => vec![],
        };
        self.with_lexical(names, n);
    }

    fn visit_mut_for_in_stmt(&mut self, n: &mut ForInStmt) {
        let names = head_names(&n.left);
        self.with_lexical(names, n);
    }

    fn visit_mut_for_of_stmt(&mut self, n: &mut ForOfStmt) {
        let names = head_names(&n.left);
        self.with_lexical(names, n);
    }

    fn visit_mut_switch_stmt(&mut self, n: &mut SwitchStmt) {
        let mut names = vec![];
        for c in &n.cases {
            lexical_names(&c.cons, true, &mut names);
        }
        self.with_lexical(names, n);
    }

    /// taintflow-rs patch: a generator or async function declared directly
    /// in a `case` clause of sloppy mode code. Kept there, it is a plain
    /// function once lowered, which the engine would also make a `var` of
    /// the enclosing function (Annex B.3.3). It is the switch's own: hoisted
    /// to the start of its case block (callable from every case). Now
    /// `switch (d) { case 1: function* f() {} }` becomes
    /// `{ let _$f = function* f() {}; switch (d) { case 1: } }`, with the
    /// references inside the cases to `_$f` (as in a block, see
    /// [BlockScopedFns::annex_b]); the discriminant is outside that scope.
    fn visit_mut_stmt(&mut self, n: &mut Stmt) {
        let Stmt::Switch(sw) = n else {
            return n.visit_mut_children_with(self);
        };
        if self.strict
            || !sw.cases.iter().any(|c| {
                c.cons
                    .iter()
                    .any(|s| matches!(s, Stmt::Decl(Decl::Fn(f)) if !f.declare && not_plain(f)))
            })
        {
            return sw.visit_mut_with(self);
        }
        sw.discriminant.visit_mut_with(self);

        let mut saved = Saved::default();
        let all: Vec<&Stmt> = sw.cases.iter().flat_map(|c| c.cons.iter()).collect();
        for s in &all {
            let Stmt::Decl(Decl::Fn(decl)) = s else {
                continue;
            };
            if decl.declare || !not_plain(decl) {
                continue;
            }
            let id = decl.ident.to_id();
            if saved.ids.iter().any(|(i, _)| *i == id) {
                continue;
            }
            let sym = &decl.ident.sym;
            let ctxt = SyntaxContext::empty().apply_mark(Mark::fresh(Mark::root()));
            let block_id: Id = (format!("_${sym}").into(), ctxt);
            self.block_fns.insert(block_id.clone(), (None, sym.clone()));
            if !saved.free.iter().any(|(s, _)| s == sym) {
                let mut declared = Declared { sym, ids: FxHashSet::default() };
                all.iter().for_each(|s| s.visit_with(&mut declared));
                declared.ids.remove(&id);
                let old = self.free.insert(sym.clone(), (block_id.clone(), declared.ids));
                saved.free.push((sym.clone(), old));
            }
            let old = self.renames.insert(id.clone(), block_id);
            saved.ids.push((id, old));
        }
        let mut names = vec![];
        for c in &sw.cases {
            lexical_names(&c.cons, true, &mut names);
        }
        let len = self.lexical.len();
        self.lexical.extend(names);
        sw.cases.visit_mut_with(self);
        self.lexical.truncate(len);
        self.restore(saved);

        let mut lets: Vec<Stmt> = vec![];
        for c in &mut sw.cases {
            c.cons.retain_mut(|s| {
                let Stmt::Decl(Decl::Fn(decl)) = s else {
                    return true;
                };
                let Some((_, name)) = self.block_fns.get(&decl.ident.to_id()) else {
                    return true;
                };
                let fn_ident = Ident::new(
                    name.clone(),
                    decl.ident.span,
                    SyntaxContext::empty().apply_mark(Mark::fresh(Mark::root())),
                );
                lets.push(
                    VarDecl {
                        span: DUMMY_SP,
                        kind: VarDeclKind::Let,
                        decls: vec![VarDeclarator {
                            span: DUMMY_SP,
                            name: decl.ident.clone().into(),
                            init: Some(Box::new(Expr::Fn(FnExpr {
                                ident: Some(fn_ident),
                                function: decl.function.take(),
                            }))),
                            definite: false,
                        }],
                        ..Default::default()
                    }
                    .into(),
                );
                false
            });
        }
        let sw = n.take();
        lets.push(sw);
        *n = BlockStmt {
            stmts: lets,
            ..Default::default()
        }
        .into();
    }

    fn visit_mut_catch_clause(&mut self, n: &mut CatchClause) {
        match &n.param {
            Some(Pat::Ident(i)) => {
                self.catch_params.push(i.sym.clone());
                n.visit_mut_children_with(self);
                self.catch_params.pop();
            }
            p => {
                let names = find_pat_ids::<_, Id>(p).into_iter().map(|i| i.0).collect();
                self.with_lexical(names, n);
            }
        }
    }

    fn visit_mut_with_stmt(&mut self, n: &mut WithStmt) {
        n.obj.visit_mut_with(self);
        let old = std::mem::replace(&mut self.in_with, true);
        n.body.visit_mut_with(self);
        self.in_with = old;
    }

    fn visit_mut_block_stmt(&mut self, n: &mut BlockStmt) {
        // The block's own `let`s count too: lowering of a `for (let f of …)`
        // head (run before this pass where block scoping is not applied)
        // moves it into the body.
        let len = self.lexical.len();
        lexical_names(&n.stmts, true, &mut self.lexical);
        let saved = self.annex_b(&n.stmts);
        n.visit_mut_children_with(self);
        self.lexical.truncate(len);
        self.restore(saved);
        // taintflow-rs patch: where block scoping is not applied, only the
        // declarations that [BlockScopedFns::annex_b] makes the block's own.
        let frozen = self.frozen;
        if frozen
            && !n.stmts.iter().any(|s| {
                matches!(s, Stmt::Decl(Decl::Fn(d)) if self.block_fns.contains_key(&d.ident.to_id()))
            })
        {
            return;
        }

        let mut stmts = Vec::with_capacity(n.stmts.len());
        let mut extra_stmts = Vec::with_capacity(n.stmts.len());

        for stmt in n.stmts.take() {
            if let Stmt::Expr(ExprStmt { ref expr, .. }) = stmt {
                if let Expr::Lit(Lit::Str(..)) = &**expr {
                    stmts.push(stmt);
                    continue;
                }
            }

            if let Stmt::Decl(Decl::Fn(decl)) = stmt {
                // taintflow-rs patch: Annex B.3.3, see [BlockScopedFns::annex_b].
                let annex_b = self.block_fns.get(&decl.ident.to_id()).cloned();
                // Kept unless made the block's own there: where block
                // scoping is not applied, and (as upstream) when it refers
                // to itself.
                if annex_b.is_none() && (frozen || IdentUsageFinder::find(&decl.ident, &decl.function)) {
                    extra_stmts.push(decl.into());
                    continue;
                }
                let mut fn_ident = decl.ident.clone();
                let (var, name) = annex_b.unzip();
                if let Some(name) = name {
                    // Named as in the source (the body refers to the block
                    // binding, if at all).
                    fn_ident = Ident::new(
                        name,
                        decl.ident.span,
                        SyntaxContext::empty().apply_mark(Mark::fresh(Mark::root())),
                    );
                }
                if let Some(var) = var.flatten() {
                    if !self.vars.contains(&var) {
                        self.vars.push(var.clone());
                    }
                    extra_stmts.push(
                        ExprStmt {
                            span: DUMMY_SP,
                            expr: AssignExpr {
                                span: DUMMY_SP,
                                op: AssignOp::Assign,
                                left: BindingIdent::from(Ident::from(var)).into(),
                                right: Ident::from(decl.ident.to_id()).into(),
                            }
                            .into(),
                        }
                        .into(),
                    );
                }
                stmts.push(
                    VarDecl {
                        span: DUMMY_SP,
                        kind: VarDeclKind::Let,
                        decls: vec![VarDeclarator {
                            span: DUMMY_SP,
                            name: decl.ident.clone().into(),
                            init: Some(Box::new(Expr::Fn(FnExpr {
                                ident: Some(fn_ident),
                                function: decl.function,
                            }))),
                            definite: false,
                        }],
                        ..Default::default()
                    }
                    .into(),
                )
            } else {
                extra_stmts.push(stmt)
            }
        }

        stmts.append(&mut extra_stmts);

        n.stmts = stmts
    }
}

/// taintflow-rs patch: what [BlockScopedFns::annex_b] changed, to restore
/// after the block.
#[derive(Default)]
struct Saved {
    ids: Vec<(Id, Option<Id>)>,
    free: Vec<(Atom, Option<(Id, FxHashSet<Id>)>)>,
}

/// taintflow-rs patch: the bindings named `sym` declared in a block (not
/// assignment targets).
struct Declared<'a> {
    sym: &'a Atom,
    ids: FxHashSet<Id>,
}

impl Declared<'_> {
    fn add(&mut self, i: &Ident) {
        if i.sym == *self.sym {
            self.ids.insert(i.to_id());
        }
    }
    fn pat(&mut self, p: &Pat) {
        for id in find_pat_ids::<_, Id>(p) {
            if id.0 == *self.sym {
                self.ids.insert(id);
            }
        }
    }
}

impl Visit for Declared<'_> {
    fn visit_var_declarator(&mut self, n: &VarDeclarator) {
        self.pat(&n.name);
        n.visit_children_with(self);
    }
    fn visit_param(&mut self, n: &Param) {
        self.pat(&n.pat);
        n.visit_children_with(self);
    }
    fn visit_arrow_expr(&mut self, n: &ArrowExpr) {
        for p in &n.params {
            self.pat(p);
        }
        n.visit_children_with(self);
    }
    fn visit_catch_clause(&mut self, n: &CatchClause) {
        if let Some(p) = &n.param {
            self.pat(p);
        }
        n.visit_children_with(self);
    }
    fn visit_fn_decl(&mut self, n: &FnDecl) {
        self.add(&n.ident);
        n.visit_children_with(self);
    }
    fn visit_fn_expr(&mut self, n: &FnExpr) {
        if let Some(i) = &n.ident {
            self.add(i);
        }
        n.visit_children_with(self);
    }
    fn visit_class_decl(&mut self, n: &ClassDecl) {
        self.add(&n.ident);
        n.visit_children_with(self);
    }
    fn visit_class_expr(&mut self, n: &ClassExpr) {
        if let Some(i) = &n.ident {
            self.add(i);
        }
        n.visit_children_with(self);
    }
}

/// taintflow-rs patch: the names a `let`/`const` loop head declares.
fn head_names(h: &ForHead) -> Vec<Atom> {
    match h {
        ForHead::VarDecl(v) if v.kind != VarDeclKind::Var => {
            find_pat_ids::<_, Id>(&v.decls).into_iter().map(|i| i.0).collect()
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use swc_ecma_transforms_testing::{test, test_inline};

    use super::*;

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        hoisting,
        r#"
{
    function fn1() { fn2(); }

    fn1();

    function fn2() { }
}
"#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        basic,
        r#"{
  function name (n) {
    return n;
  }
}

name("Steve");"#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        basic_2,
        r#"
        {
            function foo() {
                return function bar() {
                    {
                        function baz() {}
                    }
                };
                function baz() {}
                {
                    function bar() {}
                    {
                        function bar() {}
                    }
                }
            }
        }
        "#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_271,
        "
function foo(scope) {
    scope.startOperation = startOperation;

    function startOperation(operation) {
        scope.agentOperation = operation;
    }
}
"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_288_1,
        "function components_Link_extends() { components_Link_extends = Object.assign || function \
         (target) { for (var i = 1; i < arguments.length; i++) { var source = arguments[i]; for \
         (var key in source) { if (Object.prototype.hasOwnProperty.call(source, key)) { \
         target[key] = source[key]; } } } return target; }; return \
         components_Link_extends.apply(this, arguments); }

"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_288_2,
        "function _extends() {
  module.exports = _extends = Object.assign || function (target) {
    for (var i = 1; i < arguments.length; i++) {
      var source = arguments[i];

      for (var key in source) {
        if (Object.prototype.hasOwnProperty.call(source, key)) {
          target[key] = source[key];
        }
      }
    }

    return target;
  };

  return _extends.apply(this, arguments);
}
"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        hoisting_directives,
        "function foo() {
            'use strict';
            function _interop_require_default(obj) {
              return obj && obj.__esModule ? obj : {
                default: obj
              };
            }
        }"
    );

    test_inline!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        function_bodies_are_not_blocks,
        "const arrow = () => {
            function inArrow() {}
        };
        class Foo {
            constructor() {
                function inConstructor() {}
            }
        }",
        "const arrow = () => {
            function inArrow() {}
        };
        class Foo {
            constructor() {
                function inConstructor() {}
            }
        }"
    );
}
