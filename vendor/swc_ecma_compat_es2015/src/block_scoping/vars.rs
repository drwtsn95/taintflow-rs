use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use swc_atoms::Atom;
use swc_common::{Mark, SyntaxContext};
use swc_ecma_ast::*;
use swc_ecma_transforms_base::{rename::rename_with_config, scope::ScopeKind};
use swc_ecma_visit::{noop_visit_mut_type, VisitMut, VisitMutWith};

pub(super) fn block_scoped_vars() -> impl VisitMut {
    BlockScopedVars::default()
}

/// taintflow-rs patch: [block_scoped_vars] that renames only declarations of
/// generator function bodies (see `generator_block_scoping`); usages are
/// still collected everywhere.
pub(super) fn generator_block_scoped_vars() -> impl VisitMut {
    BlockScopedVars {
        scope: Scope {
            frozen: true,
            ..Default::default()
        },
        only_generators: true,
        ..Default::default()
    }
}

#[derive(Default)]
struct BlockScopedVars {
    scope: Scope,

    var_decl_kind: Option<VarDeclKind>,
    is_param: bool,

    /// taintflow-rs patch: see [generator_block_scoped_vars].
    only_generators: bool,
}

#[derive(Debug, Default)]
struct Scope {
    kind: ScopeKind,

    vars: IndexMap<Id, VarDeclKind, FxBuildHasher>,
    usages: Vec<Id>,

    children: Vec<Scope>,

    /// taintflow-rs patch: `collect_candidates` has run on this scope, so
    /// no scope in its subtree has usages left and running it again finds
    /// nothing. `rename` ran it once per enclosing scope: quadratic in the
    /// nesting depth.
    collected: bool,

    /// taintflow-rs patch: for each of `usages`, whether an enclosing scope
    /// has it in its `vars` (`ParentScope::get_var`), see
    /// [Scope::mark_in_parents].
    usages_in_parents: Vec<bool>,

    /// taintflow-rs patch: this scope's position in a pre-order walk of the
    /// scope tree, and the end (exclusive) of its subtree's positions, see
    /// [DeclIndex].
    pre: u32,
    end: u32,

    /// taintflow-rs patch: the declarations of this scope are kept as they
    /// are (outside generator function bodies, with
    /// [generator_block_scoped_vars]): never renamed.
    frozen: bool,
}

/// taintflow-rs patch: the `vars` of every scope, by symbol, in the order
/// in which upstream's `rename_decls` visits them: by (pre-order position of
/// the scope, position in its `vars`). `rename_decls` walked the whole
/// subtree of every scope that found a candidate: quadratic in the nesting
/// depth. Here it looks up the range of the subtree's positions under each
/// candidate. Once found, an entry is renamed or already was (`rename_map`
/// has it; every later walk skipped it), so it is taken out: each one is
/// found at most once.
#[derive(Default)]
struct DeclIndex {
    by_sym: FxHashMap<Atom, SymDecls>,
}

/// taintflow-rs patch: see [DeclIndex].
#[derive(Default)]
struct SymDecls {
    /// Sorted (they are pushed in pre-order).
    keys: Vec<(u32, u32)>,
    ids: Vec<Id>,
    /// Union-find over `0..=keys.len()`: `next[i] == i` if entry `i` has not
    /// been taken out, else a later entry to look at next.
    next: Vec<u32>,
}

impl SymDecls {
    fn push(&mut self, key: (u32, u32), id: Id) {
        self.next.push(self.keys.len() as u32);
        self.keys.push(key);
        self.ids.push(id);
    }

    /// The first entry at or after `i` not taken out (`keys.len()` if none).
    fn live(&mut self, i: u32) -> u32 {
        let mut r = i;
        while (r as usize) < self.keys.len() && self.next[r as usize] != r {
            r = self.next[r as usize];
        }
        let mut j = i;
        while j != r {
            let n = self.next[j as usize];
            self.next[j as usize] = r;
            j = n;
        }
        r
    }

    /// Takes out the entries in `lo..hi` (pre-order positions) and appends
    /// them to `out`.
    fn take_range(&mut self, lo: u32, hi: u32, out: &mut Vec<((u32, u32), Id)>) {
        let start = self.keys.partition_point(|k| k.0 < lo) as u32;
        let mut i = self.live(start);
        while (i as usize) < self.keys.len() && self.keys[i as usize].0 < hi {
            out.push((self.keys[i as usize], self.ids[i as usize].clone()));
            self.next[i as usize] = i + 1;
            i = self.live(i + 1);
        }
    }
}

