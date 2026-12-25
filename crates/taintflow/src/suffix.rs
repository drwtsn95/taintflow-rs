//! Isolation of generated top-level bindings (`Options::helper_suffix`).
//!
//! The classic scripts of a page share one global scope. Lowering and the
//! `a op= b` lowering add top-level bindings to a script (inlined helpers such as
//! `_class_call_check`, lowering temporaries such as `_arr` or `_loop`, the
//! memo variables `_t<n>` of compound assignments, user block-scoped
//! bindings hoisted out of their block): two scripts that declare the same
//! one overwrite each other's, and with `let`/`const` kept the second
//! declaration is a SyntaxError.
//!
//! This pass runs on a classic script after lowering, before the `a op= b`
//! lowering, which gives its own top-level temporaries the suffix
//! (`_t<n><suffix>`). Every binding of the program's top-level scope that is
//! not a top-level binding of the source (its context is not the resolver's
//! top-level one) gets the suffix appended to its name, at its declarations
//! and all its references, in nested functions too. Exception: when the
//! source may contain a direct `eval` (its text contains `eval`), bindings of
//! the source that lowering hoisted out of a block keep their names, so that
//! code evaluated there still finds them ([`source_bindings`]). The new
//! name is one no identifier of the program has (else `<name><n><suffix>`
//! with `n` = 2, 3, …), so it can neither shadow nor be shadowed by another
//! binding, and is not a reserved word. A top-level `let`/`const` whose
//! declarators are all such renamed identifiers becomes a `var`, so that the
//! same script can run twice in one global scope. User bindings, top-level or
//! not, keep their names.
//!
//! Bindings are identified by resolver ids (`(name, context)`): the renamer
//! of the lowering keeps contexts. Identifiers with equal ids are renamed alike, which keeps the
//! scoping of the program unchanged even where an id also names a nested
//! binding, because the new name is fresh in the whole program.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use swc_core::atoms::Atom;
use swc_core::common::SyntaxContext;
use swc_core::ecma::ast::{
    ArrowExpr, BindingIdent, CatchClause, Class, ClassDecl, Constructor, Decl, FnDecl, Function, GetterProp, Id, Ident,
    IdentName, KeyValueProp, Pat, Program, Prop, PropName, Script, SetterProp, Stmt, VarDecl, VarDeclKind,
};
use swc_core::ecma::utils::find_pat_ids;
use swc_core::ecma::visit::{Visit, VisitMut, VisitMutWith, VisitWith};

/// Whether `suffix` can be appended to identifiers: a non-empty string of
/// identifier-part characters (letters, digits, `$`, `_`, …; no escapes).
pub(crate) fn check_suffix(suffix: &str) -> Result<(), String> {
    if suffix.is_empty() || !suffix.chars().all(Ident::is_valid_continue) {
        return Err(format!("invalid helper suffix {suffix:?}: not a string of identifier characters"));
    }
    Ok(())
}

/// The ids of every binding the (resolved, not yet lowered) source declares.
pub(crate) fn source_bindings(program: &Program) -> HashSet<Id> {
    let mut b = SourceBindings(HashSet::default());
    program.visit_with(&mut b);
    b.0
}

struct SourceBindings(HashSet<Id>);

impl Visit for SourceBindings {
    fn visit_binding_ident(&mut self, b: &BindingIdent) {
        self.0.insert(b.id.to_id());
    }
    fn visit_fn_decl(&mut self, f: &FnDecl) {
        self.0.insert(f.ident.to_id());
        f.visit_children_with(self);
    }
    fn visit_class_decl(&mut self, c: &ClassDecl) {
        self.0.insert(c.ident.to_id());
        c.visit_children_with(self);
    }
}

