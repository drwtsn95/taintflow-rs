#![allow(clippy::too_many_arguments)]

use std::{collections::BTreeMap, hash::BuildHasherDefault, mem::take};

use indexmap::IndexSet;
#[cfg(feature = "concurrent-renamer")]
use par_iter::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use swc_atoms::Atom;
use swc_common::Mark;
use swc_ecma_ast::*;
use tracing::debug;

use super::reverse_map::ReverseMap;
use crate::rename::{RenamedVariable, Renamer};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ScopeKind {
    #[default]
    Fn,
    Block,
}

#[derive(Debug, Default)]
pub(crate) struct Scope {
    pub(super) kind: ScopeKind,
    pub(super) data: ScopeData,

    /// `true` if this scope holds only the own name of a named function or
    /// class expression, e.g. `Map` in `var a = function Map() {}`.
    ///
    /// That name is visible only inside the expression, so an unresolved
    /// identifier with the same name can conflict with it only if this scope
    /// uses it. See [`Scope::captures_kept_name`].
    pub(super) is_expr_name: bool,

    pub(super) children: Vec<Scope>,

    /// taintflow-rs patch: this scope's position in a pre-order walk of the
    /// scope tree and the end (exclusive) of its subtree's positions, set by
    /// [`Scope::prepare_renaming`]. See [`Uses`].
    pub(super) pre: u32,
    pub(super) end: u32,
}

/// taintflow-rs patch: which subtrees use an id, without a set per scope.
///
/// Upstream's `prepare_renaming` copied the ids of every child into its
/// parent, so each scope held the ids of its whole subtree: quadratic in the
/// nesting depth (nested statements with their own bindings, 2 400 levels:
/// several seconds). Here `data.all` keeps only the ids that the scope
/// itself adds, and "the subtree of `s` uses `x`" is "a position of `x` is
/// in `s.pre..s.end`" (a subtree's positions are contiguous in pre-order).
#[derive(Debug, Default)]
pub(crate) struct Uses {
    /// For every id, the positions of the scopes whose own `data.all` has
    /// it, ascending.
    at: FxHashMap<Id, Vec<u32>>,
    /// Normal mode: for every name assigned so far, the positions of the ids
    /// it was assigned to, keyed by (position, sequence number).
    assigned: FxHashMap<Atom, BTreeMap<(u32, u32), Id>>,
    seq: u32,
}

impl Uses {
    /// The subtree at `pre..end` uses `id`.
    fn used_in(&self, id: &Id, pre: u32, end: u32) -> bool {
        self.at.get(id).is_some_and(|ps| {
            let i = ps.partition_point(|&p| p < pre);
            i < ps.len() && ps[i] < end
        })
    }

    /// Normal mode: `id` was assigned `symbol`.
    fn assign(&mut self, symbol: &Atom, id: &Id) {
        if let Some(ps) = self.at.get(id) {
            let m = self.assigned.entry(symbol.clone()).or_default();
            for &p in ps {
                m.insert((p, self.seq), id.clone());
                self.seq += 1;
            }
        }
    }

    /// Normal mode: the subtree at `pre..end` uses an id other than `id`
    /// that was assigned `symbol`.
    fn assigned_in(&self, symbol: &Atom, id: &Id, pre: u32, end: u32) -> bool {
        self.assigned
            .get(symbol)
            .is_some_and(|m| m.range((pre, 0)..(end, 0)).any(|(_, x)| x != id))
    }
}

pub(super) type FxIndexSet<T> = IndexSet<T, BuildHasherDefault<FxHasher>>;

#[derive(Debug, Default)]
pub(super) struct ScopeData {
    /// All identifiers used by this scope.
    ///
    /// taintflow-rs patch: upstream merged the children's into it ("used by
    /// this scope or children"); see [`Uses`] and [`Scope::used`].
    ///
    /// This is add-only.
    all: FxHashSet<Id>,

    queue: FxIndexSet<Id>,

    /// Names emitted by non-identifier expressions in this scope or its
    /// descendants. Renamed bindings must not capture these names.
    reserved_output_symbols: FxHashSet<Atom>,
}

impl Scope {
    pub(super) fn add_decl(&mut self, id: &Id, has_eval: bool, top_level_mark: Mark) {
        if &*id.0 == "arguments" {
            return;
        }

        self.data.all.insert(id.clone());

        if !self.data.queue.contains(id) {
            if has_eval && id.1.outer().is_descendant_of(top_level_mark) {
                return;
            }

            self.data.queue.insert(id.clone());
        }
    }