#[derive(Clone, Copy)]
struct ParentScope<'a> {
    parent: Option<&'a ParentScope<'a>>,

    vars: &'a IndexMap<Id, VarDeclKind, FxBuildHasher>,
}

impl BlockScopedVars {
    fn add_usage(&mut self, ident: &Ident) {
        if !self
            .scope
            .usages
            .iter()
            .any(|(sym, ctxt)| sym == &ident.sym && *ctxt == ident.ctxt)
        {
            self.scope.usages.push(ident.to_id());
        }
    }

    /// We rename declarations, not usages.
    /// This is because we want to preserve access to global items.
    ///
    /// But we use usages to potential conflicts, so we do it renaming in
    /// multiple steps.
    ///
    ///  - For first, we collect all variables and usages.
    ///
    ///  - For second, we expand all usages to get list of symbols which may
    ///    conflict.
    ///
    ///  - For third, we rename all declarations which may conflict.
    fn handle_program<N>(&mut self, n: &mut N)
    where
        N: VisitMutWith<Self> + for<'aa> VisitMutWith<dyn 'aa + VisitMut>,
    {
        n.visit_mut_children_with(self);

        let empty_vars = Default::default();
        let parent = ParentScope {
            parent: None,
            vars: &empty_vars,
        };

        let mut rename_map = FxHashMap::default();

        self.scope.mark_in_parents(&mut FxHashMap::default(), true);

        let mut index = DeclIndex::default();
        let mut candidates = FxHashSet::default();
        self.scope.possible_candidates(&mut candidates);
        self.scope.number(&mut 0, &mut index, &candidates);

        // dbg!(&self.scope);

        self.scope.rename(parent, &mut rename_map, true, &mut index);
        self.scope.rename(parent, &mut rename_map, false, &mut index);

        // No identifiers change when conflict analysis produces no
        // replacements.
        if rename_map.is_empty() {
            return;
        }
        // dbg!(&rename_map);

        n.visit_mut_with(
            &mut rename_with_config(&rename_map, Default::default()) as &mut dyn VisitMut
        );
    }

    fn with_scope(&mut self, kind: ScopeKind, op: impl FnOnce(&mut Self)) {
        let frozen = self.scope.frozen;
        self.with_scope_frozen(kind, frozen, op)
    }

    /// taintflow-rs patch: the scope of a function: frozen unless it is a
    /// generator, with [generator_block_scoped_vars].
    fn with_fn_scope(&mut self, is_generator: bool, op: impl FnOnce(&mut Self)) {
        let frozen = if self.only_generators {
            !is_generator
        } else {
            self.scope.frozen
        };
        self.with_scope_frozen(ScopeKind::Fn, frozen, op)
    }

    fn with_scope_frozen(&mut self, kind: ScopeKind, frozen: bool, op: impl FnOnce(&mut Self)) {
        let scope = Scope {
            kind,
            frozen,
            ..Default::default()
        };

        let mut v = BlockScopedVars { scope, ..*self };
        op(&mut v);

        // taintflow-rs patch: this copy is quadratic in the nesting depth;
        // it spends from `work_budget` (see there).
        if kind == ScopeKind::Block {
            crate::work_budget::spend(crate::work_budget::VAR_COPY * v.scope.vars.len() as u64);
            for (k, v) in &v.scope.vars {
                if *v == VarDeclKind::Var {
                    self.scope.vars.insert(k.clone(), VarDeclKind::Var);
                }
            }
        }

        self.scope.children.push(v.scope);
    }
}

impl Scope {
    fn rename(
        &mut self,
        parent: ParentScope,
        rename_map: &mut FxHashMap<Id, Id>,
        fn_only: bool,
        index: &mut DeclIndex,
    ) {
        for s in self.children.iter_mut() {
            let parent = ParentScope {
                parent: Some(&parent),
                vars: &self.vars,
            };

            s.rename(parent, rename_map, fn_only, index);
        }

        if fn_only && self.kind != ScopeKind::Fn {
            return;
        }

        let mut symbols = Default::default();

        self.collect_candidates(parent, &mut symbols, &mut FxHashSet::default());

        // Candidate collection consumes usages even when it finds no conflicts.
        // An empty candidate set cannot rename any declaration in this subtree.
        if symbols.is_empty() {
            return;
        }
        // dbg!(&symbols);

        self.rename_decls(&symbols, rename_map, index);
    }