/// Appends `suffix` to the top-level bindings of `script` whose context is
/// not `user_ctxt` and that are not in `keep` (see the module docs).
pub(crate) fn isolate(script: &mut Script, user_ctxt: SyntaxContext, suffix: &str, keep: &HashSet<Id>) {
    let mut top = TopLevel { user_ctxt, keep, ids: vec![], seen: HashSet::default() };
    for s in &script.body {
        top.statement(s);
    }
    if top.ids.is_empty() {
        return;
    }
    let mut used = Names(HashSet::default());
    script.visit_with(&mut used);
    let mut names = HashMap::default();
    for id in top.ids {
        let name = fresh(&id.0, suffix, &mut used.0);
        names.insert(id, name);
    }
    // A lexical declaration of renamed bindings only: `var` (see above).
    for s in &mut script.body {
        if let Stmt::Decl(Decl::Var(v)) = s {
            if v.kind != VarDeclKind::Var
                && v.decls.iter().all(|d| matches!(&d.name, Pat::Ident(b) if names.contains_key(&b.id.to_id())))
            {
                v.kind = VarDeclKind::Var;
            }
        }
    }
    script.visit_mut_with(&mut Rename { names });
}

/// `<name><suffix>`, else `<name><n><suffix>` for the first `n` ≥ 2 that no
/// identifier of the program has and that is not a reserved word; added to
/// `used`.
fn fresh(name: &Atom, suffix: &str, used: &mut HashSet<Atom>) -> Atom {
    let mut n = 1usize;
    loop {
        let s = if n == 1 { format!("{name}{suffix}") } else { format!("{name}{n}{suffix}") };
        n += 1;
        let a = Atom::from(s);
        if !used.contains(&a) && !reserved(&a) {
            used.insert(a.clone());
            return a;
        }
    }
}

/// Not usable as a binding name in strict or sloppy scripts.
fn reserved(a: &Atom) -> bool {
    use swc_core::ecma::ast::EsReserved;
    a.is_reserved() || a.is_reserved_in_strict_mode(false) || a.is_reserved_in_strict_bind()
}

/// All identifier names of the program (bindings, references, labels).
struct Names(HashSet<Atom>);

impl Visit for Names {
    fn visit_ident(&mut self, i: &Ident) {
        self.0.insert(i.sym.clone());
    }
}

/// The ids of the generated bindings of the top-level scope, in order of
/// first declaration.
struct TopLevel<'a> {
    user_ctxt: SyntaxContext,
    keep: &'a HashSet<Id>,
    ids: Vec<Id>,
    seen: HashSet<Id>,
}

impl TopLevel<'_> {
    fn add(&mut self, i: &Ident) {
        if i.ctxt != self.user_ctxt && !self.keep.contains(&i.to_id()) && self.seen.insert(i.to_id()) {
            self.ids.push(i.to_id());
        }
    }

    /// A statement of the script's body: its declarations are top-level, as
    /// are the `var`s anywhere in it outside functions.
    fn statement(&mut self, s: &Stmt) {
        match s {
            Stmt::Decl(Decl::Fn(f)) => self.add(&f.ident),
            Stmt::Decl(Decl::Class(c)) => self.add(&c.ident),
            Stmt::Decl(Decl::Var(v)) => {
                for i in find_pat_ids::<_, Ident>(&v.decls) {
                    self.add(&i);
                }
            }
            _ => s.visit_with(&mut NestedVars(self)),
        }
    }
}

/// The `var`s of a nested statement that belong to the enclosing scope:
/// functions and classes are not entered, and block-scoped declarations
/// (`let`/`const`, classes, functions declared in a block, catch
/// parameters) are not top-level.
struct NestedVars<'a, 'b>(&'a mut TopLevel<'b>);

impl Visit for NestedVars<'_, '_> {
    fn visit_var_decl(&mut self, v: &VarDecl) {
        if v.kind == VarDeclKind::Var {
            for i in find_pat_ids::<_, Ident>(&v.decls) {
                self.0.add(&i);
            }
        }
    }
    fn visit_fn_decl(&mut self, _: &FnDecl) {}
    fn visit_class_decl(&mut self, _: &ClassDecl) {}
    fn visit_function(&mut self, _: &Function) {}
    fn visit_arrow_expr(&mut self, _: &ArrowExpr) {}
    fn visit_constructor(&mut self, _: &Constructor) {}
    fn visit_getter_prop(&mut self, _: &GetterProp) {}
    fn visit_setter_prop(&mut self, _: &SetterProp) {}
    fn visit_class(&mut self, _: &Class) {}
    fn visit_catch_clause(&mut self, c: &CatchClause) {
        c.body.visit_with(self);
    }
}