    pub(crate) fn reserve_decl(&mut self, len: usize) {
        self.data.all.reserve(len);

        self.data.queue.reserve(len);
    }

    pub(super) fn add_usage(&mut self, id: Id) {
        if &*id.0 == "arguments" {
            return;
        }

        self.data.all.insert(id);
    }

    pub(super) fn reserve_output_symbol(&mut self, symbol: Atom) {
        self.data.reserved_output_symbols.insert(symbol);
    }

    pub(crate) fn reserve_usage(&mut self, len: usize) {
        self.data.all.reserve(len);
    }

    /// taintflow-rs patch: was "Copy `children.data.all` to
    /// `self.data.all`"; numbers the scopes and indexes their ids instead,
    /// see [`Uses`]. `reserved_output_symbols` are still copied.
    pub(crate) fn prepare_renaming(&mut self) -> Uses {
        let mut uses = Uses::default();
        self.number(&mut 0, &mut uses);
        uses
    }

    fn number(&mut self, next: &mut u32, uses: &mut Uses) {
        self.pre = *next;
        *next += 1;
        for id in &self.data.all {
            uses.at.entry(id.clone()).or_default().push(self.pre);
        }
        self.children.iter_mut().for_each(|child| {
            child.number(next, uses);
        });
        self.end = *next;

        self.children.iter().for_each(|child| {
            self.data
                .reserved_output_symbols
                .extend(child.data.reserved_output_symbols.iter().cloned());
        });
    }

    /// taintflow-rs patch: this scope or a child uses `id` (upstream:
    /// `self.data.all.contains(id)`).
    fn used(&self, id: &Id, uses: &Uses) -> bool {
        let r = uses.used_in(id, self.pre, self.end);
        #[cfg(debug_assertions)]
        if self.end - self.pre <= 64 {
            debug_assert_eq!(r, self.used_slow(id));
        }
        r
    }

    #[cfg(debug_assertions)]
    fn used_slow(&self, id: &Id) -> bool {
        self.data.all.contains(id) || self.children.iter().any(|c| c.used_slow(id))
    }

    /// taintflow-rs patch: `f` holds for an id that this scope or a child
    /// uses (upstream: `self.data.all.iter().any(f)`).
    fn any_used(&self, f: &mut impl FnMut(&Id) -> bool) -> bool {
        self.data.all.iter().any(&mut *f) || self.children.iter().any(|c| c.any_used(f))
    }

    /// `reserved_symbols` are names that must never be assigned, even to the
    /// own name of a function or class expression. They are the names from
    /// [`Renamer::unresolved_symbols`].
    pub(crate) fn rename_in_normal_mode<R, V>(
        &mut self,
        renamer: &R,
        to: &mut FxHashMap<Id, V>,
        previous: &FxHashMap<Id, V>,
        reverse: &mut ReverseMap,
        preserved: &FxHashSet<Id>,
        preserved_symbols: &FxHashSet<Atom>,
        reserved_symbols: &FxHashSet<Atom>,
        uses: &mut Uses,
    ) where
        R: Renamer,
        V: RenamedVariable,
    {
        let queue = take(&mut self.data.queue);

        // let mut cloned_reverse = reverse.clone();

        self.rename_one_scope_in_normal_mode(
            renamer,
            to,
            previous,
            reverse,
            queue,
            preserved,
            preserved_symbols,
            reserved_symbols,
            uses,
        );

        for child in &mut self.children {
            child.rename_in_normal_mode(
                renamer,
                to,
                &Default::default(),
                reverse,
                preserved,
                preserved_symbols,
                reserved_symbols,
                uses,
            );
        }
    }