    /// taintflow-rs patch: the symbols `collect_candidates` can return: those
    /// of the usages that no enclosing scope declares (it only takes usages
    /// out, and `usages_in_parents` does not change).
    fn possible_candidates(&self, out: &mut FxHashSet<Atom>) {
        for (id, in_parents) in self.usages.iter().zip(&self.usages_in_parents) {
            if !*in_parents {
                out.insert(id.0.clone());
            }
        }
        for s in &self.children {
            s.possible_candidates(out);
        }
    }

    /// taintflow-rs patch: fills `pre`/`end` and `index` (with the vars that
    /// `rename_decls` can look up: those named like a possible candidate).
    fn number(&mut self, next: &mut u32, index: &mut DeclIndex, candidates: &FxHashSet<Atom>) {
        self.pre = *next;
        *next += 1;
        for (i, id) in self.vars.keys().enumerate() {
            if !self.frozen && candidates.contains(&id.0) {
                index
                    .by_sym
                    .entry(id.0.clone())
                    .or_default()
                    .push((self.pre, i as u32), id.clone());
            }
        }
        for s in &mut self.children {
            s.number(next, index, candidates);
        }
        self.end = *next;
    }

    ///
    /// ## Falsy case
    ///
    /// This returns false for the code below, because the variable `a` is
    /// block-scoped.
    ///
    /// ```js
    /// {
    ///     let a = 1;
    /// }
    /// console.log(a)
    /// ```
    fn can_access_here(&self, id: &Id) -> bool {
        // taintflow-rs patch: [Scope::can_access] without the lookup in the
        // enclosing scopes (`usages_in_parents`). Upstream went on to search
        // the whole subtree (with that lookup at every scope of it), which
        // was cubic in the nesting depth. The search below `self` cannot
        // succeed when `self.vars` does not have `id`: it looks for a `var`
        // in a chain of block scopes, and `with_scope` copies the `var`s of
        // a block scope into its parent, so such a `var` is in `self.vars`.
        let r = self.vars.contains_key(id);
        debug_assert_eq!(r, self.can_access_upstream(id, false));
        r
    }

    /// taintflow-rs patch: upstream's search, without the `parent` lookup.
    fn can_access_upstream(&self, id: &Id, deny_let_const: bool) -> bool {
        if let Some(kind) = self.vars.get(id).copied() {
            if deny_let_const && matches!(kind, VarDeclKind::Let | VarDeclKind::Const) {
                return false;
            }

            return true;
        }

        self.children.iter().any(|s| match s.kind {
            ScopeKind::Block => s.can_access_upstream(id, true),
            ScopeKind::Fn => false,
        })
    }

    fn remove_usage(&mut self, id: &Id) {
        if let Some(pos) = self.usages.iter().position(|i| *i == *id) {
            self.usages.remove(pos);
            self.usages_in_parents.remove(pos);
        }
    }

    /// taintflow-rs patch: fills `usages_in_parents` in one walk from the
    /// root. Looking each usage up in every enclosing scope
    /// (`ParentScope::get_var`) was quadratic in the nesting depth.
    /// `in_parents` counts, per id, the enclosing scopes whose `vars` have
    /// it. A `var` of a block scope is also in its parent's `vars`
    /// (`with_scope`), which is already counted, so a block scope adds only
    /// the rest of its `vars`; the root and function scopes add all.
    fn mark_in_parents(&mut self, in_parents: &mut FxHashMap<Id, u32>, root: bool) {
        self.usages_in_parents = self.usages.iter().map(|id| in_parents.contains_key(id)).collect();
        let all = root || self.kind == ScopeKind::Fn;
        let counted = |kind: &VarDeclKind| all || *kind != VarDeclKind::Var;
        for (id, kind) in &self.vars {
            if counted(kind) {
                *in_parents.entry(id.clone()).or_insert(0) += 1;
            }
        }
        for s in &mut self.children {
            s.mark_in_parents(in_parents, false);
        }
        for (id, kind) in &self.vars {
            if counted(kind) {
                if let Some(n) = in_parents.get_mut(id) {
                    *n -= 1;
                    if *n == 0 {
                        in_parents.remove(id);
                    }
                }
            }
        }
    }