struct Rename {
    names: HashMap<Id, Atom>,
}

impl VisitMut for Rename {
    fn visit_mut_ident(&mut self, i: &mut Ident) {
        if let Some(n) = self.names.get(&(i.sym.clone(), i.ctxt)) {
            i.sym = n.clone();
        }
    }
    fn visit_mut_prop(&mut self, p: &mut Prop) {
        // `{x}` keeps its key: `{x: x$sfx}`.
        if let Prop::Shorthand(i) = p {
            if self.names.contains_key(&i.to_id()) {
                let key = PropName::Ident(IdentName::new(i.sym.clone(), i.span));
                let mut value = i.clone();
                self.visit_mut_ident(&mut value);
                *p = Prop::KeyValue(KeyValueProp { key, value: value.into() });
                return;
            }
        }
        p.visit_mut_children_with(self);
    }
}

#[cfg(test)]
mod tests {
    use swc_core::common::sync::Lrc;
    use swc_core::common::{FileName, Globals, Mark, SourceMap, SyntaxContext, GLOBALS};
    use swc_core::ecma::ast::{Ident, Program};
    use swc_core::ecma::codegen::{text_writer::JsWriter, Config, Emitter};
    use swc_core::ecma::parser::{parse_file_as_script, EsSyntax, Syntax};
    use swc_core::ecma::transforms::base::resolver;
    use swc_core::ecma::visit::{VisitMut, VisitMutWith};

    /// Resolves `src`, gives the identifiers named `_g…` a context of their
    /// own (as bindings made by a pass have), runs [`super::isolate`] and
    /// prints the result.
    fn isolate(src: &str) -> String {
        GLOBALS.set(&Globals::new(), || {
            let cm: Lrc<SourceMap> = Default::default();
            let fm = cm.new_source_file(Lrc::new(FileName::Anon), src.to_string());
            let script = parse_file_as_script(&fm, Syntax::Es(EsSyntax::default()), Default::default(), None, &mut vec![])
                .unwrap();
            let (unresolved, top) = (Mark::new(), Mark::new());
            let mut program = Program::Script(script);
            program.mutate(resolver(unresolved, top, false));
            struct Generated(SyntaxContext);
            impl VisitMut for Generated {
                fn visit_mut_ident(&mut self, i: &mut Ident) {
                    if i.sym.starts_with("_g") {
                        i.ctxt = self.0;
                    }
                }
            }
            program.visit_mut_with(&mut Generated(SyntaxContext::empty().apply_mark(Mark::new())));
            let Program::Script(script) = &mut program else { unreachable!() };
            super::isolate(script, SyntaxContext::empty().apply_mark(top), "$s", &Default::default());
            let mut buf = vec![];
            let mut emitter = Emitter {
                cfg: Config::default().with_minify(true),
                cm: cm.clone(),
                comments: None,
                wr: JsWriter::new(cm.clone(), "\n", &mut buf, None),
            };
            emitter.emit_program(&program).unwrap();
            String::from_utf8(buf).unwrap()
        })
    }

    #[test]
    fn lexical_declarations_of_generated_bindings_only_become_var() {
        assert_eq!(isolate("const _g = 1, _g2 = 2; let x = _g, _g3 = _g2;"), "var _g$s=1,_g2$s=2;let x=_g$s,_g3$s=_g2$s;");
        // Destructuring patterns stay lexical (the reference's rule: simple identifiers only).
        assert_eq!(isolate("const [_g] = a;"), "const[_g$s]=a;");
        // Not at the top level: neither renamed nor changed.
        assert_eq!(isolate("{ const _g = 1; } function f() { let _g = 1 }"), "{const _g=1;}function f(){let _g=1;}");
    }

    #[test]
    fn declarations_and_shorthand_properties() {
        assert_eq!(
            isolate("function _gf() { return {_gv} } class _gc {} for (var _gv in o) try {} catch (_ge) { var _gw } o = {_gw, x}; _gf.name;"),
            "function _gf$s(){return{_gv:_gv$s};}class _gc$s{}for(var _gv$s in o)try{}catch(_ge){var _gw$s;}o={_gw:_gw$s,x};_gf$s.name;"
        );
    }
}