    fn rename_one_scope_in_normal_mode<R, V>(
        &self,
        renamer: &R,
        to: &mut FxHashMap<Id, V>,
        previous: &FxHashMap<Id, V>,
        reverse: &mut ReverseMap,
        queue: FxIndexSet<Id>,
        preserved: &FxHashSet<Id>,
        preserved_symbols: &FxHashSet<Atom>,
        reserved_symbols: &FxHashSet<Atom>,
        uses: &mut Uses,
    ) where
        R: Renamer,
        V: RenamedVariable,
    {
        let mut latest_n = FxHashMap::default();
        let mut n = 0;

        for id in queue {
            if renamer.preserve_name(&id)
                || preserved.contains(&id)
                || to.get(&id).is_some()
                || previous.get(&id).is_some()
                || id.0 == "eval"
            {
                continue;
            }

            if R::RESET_N {
                n = latest_n.get(&id.0).copied().unwrap_or(0);
            }

            loop {
                let sym = renamer.new_name_for(&id, &mut n);

                // https://github.com/swc-project/swc/issues/12528
                //
                // The own name of a function or class expression cannot capture
                // a reference outside of the expression, so a preserved symbol
                // conflicts with it only if the expression uses an identifier
                // with that symbol that keeps its name.
                //
                // This is safe only in normal mode. In mangle mode,
                // `preserved_symbols` also contains names assigned to other
                // bindings, and those bindings are stored in `data.all` with
                // their original symbols.
                if (preserved_symbols.contains(&sym)
                    && (!self.is_expr_name
                        || reserved_symbols.contains(&sym)
                        || self.captures_kept_name(renamer, &sym, &id, preserved)))
                    || self.data.reserved_output_symbols.contains(&sym)
                {
                    continue;
                }

                if self.can_rename_normal(&id, &sym, reverse, uses) {
                    let renamed = V::new_private(sym.clone());
                    if cfg!(debug_assertions) {
                        let renamed = renamed.to_id();
                        #[cfg(debug_assertions)]
                        debug!(
                            "Renaming `{}{:?}` to `{}{:?}`",
                            id.0, id.1, renamed.0, renamed.1
                        );
                    }
                    latest_n.insert(id.0.clone(), n);

                    uses.assign(&sym, &id);
                    reverse.push_entry(sym, id.clone());
                    to.insert(id.clone(), renamed);
                    break;
                }
            }
        }
    }

    /// Returns `true` if a binding of this scope named `symbol` would capture
    /// an identifier that keeps its name.
    ///
    /// Such an identifier is an identifier named `symbol`, other than
    /// `except`, that this scope or a child scope uses, and that is not a
    /// binding declared in a child scope. A binding declared in a child
    /// scope gets its name later, and [`Scope::can_rename`] prevents it from
    /// capturing the binding of this scope. A preserved binding keeps its
    /// name, so it is always treated as a conflict.
    ///
    /// If this scope or a child scope uses `eval`, this always returns `true`.
    /// A direct `eval` can refer to any name through a string, which
    /// `data.all` cannot record. For example, `function_name` gives
    /// `{ Map: function () { return eval("Map"); } }` the name `Map`, which
    /// must not capture a global `Map`.
    ///
    /// This check is sound only if `data.all` contains every identifier
    /// reference in the subtree. If a new kind of reference is added to the
    /// AST, `AnalyzerAndCollector` must record it with `add_usage`, as it does
    /// for JSX element names. Otherwise an expression name can silently
    /// capture it.
    ///
    /// This is a linear scan, so call it only after a cheaper check has
    /// found a possible conflict. It must be called before the child scopes
    /// are renamed, because it reads their queues.
    fn captures_kept_name<R>(
        &self,
        renamer: &R,
        symbol: &Atom,
        except: &Id,
        preserved: &FxHashSet<Id>,
    ) -> bool
    where
        R: Renamer,
    {
        self.any_used(&mut |used| {
            used.0 == "eval"
                || (used.0 == *symbol
                    && used != except
                    && (preserved.contains(used)
                        || renamer.preserve_name(used)
                        || !self.children.iter().any(|child| child.declares(used))))
        })
    }

    /// Returns `true` if this scope or a child scope will rename `id`.
    fn declares(&self, id: &Id) -> bool {
        self.data.queue.contains(id) || self.children.iter().any(|child| child.declares(id))
    }

    /// taintflow-rs patch: [`Scope::can_rename`] for normal mode, same
    /// result without scanning every id ever named `symbol`.
    ///
    /// In normal mode one flat `ReverseMap` collects every assignment of the
    /// program, so for a common name (`e`, `t` in minified code) the plain
    /// scan visits every binding of that name in the file for each new one:
    /// quadratic. `reverse[symbol]` holds exactly the ids `x` with
    /// `to[x] == symbol` (both are filled together, and `uses.assigned` with
    /// them), so the conflict test "some other `x` in `reverse[symbol]` is
    /// used by this scope or a child" is a range query on the positions
    /// where such ids are used.
    fn can_rename_normal(&self, id: &Id, symbol: &Atom, reverse: &ReverseMap, uses: &Uses) -> bool {
        let ok = !uses.assigned_in(symbol, id, self.pre, self.end);
        debug_assert_eq!(ok, self.can_rename(id, symbol, reverse, uses));
        ok
    }