    /// If a used identifier is declared in a child scope using `let` or
    /// `const`, add it to `rename_map`.
    fn collect_candidates(
        &mut self,
        parent: ParentScope,
        symbols: &mut Vec<Atom>,
        seen: &mut FxHashSet<Atom>,
    ) {
        if self.collected {
            return;
        }
        self.collected = true;

        for (id, in_parents) in self.usages.iter().zip(&self.usages_in_parents) {
            // taintflow-rs patch: was `self.can_access(id, parent, false)`.
            debug_assert_eq!(*in_parents, parent.get_var(id).is_some());
            if *in_parents || self.can_access_here(id) {
                self.children.iter_mut().for_each(|s| {
                    s.remove_usage(id);
                });
            } else if seen.insert(id.0.clone()) {
                // taintflow-rs patch: was `!symbols.contains(&id.0)`.
                symbols.push(id.0.clone());
            }
        }
        self.usages.clear();
        self.usages_in_parents.clear();

        let parent = ParentScope {
            parent: Some(&parent),
            vars: &self.vars,
        };

        self.children
            .iter_mut()
            .for_each(|s| s.collect_candidates(parent, symbols, seen));
    }

    /// taintflow-rs patch: upstream walked the subtree, see [DeclIndex]. The
    /// vars to rename, in upstream's order, are those of the subtree's range
    /// of positions under each symbol, sorted by position.
    fn rename_decls(
        &self,
        symbols: &[Atom],
        rename_map: &mut FxHashMap<Id, Id>,
        index: &mut DeclIndex,
    ) {
        let mut found: Vec<((u32, u32), Id)> = Vec::new();
        for sym in symbols {
            if let Some(m) = index.by_sym.get_mut(sym) {
                m.take_range(self.pre, self.end, &mut found);
            }
        }
        found.sort_unstable_by_key(|(k, _)| *k);
        let mut ids: Vec<Id> = Vec::with_capacity(found.len());
        let mut seen = FxHashSet::default();
        for (_, id) in found {
            if rename_map.contains_key(&id) || !seen.insert(id.clone()) {
                continue;
            }
            ids.push(id);
        }
        #[cfg(debug_assertions)]
        {
            let mut upstream = Vec::new();
            self.rename_decls_upstream(symbols, rename_map, &mut upstream);
            debug_assert_eq!(ids, upstream);
        }

        for id in ids {
            // We use _$ as prefix because other passes use `_` as prefix.
            // (To avoid lots of renaming)
            let sym = format!("_${}", id.0);

            // We create a new syntax context instead of using original.
            //
            // This is required because
            //
            // {
            //      let a = 1;
            //      var _a = 2;
            // }
            //
            // We can avoid this by detecting variable names, but using
            // different syntax context is much easier.
            let ctxt = SyntaxContext::empty().apply_mark(Mark::fresh(Mark::root()));

            rename_map.insert(id.clone(), (sym.into(), ctxt));
        }
    }

    /// taintflow-rs patch: the ids upstream's `rename_decls` renames, in its
    /// order, without renaming them (debug check of [Scope::rename_decls]).
    #[cfg(debug_assertions)]
    fn rename_decls_upstream(
        &self,
        symbols: &[Atom],
        rename_map: &FxHashMap<Id, Id>,
        out: &mut Vec<Id>,
    ) {
        for (id, _) in &self.vars {
            if self.frozen || !symbols.contains(&id.0) {
                continue;
            }
            if rename_map.contains_key(id) || out.contains(id) {
                continue;
            }
            out.push(id.clone());
        }

        self.children
            .iter()
            .for_each(|s| s.rename_decls_upstream(symbols, rename_map, out));
    }
}

impl ParentScope<'_> {
    fn get_var(&self, id: &Id) -> Option<VarDeclKind> {
        if let Some(kind) = self.vars.get(id).copied() {
            return Some(kind);
        }

        self.parent?.get_var(id)
    }
}

impl VisitMut for BlockScopedVars {
    noop_visit_mut_type!(fail);

    fn visit_mut_arrow_expr(&mut self, n: &mut ArrowExpr) {
        self.with_fn_scope(false, |v| {
            let old = v.is_param;
            v.is_param = true;
            n.params.visit_mut_with(v);
            v.is_param = old;

            n.body.visit_mut_with(v);
        });
    }

    fn visit_mut_assign_pat_prop(&mut self, n: &mut AssignPatProp) {
        n.visit_mut_children_with(self);

        if let Some(kind) = self.var_decl_kind {
            self.scope.vars.insert(n.key.to_id(), kind);
        } else if !self.is_param {
            self.add_usage(&n.key.id)
        }
    }

    fn visit_mut_binding_ident(&mut self, i: &mut BindingIdent) {
        if let Some(kind) = self.var_decl_kind {
            self.scope.vars.insert(i.to_id(), kind);
        } else if !self.is_param {
            self.add_usage(&i.id)
        }
    }