    fn can_rename(&self, id: &Id, symbol: &Atom, reverse: &ReverseMap, uses: &Uses) -> bool {
        // We can optimize this
        // We only need to check the current scope and parents (ignoring `a`
        // generated for unrelated scopes)
        for left in reverse.get(symbol) {
            if left.1 == id.1 && *left.0 == id.0 {
                continue;
            }

            if self.used(left, uses) {
                return false;
            }
        }

        true
    }

    #[cfg_attr(
        not(feature = "concurrent-renamer"),
        allow(unused, clippy::only_used_in_recursion)
    )]
    pub(crate) fn rename_in_mangle_mode<R, V>(
        &mut self,
        renamer: &R,
        to: &mut FxHashMap<Id, V>,
        previous: &FxHashMap<Id, V>,
        reverse: &ReverseMap,
        preserved: &FxHashSet<Id>,
        preserved_symbols: &FxHashSet<Atom>,
        parallel: bool,
        uses: &Uses,
    ) where
        R: Renamer,
        V: RenamedVariable,
    {
        let queue = take(&mut self.data.queue);

        let mut cloned_reverse = reverse.next();

        self.rename_one_scope_in_mangle_mode(
            renamer,
            to,
            previous,
            &mut cloned_reverse,
            queue,
            preserved,
            preserved_symbols,
            uses,
        );

        #[cfg(feature = "concurrent-renamer")]
        if parallel {
            #[cfg(not(all(target_arch = "wasm32", not(target_os = "wasi"))))]
            let iter = self.children.par_iter_mut();
            #[cfg(target_arch = "wasm32")]
            let iter = self.children.iter_mut();

            let iter = iter
                .map(|child| {
                    let mut new_map = FxHashMap::with_capacity_and_hasher(
                        child.rename_cost(),
                        Default::default(),
                    );
                    child.rename_in_mangle_mode(
                        renamer,
                        &mut new_map,
                        to,
                        &cloned_reverse,
                        preserved,
                        preserved_symbols,
                        parallel,
                        uses,
                    );
                    new_map
                })
                .collect::<Vec<_>>();

            for (k, v) in iter.into_iter().flatten() {
                to.entry(k).or_insert(v);
            }
            return;
        }

        for child in &mut self.children {
            child.rename_in_mangle_mode(
                renamer,
                to,
                &Default::default(),
                &cloned_reverse,
                preserved,
                preserved_symbols,
                parallel,
                uses,
            );
        }
    }

    fn rename_one_scope_in_mangle_mode<R, V>(
        &self,
        renamer: &R,
        to: &mut FxHashMap<Id, V>,
        previous: &FxHashMap<Id, V>,
        reverse: &mut ReverseMap,
        queue: FxIndexSet<Id>,
        preserved: &FxHashSet<Id>,
        preserved_symbols: &FxHashSet<Atom>,
        uses: &Uses,
    ) where
        R: Renamer,
        V: RenamedVariable,
    {
        let mut n = 0;

        for id in queue {
            if renamer.preserve_name(&id)
                || preserved.contains(&id)
                || to.get(&id).is_some()
                || previous.get(&id).is_some()
                || id.0 == "eval"
            {
                continue;
            }

            loop {
                let sym = renamer.new_name_for(&id, &mut n);

                // TODO: Use base54::decode
                if preserved_symbols.contains(&sym)
                    || self.data.reserved_output_symbols.contains(&sym)
                {
                    continue;
                }

                if self.can_rename(&id, &sym, reverse, uses) {
                    #[cfg(debug_assertions)]
                    {
                        #[cfg(debug_assertions)]
                        debug!("mangle: `{}{:?}` -> {}", id.0, id.1, sym);
                    }

                    reverse.push_entry(sym.clone(), id.clone());
                    to.insert(id.clone(), V::new_private(sym));
                    // self.data.decls.remove(&id);
                    // self.data.usages.remove(&id);

                    break;
                }
            }
        }
    }

    pub fn rename_cost(&self) -> usize {
        let children = &self.children;
        self.data.queue.len() + children.iter().map(|v| v.rename_cost()).sum::<usize>()
    }
}