    fn visit_mut_block_stmt(&mut self, n: &mut BlockStmt) {
        self.with_scope(ScopeKind::Block, |v| {
            n.visit_mut_children_with(v);
        });
    }

    fn visit_mut_catch_clause(&mut self, n: &mut CatchClause) {
        let old_is_param = self.is_param;
        self.is_param = true;

        let old_var_decl_kind = self.var_decl_kind;
        self.var_decl_kind = None;

        n.visit_mut_children_with(self);

        self.var_decl_kind = old_var_decl_kind;
        self.is_param = old_is_param;
    }

    fn visit_mut_constructor(&mut self, n: &mut Constructor) {
        self.with_fn_scope(false, |v| {
            n.params.visit_mut_with(v);
            n.body.visit_mut_with(v);
        });
    }

    fn visit_mut_expr(&mut self, n: &mut Expr) {
        let old_var_decl_kind = self.var_decl_kind;
        self.var_decl_kind = None;

        n.visit_mut_children_with(self);

        if let Expr::Ident(i) = n {
            self.add_usage(i);
        }

        self.var_decl_kind = old_var_decl_kind;
    }

    fn visit_mut_for_in_stmt(&mut self, n: &mut ForInStmt) {
        n.right.visit_mut_with(self);

        match &n.left {
            ForHead::VarDecl(v)
                if matches!(
                    &**v,
                    VarDecl {
                        kind: VarDeclKind::Let | VarDeclKind::Const,
                        ..
                    }
                ) =>
            {
                self.with_scope(ScopeKind::Block, |v| {
                    n.left.visit_mut_with(v);
                    n.body.visit_mut_with(v);
                });
            }
            _ => {
                n.left.visit_mut_with(self);
                n.body.visit_mut_with(self);
            }
        }
    }

    fn visit_mut_for_of_stmt(&mut self, n: &mut ForOfStmt) {
        n.right.visit_mut_with(self);

        match &n.left {
            ForHead::VarDecl(v)
                if matches!(
                    &**v,
                    VarDecl {
                        kind: VarDeclKind::Let | VarDeclKind::Const,
                        ..
                    }
                ) =>
            {
                self.with_scope(ScopeKind::Block, |v| {
                    n.left.visit_mut_with(v);
                    n.body.visit_mut_with(v);
                });
            }
            _ => {
                n.left.visit_mut_with(self);
                n.body.visit_mut_with(self);
            }
        }
    }

    fn visit_mut_for_stmt(&mut self, n: &mut ForStmt) {
        match &n.init {
            Some(VarDeclOrExpr::VarDecl(v))
                if matches!(
                    &**v,
                    VarDecl {
                        kind: VarDeclKind::Let | VarDeclKind::Const,
                        ..
                    }
                ) =>
            {
                self.with_scope(ScopeKind::Block, |v| {
                    n.init.visit_mut_with(v);
                    n.update.visit_mut_with(v);
                    n.test.visit_mut_with(v);

                    n.body.visit_mut_with(v);
                });
            }
            _ => {
                n.init.visit_mut_with(self);
                n.update.visit_mut_with(self);
                n.test.visit_mut_with(self);

                n.body.visit_mut_with(self);
            }
        }
    }

    fn visit_mut_function(&mut self, n: &mut Function) {
        n.decorators.visit_mut_with(self);

        self.with_fn_scope(n.is_generator, |v| {
            n.params.visit_mut_with(v);
            n.body.visit_mut_with(v);
        });
    }

    fn visit_mut_module(&mut self, n: &mut Module) {
        self.handle_program(n)
    }

    fn visit_mut_param(&mut self, n: &mut Param) {
        let old_is_param = self.is_param;
        self.is_param = true;

        let old_var_decl_kind = self.var_decl_kind;
        self.var_decl_kind = None;

        n.visit_mut_children_with(self);

        self.var_decl_kind = old_var_decl_kind;
        self.is_param = old_is_param;
    }

    fn visit_mut_prop(&mut self, n: &mut Prop) {
        n.visit_mut_children_with(self);

        if let Prop::Shorthand(i) = n {
            self.add_usage(i);
        }
    }

    fn visit_mut_script(&mut self, n: &mut Script) {
        self.handle_program(n)
    }

    fn visit_mut_var_decl(&mut self, n: &mut VarDecl) {
        let old_var_decl_kind = self.var_decl_kind;
        self.var_decl_kind = Some(n.kind);

        n.visit_mut_children_with(self);

        self.var_decl_kind = old_var_decl_kind;
    }
}
