//! Lowering to ES5: the equivalent of `@babel/preset-env` 7.29 with
//! `{modules: false}` and no targets (every transform, block-scoping included).
//!
//! Helpers are inlined into the program (`external_helpers = false`) *before*
//! the taintflow pass, so they get instrumented like Babel's helpers do.
//!
//! The chain is `swc_ecma_preset_env::transform_from_env` with an empty
//! target set (`is_any_target` → every feature enabled) and the `es3` cargo
//! feature on, minus the exclusions listed below, followed by the passes that
//! preset-env either does not carry or that had to be split out.
//!
//! # preset-env 7.29 plugin → SWC
//!
//! Order is Babel's `debug: true` listing; "env" = the corresponding stage of
//! `swc_ecma_preset_env` (feature name in parentheses).
//!
//! | preset-env plugin                         | SWC                                                         |
//! |-------------------------------------------|-------------------------------------------------------------|
//! | transform-explicit-resource-management    | `proposal::explicit_resource_management` (run first, here)  |
//! | transform-duplicate-named-capturing-groups-regex | env regexp (`DuplicateNamedCapturingGroupsRegex`)    |
//! | transform-regexp-modifiers                | env regexp (`RegexpModifiers`) ¹                            |
//! | transform-unicode-sets-regex              | env regexp (`UnicodeSetsRegex`) ¹                           |
//! | proposal-class-static-block               | env `es2022::static_blocks` (`ClassStaticBlock`)            |
//! | proposal-private-property-in-object       | env es2022 (`PrivatePropertyInObject`)                      |
//! | proposal-class-properties                 | env `es2022::class_properties` (`ClassProperties`)          |
//! | proposal-private-methods                  | env `es2022::class_properties` (`PrivateMethods`)           |
//! | proposal-numeric-separator                | codegen: minified numbers are printed from their value      |
//! | proposal-logical-assignment-operators     | env es2021 (`LogicalAssignmentOperators`)                   |
//! | proposal-nullish-coalescing-operator      | env es2020 (`NullishCoalescing`)                            |
//! | proposal-optional-chaining                | env `es2020::optional_chaining` (`OptionalChaining`)        |
//! | proposal-json-strings                     | codegen: U+2028/U+2029 in strings are always escaped        |
//! | proposal-optional-catch-binding           | env es2019 (`OptionalCatchBinding`)                         |
//! | transform-parameters                      | env `es2015::parameters` (`Parameters`)                     |
//! | proposal-async-generator-functions        | env es2017/2018 (`AsyncGeneratorFunctions`)                 |
//! | proposal-object-rest-spread               | env es2018 (`ObjectRestSpread`)                             |
//! | transform-dotall-regex                    | env regexp (`DotAllRegex`) ²                                |
//! | proposal-unicode-property-regex           | env regexp (`UnicodePropertyRegex`)                         |
//! | transform-named-capturing-groups-regex    | env regexp (`NamedCapturingGroupsRegex`, `_wrap_reg_exp`)   |
//! | transform-async-to-generator              | env es2017 (`AsyncToGenerator`)                             |
//! | transform-exponentiation-operator         | env es2016 (`ExponentiationOperator`)                       |
//! | transform-template-literals               | env `es2015::template_literal` (`TemplateLiterals`)         |
//! | transform-literals                        | codegen with `target = Es5` (binary/octal numbers, `\u{…}`) |
//! | transform-function-name                   | env es2015 (`FunctionName`)                                 |
//! | transform-arrow-functions                 | env `es2015::arrow` (`ArrowFunctions`)                      |
//! | transform-block-scoped-functions          | env `es2015::block_scoped_functions` (Annex B.3.3 ⁴)        |
//! | transform-classes                         | env `es2015::classes` (`Classes`)                           |
//! | transform-object-super                    | env `es2015::object_super` (`ObjectSuper`)                  |
//! | transform-shorthand-properties            | env es2015 (`ShorthandProperties`)                          |
//! | transform-duplicate-keys                  | env es2015 (`DuplicateKeys`)                                |
//! | transform-computed-properties             | env `es2015::computed_properties`                           |
//! | transform-for-of                          | env `es2015::for_of` (`ForOf`)                              |
//! | transform-sticky-regex                    | env es2015 + regexp (`StickyRegex`) → `new RegExp(…, "y")`  |
//! | transform-unicode-escapes                 | codegen with `target = Es5`                                 |
//! | transform-unicode-regex                   | env regexp (`UnicodeRegex`) ²                               |
//! | transform-spread                          | env `es2015::spread` (`Spread`)                             |
//! | transform-destructuring                   | env `es2015::destructuring` (`Destructuring`)               |
//! | transform-block-scoping                   | env `es2015::block_scoping` (`BlockScoping`)                |
//! | transform-typeof-symbol                   | `es2015::typeof_symbol` run here, after env ³               |
//! | transform-new-target                      | env `es2015::new_target` (`NewTarget`)                      |
//! | transform-regenerator                     | env `es2015::generator` (`Regenerator`, `_ts_generator`)    |
//! | transform-member-expression-literals      | env es3 (`MemberExpressionLiterals`)                        |
//! | transform-property-literals               | env es3 (`PropertyLiterals`)                                |
//! | transform-reserved-words                  | env es3 (`ReservedWords`; `import` kept: `dynamic_import`)  |
//! | proposal-export-namespace-from            | env es2020 (`ExportNamespaceFrom`)                          |
//! | syntax-dynamic-import / top-level-await / import-meta | parser only, nothing to lower                   |
//!
//! Excluded from env: the four `Bugfix*` passes (Babel runs bugfix plugins
//! only with `bugfixes: true`, and they are moot when everything is lowered)
//! and `TypeOfSymbol` (see ³).
//!
//! ¹ SWC keeps the literal (with a warning) when a pattern cannot be
//!   rewritten, e.g. a `v`-flag property of strings other than `Basic_Emoji`
//!   (`\p{RGI_Emoji}`) or a backreference inside a case-insensitive
//!   modifier group; Babel/regexpu either rewrites or throws there.
//!   They are left as-is.
//! ² SWC turns `s`/`u` (and `y`, `d`) literals into `new RegExp(pattern, flags)`
//!   calls instead of rewriting the pattern like regexpu does; on an ES5
//!   engine without the flag such a call throws at run time, not at parse
//!   time. `has_indices` (`d`) and lookbehind are not lowered by preset-env
//!   either.
//! # Excluded plugins (`Options::lowering_exclude`)
//!
//! Each name is a preset-env plugin left out (Babel's `exclude`):
//!
//! - `block-scoping`: `let`/`const` (and the `let` bindings of lowered
//!   classes) are kept, with their TDZ. Generator and async function bodies
//!   are the exception: regenerator hoists every declaration of the body to
//!   one `var` list without renaming them, so a block-level `let t` would
//!   shadow a parameter or an outer `t` in the whole function, and closures
//!   in a loop would share one binding. Their bodies get block scoping
//!   (`generator_block_scoping`, after async-to-generator, before
//!   regenerator), as with full lowering; nested ordinary functions keep
//!   their `let`/`const`. The env chain is split for it: env without block
//!   scoping, regenerator and the three ES3 passes, then generator body
//!   scoping, regenerator and the ES3 passes, in env's order.
//!   `transform-block-scoped-functions` (a function declared in a block
//!   becomes a `let`) is applied only where block scoping is, in generator
//!   bodies (`generator_block_scoped_functions`, run just before): elsewhere
//!   the `let` would stay, and a function declared in a block of sloppy-mode
//!   code would no longer be a `var` of the enclosing function (Annex B), as
//!   it is in the source and with full lowering. (Babel with the same
//!   `exclude` makes it a `let` everywhere: `if (a) { function f() {} } f()`
//!   throws.)
//! - `function-name`: env without `FunctionName`. An anonymous function
//!   expression bound to a name (`var f = function () {}`, `x = …`,
//!   `{k: …}`, and arrows and methods, which arrive here as such) is left
//!   anonymous. With the pass it gets the binding's name, and where the body
//!   uses that name the renamer then calls the function `f1`: a new
//!   binding, visible to direct `eval` and in `toString()`, and a `name`
//!   that is not the source's. Left anonymous, the engine infers the same
//!   `name` from the binding (ES2015 name inference) wherever the lowered
//!   code keeps that syntactic position. Class lowering names the
//!   constructor function itself (`transform-classes`, not this plugin), as
//!   before.
//! - `reserved-words`: env without `ReservedWords` (with block scoping
//!   excluded too, the ES3 stage run after regenerator is only
//!   `property_literals` and `member_expression_literals`). A binding or
//!   reference spelled like a word reserved only in ES3 (`abstract`,
//!   `boolean`, `byte`, `char`, `double`, `final`, `float`, `goto`, `int`,
//!   `long`, `native`, `short`, `synchronized`, `throws`, `transient`,
//!   `volatile`) keeps its name; with the pass it becomes `_int` etc., also
//!   a global one, so `new Function`, direct `eval`, another script or
//!   `window.int` no longer see the source's name. These are ordinary
//!   identifiers in ES5 and later. Property names were never renamed by the
//!   pass; quoting of keys and member names (`o["class"]`) belongs to the
//!   member-expression- and property-literals passes, which stay.
//!   [`KeywordIdents`] is independent of it: it renames identifiers spelled
//!   like an ES5 keyword, which only lowering can produce.
//!
//! ³ In SWC the `TypeOfSymbol` feature also enables the `instanceof` →
//!   `_instanceof(a, B)` helper transform, which preset-env does not have
//!   (`@babel/plugin-transform-instanceof` is not part of it). It would turn
//!   every `instanceof` BinaryExpression into a CallExpression, so the
//!   feature is excluded and only `typeof_symbol` is run.
//! ⁴ Patched (vendor/README.md): in sloppy mode code a plain function
//!   declared in a block gets a block binding `_$f`, and, unless a `let`,
//!   `const`, `class` or parameter around it has the name, also a `var f` of
//!   the enclosing function or script, assigned where the declaration was
//!   (`{ function f() {} }` → `var f; { var _$f = function f() {}; f = _$f; }`).
//!   Async functions are plain by then: their ids are passed in
//!   (`set_async_declarations`, [`AsyncDecls`]).

use rustc_hash::FxHashSet as HashSet;
use std::sync::Mutex;

use swc_core::atoms::Atom;
use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::{BytePos, Mark, SyntaxContext};
use swc_core::ecma::ast::{
    ArrowExpr, BindingIdent, CallExpr, Callee, CatchClause, Class, ClassDecl, ClassExpr, Constructor, Decl,
    DefaultDecl, DoWhileStmt, ExportDecl, ExportDefaultDecl, Expr, FnDecl, FnExpr, ForInStmt, ForOfStmt, ForStmt,
    Function, GetterProp, Id, Ident, ImportSpecifier, Module, ModuleDecl, ModuleExportName, ModuleItem, Program,
    Script, SetterProp, Stmt, UsingDecl, VarDecl, VarDeclKind, WhileStmt,
};
use swc_core::common::DUMMY_SP;
use swc_core::ecma::utils::find_pat_ids;
use swc_core::ecma::transforms::base::assumptions::Assumptions;
use swc_core::ecma::transforms::base::helpers::{inject_helpers, Helpers, HELPERS};
use swc_core::ecma::transforms::base::hygiene;
use swc_core::ecma::transforms::base::rename::{contains_eval, renamer_keep_contexts, Renamer};
use swc_core::ecma::visit::{Visit, VisitMut, VisitMutWith, VisitWith};
use swc_core::ecma::ast::Regex;
use swc_core::ecma::transforms::compat::es2015::typeof_symbol;
use swc_core::ecma::transforms::proposal::explicit_resource_management::explicit_resource_management;
use crate::timing::stage;
use swc_ecma_compat_es2015::{
    generator::generator, generator_block_scoped_functions, generator_block_scoping, set_async_declarations,
    set_strict_context,
    work_budget,
};
use swc_ecma_compat_es3::{es3, member_expression_literals, property_literals};
use swc_ecma_preset_env::{transform_from_env, Config, EnvConfig, Feature, FeatureOrModule, Targets, Versions};

/// The preset-env plugins that [`lower`] leaves out (see the module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Exclude {
    pub(crate) block_scoping: bool,
    pub(crate) function_name: bool,
    pub(crate) reserved_words: bool,
}

/// Names accepted in `Options::lowering_exclude`.
pub(crate) const EXCLUDABLE: &[&str] = &["block-scoping", "function-name", "reserved-words"];

impl Exclude {
    pub(crate) fn from_names<'a>(names: impl IntoIterator<Item = &'a String>) -> Result<Self, String> {
        let mut e = Exclude::default();
        for n in names {
            match n.as_str() {
                "block-scoping" => e.block_scoping = true,
                "function-name" => e.function_name = true,
                "reserved-words" => e.reserved_words = true,
                _ => return Err(format!("unknown lowering.exclude name {n:?} (known: {})", EXCLUDABLE.join(", "))),
            }
        }
        Ok(e)
    }
}

/// Lowers `program` to ES5 (but for `exclude_plugins`) with helpers inlined,
/// then resolves name clashes (see [`KeepUserTopLevel`]). `program` must have
/// gone through `resolver(unresolved_mark, top_level_mark, …)`; `significant`
/// (its bytes that are neither whitespace nor comments) sets the work budget.
///
/// `keep_eval_scopes`: user bindings visible to a direct eval keep their
/// names too (see [`EvalScopes`]); for a taint pass that keeps direct evals.
pub(crate) fn lower(
    program: &mut Program,
    unresolved_mark: Mark,
    top_level_mark: Mark,
    comments: &SingleThreadedComments,
    significant: usize,
    keep_eval_scopes: bool,
    strict_context: bool,
    exclude_plugins: Exclude,
) -> Result<(), TooMuchWork> {
    // The user's identifiers, before lowering adds any (only when a direct
    // eval may need them).
    let unresolved_ctxt = SyntaxContext::empty().apply_mark(unresolved_mark);
    let source_ids = (keep_eval_scopes && contains_eval(&*program, false)).then(|| {
        let mut ids = SourceIds { unresolved: unresolved_ctxt, ids: HashSet::default() };
        program.visit_with(&mut ids);
        ids.ids
    });
    let mut exclude = vec![
        Feature::TypeOfSymbol,
        Feature::BugfixAsyncArrowsInClass,
        Feature::BugfixEdgeDefaultParam,
        Feature::BugfixTaggedTemplateCaching,
        Feature::BugfixSafariIdDestructuringCollisionInFunctionExpression,
    ];
    if exclude_plugins.function_name {
        exclude.push(Feature::FunctionName);
    }
    if exclude_plugins.reserved_words {
        exclude.push(Feature::ReservedWords);
    }
    // The passes after block scoping in env, run below.
    let split = exclude_plugins.block_scoping;
    if split {
        exclude.extend([
            Feature::BlockScopedFunctions,
            Feature::BlockScoping,
            Feature::Regenerator,
            Feature::PropertyLiterals,
            Feature::MemberExpressionLiterals,
            Feature::ReservedWords,
        ]);
    }
    let config = Config {
        // Every target unset → `is_any_target` → every transform enabled.
        // (`targets: None` would read a browserslist config from the cwd.)
        targets: Some(Targets::Versions(Versions::default())),
        // Keeps `import` in `import(x)` out of the reserved-words renaming.
        dynamic_import: true,
        exclude: exclude.into_iter().map(FeatureOrModule::Feature).collect(),
        ..Default::default()
    };
    // `v`-flag literals are kept verbatim: SWC would rewrite them into
    // `new RegExp(<expanded class>, "u")`, Babel may throw. Hide them from the
    // regexp passes and put them back afterwards.
    let mut shield = VShield { hidden: vec![], restore: false };
    stage("vshield", || program.visit_mut_with(&mut shield));
    // The source's own block-scoped bindings (see [`GeneratedLexical`]).
    let mut lexical = UserLexical { ids: HashSet::default() };
    if split {
        stage("user_lexical", || program.visit_with(&mut lexical));
    }
    // Async function declarations, which Annex B.3.3 leaves alone (see
    // `set_async_declarations`).
    let mut async_decls = AsyncDecls { ids: HashSet::default() };
    stage("async_decls", || program.visit_with(&mut async_decls));
    set_async_declarations(async_decls.ids);
    // A script in a strict context: no Annex B.3.3 (`set_strict_context`).
    set_strict_context(strict_context);
    work_budget::set(crate::stack::lowering_work(significant), crate::stack::pattern_work(significant));
    // Unlimited again, no async declarations and no strict context, however
    // this ends (a panic in a pass included), for whatever runs next on this
    // thread.
    struct Unlimited;
    impl Drop for Unlimited {
        fn drop(&mut self) {
            work_budget::set(u64::MAX, u64::MAX);
            set_async_declarations(HashSet::default());
            set_strict_context(false);
        }
    }
    let unlimited = Unlimited;
    // Unwinds out of the pass that runs out of budget: the program is half
    // lowered and is discarded.
    let done = work_budget::catch(|| HELPERS.set(&Helpers::new(false), || {
        stage("explicit_resource_management", || program.mutate(explicit_resource_management()));
        stage("preset_env", || {
            program.mutate(transform_from_env(
                unresolved_mark,
                Some(comments),
                EnvConfig::from(config),
                Assumptions::default(),
            ))
        });
        if split {
            stage("generated_lexical", || {
                program.visit_mut_with(&mut GeneratedLexical { user: &lexical.ids, in_loop: false })
            });
            stage("generator_block_scoping", || program.mutate(generator_block_scoped_functions()));
            stage("generator_block_scoping", || program.mutate(generator_block_scoping(unresolved_mark)));
            stage("regenerator", || program.mutate(generator(unresolved_mark, Some(comments))));
            // Env's ES3 passes (`dynamic_import: true` keeps `import`).
            if exclude_plugins.reserved_words {
                // A hand-copied subset of `es3()`: a change there must be mirrored here.
                stage("es3", || program.mutate((property_literals(), member_expression_literals())));
            } else {
                stage("es3", || program.mutate(es3(true)));
            }
        }
        stage("typeof_symbol", || program.mutate(typeof_symbol(Default::default())));
        // Nothing hidden: the restoring walk would change nothing.
        if !shield.hidden.is_empty() {
            shield.restore = true;
            stage("vshield", || program.visit_mut_with(&mut shield));
        }
        stage("inject_helpers", || program.mutate(inject_helpers(unresolved_mark)));
    }));
    drop(unlimited);
    if done.is_err() {
        return Err(TooMuchWork);
    }
    stage("keyword_idents", || program.visit_mut_with(&mut KeywordIdents));
    let top_level_ctxt = SyntaxContext::empty().apply_mark(top_level_mark);
    let mut names = UserTopLevelNames { ctxt: top_level_ctxt, names: HashSet::default() };
    stage("top_level_names", || program.visit_with(&mut names));
    let mut generated = GeneratedTopLevel {
        user_ctxt: top_level_ctxt,
        ids: HashSet::default(),
        lexical: exclude_plugins.block_scoping,
        top: false,
    };
    stage("top_level_names", || program.visit_with(&mut generated));
    let mut eval_scopes =
        EvalScopes { unresolved: unresolved_ctxt, frames: vec![], user: HashSet::default(), fn_names: HashSet::default() };
    if let Some(source_ids) = &source_ids {
        eval_scopes.frames.push(Frame::default());
        stage("eval_scopes", || program.visit_with(&mut eval_scopes));
        eval_scopes.pop();
        eval_scopes.user.retain(|id| source_ids.contains(id));
    }
    let eval_names: HashSet<Atom> = eval_scopes.user.iter().map(|id| id.0.clone()).collect();
    stage("renamer", || program.mutate(renamer_keep_contexts(
        hygiene::Config::hygiene_default(),
        KeepUserTopLevel {
            user_ctxt: top_level_ctxt,
            reserved: names.names,
            generated_top_level: generated.ids,
            eval_user: eval_scopes.user,
            fn_names: eval_scopes.fn_names,
            eval_names,
            source_ids: source_ids.unwrap_or_default(),
            offered: Default::default(),
        },
    )));
    Ok(())
}

/// The source's async function (and async generator) declarations.
struct AsyncDecls {
    /// The start of each one's name (one declaration each, unlike an id: a
    /// plain function of the same name may share its binding).
    ids: HashSet<BytePos>,
}

impl Visit for AsyncDecls {
    fn visit_fn_decl(&mut self, f: &FnDecl) {
        if f.function.is_async && !f.ident.span.is_dummy() {
            self.ids.insert(f.ident.span.lo);
        }
        f.visit_children_with(self);
    }
}

/// Bindings the source declares with `let`, `const`, `using` or `class`,
/// and catch parameters.
struct UserLexical {
    ids: HashSet<Id>,
}

impl Visit for UserLexical {
    fn visit_var_decl(&mut self, v: &VarDecl) {
        if v.kind != VarDeclKind::Var {
            self.ids.extend(find_pat_ids::<_, Id>(&v.decls));
        }
        v.visit_children_with(self);
    }
    fn visit_catch_clause(&mut self, c: &CatchClause) {
        // A destructured parameter is unpacked into a `let` in the body
        // (one binding per execution of the clause, as in the source).
        if let Some(p) = &c.param {
            self.ids.extend(find_pat_ids::<_, Id>(p));
        }
        c.visit_children_with(self);
    }
    fn visit_using_decl(&mut self, u: &UsingDecl) {
        self.ids.extend(find_pat_ids::<_, Id>(&u.decls));
        u.visit_children_with(self);
    }
    fn visit_class_decl(&mut self, c: &ClassDecl) {
        self.ids.insert(c.ident.to_id());
        c.visit_children_with(self);
    }
    fn visit_export_default_decl(&mut self, d: &ExportDefaultDecl) {
        // `export default class D {}` binds `D` like a class declaration.
        if let DefaultDecl::Class(ClassExpr { ident: Some(i), .. }) = &d.decl {
            self.ids.insert(i.to_id());
        }
        d.visit_children_with(self);
    }
}

/// With block scoping excluded: a `let`/`const` that declares none of the
/// source's block-scoped bindings ([`UserLexical`]) was made by lowering
/// (parameters moved into the body, the bindings of a destructured
/// `for (var … of/in …)` head, loop temporaries), which relies on block
/// scoping to turn it into a `var`, as the source's binding is. It becomes a
/// `var` here, with `= undefined` in a loop body where it has no initializer
/// (as block scoping does). Kept as `let`, a parameter `x` moved into the
/// body would clash with a `var x` or `function x` of the body (a
/// SyntaxError), and a destructured `var` of a loop head would not be
/// visible after the loop.
struct GeneratedLexical<'a> {
    user: &'a HashSet<Id>,
    /// In a loop body of the current function.
    in_loop: bool,
}

impl GeneratedLexical<'_> {
    fn in_function(&mut self, f: impl FnOnce(&mut Self)) {
        let old = std::mem::replace(&mut self.in_loop, false);
        f(self);
        self.in_loop = old;
    }
    fn loop_body(&mut self, body: &mut Stmt) {
        let old = std::mem::replace(&mut self.in_loop, true);
        body.visit_mut_with(self);
        self.in_loop = old;
    }
}

impl VisitMut for GeneratedLexical<'_> {
    fn visit_mut_function(&mut self, f: &mut Function) {
        self.in_function(|v| f.visit_mut_children_with(v));
    }
    fn visit_mut_arrow_expr(&mut self, f: &mut ArrowExpr) {
        self.in_function(|v| f.visit_mut_children_with(v));
    }
    fn visit_mut_constructor(&mut self, f: &mut Constructor) {
        self.in_function(|v| f.visit_mut_children_with(v));
    }
    fn visit_mut_for_stmt(&mut self, s: &mut ForStmt) {
        s.init.visit_mut_with(self);
        s.test.visit_mut_with(self);
        s.update.visit_mut_with(self);
        self.loop_body(&mut s.body);
    }
    fn visit_mut_for_in_stmt(&mut self, s: &mut ForInStmt) {
        s.left.visit_mut_with(self);
        s.right.visit_mut_with(self);
        self.loop_body(&mut s.body);
    }
    fn visit_mut_for_of_stmt(&mut self, s: &mut ForOfStmt) {
        s.left.visit_mut_with(self);
        s.right.visit_mut_with(self);
        self.loop_body(&mut s.body);
    }
    fn visit_mut_while_stmt(&mut self, s: &mut WhileStmt) {
        s.test.visit_mut_with(self);
        self.loop_body(&mut s.body);
    }
    fn visit_mut_do_while_stmt(&mut self, s: &mut DoWhileStmt) {
        self.loop_body(&mut s.body);
        s.test.visit_mut_with(self);
    }
    fn visit_mut_var_decl(&mut self, v: &mut VarDecl) {
        v.visit_mut_children_with(self);
        if v.kind == VarDeclKind::Var || find_pat_ids::<_, Id>(&v.decls).iter().any(|i| self.user.contains(i)) {
            return;
        }
        v.kind = VarDeclKind::Var;
        if self.in_loop {
            for d in &mut v.decls {
                if d.init.is_none() {
                    d.init = Some(Expr::undefined(DUMMY_SP));
                }
            }
        }
    }
}

/// The quadratic parts of block scoping, destructuring or generator lowering
/// ran out of [`crate::stack::lowering_work`]: the program is discarded.
pub(crate) struct TooMuchWork;

/// Hygiene in which the user's top-level bindings always keep their names.
///
/// A script shares the global scope with other scripts, so its top-level
/// names are API; when an inlined helper (or a binding made by lowering,
/// e.g. `_loop`) clashes with one, the generated binding is the one renamed,
/// as Babel does. Contexts are kept (`renamer_keep_contexts`), so the later
/// passes still see the resolver's scoping (`unresolved_mark` included).
///
/// SWC's renamer offers every binding its own name first and only moves on
/// when the name is already taken by a binding that the scope uses (its
/// reverse map). The top-level scope is named first, so it is enough that
/// the *generated* top-level bindings never take a user top-level name: the
/// user bindings then get their own names, enter the reverse map, and nested
/// bindings are renamed only on a real clash (capture of a user binding).
/// A rename in progress (`n > 0`) also avoids user top-level names.
///
/// SWC starts `n` of a binding at the last `n` used for the same name in the
/// scope (`RESET_N`), so a user binding named after a renamed helper would be
/// offered `name2` first; a user top-level binding is therefore always
/// offered its own name on the first call.
///
/// Inside functions only real clashes are resolved, and SWC may rename the
/// user's binding rather than the generated one (`var _this = this` of a
/// lowered arrow next to a user `_this`). That is invisible, except to a
/// direct eval, which names the original binding in a string. With
/// [`EvalScopes`], the user bindings declared in a function that contains a
/// direct eval are treated like user top-level bindings: offered their own
/// name first, and bindings that lowering made, or a rename in progress,
/// avoid their names.
struct KeepUserTopLevel {
    /// Context of the source's top-level bindings (`top_level_mark`).
    user_ctxt: SyntaxContext,
    /// User top-level bindings already offered their own name.
    offered: Mutex<HashSet<Id>>,
    /// Names of the source's top-level bindings (`top_level_mark`).
    reserved: HashSet<Atom>,
    /// Bindings of the top-level scope that are not the user's (helpers,
    /// lowering temporaries, hoisted block-scoped `var`s).
    generated_top_level: HashSet<Id>,
    /// User bindings visible to a direct eval ([`EvalScopes`]).
    eval_user: HashSet<Id>,
    /// Their names.
    eval_names: HashSet<Atom>,
    /// The identifiers of the source (empty unless `eval_names` is used).
    source_ids: HashSet<Id>,
    /// Own names of function expressions and nested function declarations:
    /// not avoided. Lowering makes them to give a function its `name`
    /// (`var g = function g() {}`, the constructor `function A() {}` inside
    /// the wrapper of a lowered class), where they name the function itself,
    /// as the source's name does. (Top-level declarations made by lowering
    /// are the helpers, which do avoid the names.)
    fn_names: HashSet<Id>,
}

impl Renamer for KeepUserTopLevel {
    type Target = Id;

    const MANGLE: bool = false;
    const RESET_N: bool = true;

    fn new_name_for(&self, orig: &Id, n: &mut usize) -> Atom {
        if (orig.1 == self.user_ctxt || self.eval_user.contains(orig))
            && self.offered.lock().unwrap_or_else(|e| e.into_inner()).insert(orig.clone())
        {
            return orig.0.clone();
        }
        let avoid_reserved = *n > 0 || self.generated_top_level.contains(orig);
        let avoid_eval = !self.eval_names.is_empty()
            && (*n > 0 || !(self.source_ids.contains(orig) || self.fn_names.contains(orig)));
        loop {
            let name: Atom = if *n == 0 { orig.0.clone() } else { format!("{}{}", orig.0, n).into() };
            *n += 1;
            if !(avoid_reserved && self.reserved.contains(&name)) && !(avoid_eval && self.eval_names.contains(&name)) {
                return name;
            }
        }
    }
}

/// Every identifier of the program that is not a global (bindings and their
/// references).
struct SourceIds {
    unresolved: SyntaxContext,
    ids: HashSet<Id>,
}

impl Visit for SourceIds {
    fn visit_ident(&mut self, i: &Ident) {
        if i.ctxt != self.unresolved {
            self.ids.insert(i.to_id());
        }
    }
}

/// The bindings declared in each function (and the program) that contains a
/// direct eval, i.e. a call of the unresolved `eval`, in its body or in a
/// nested function: a direct eval sees them all by name.
struct EvalScopes {
    unresolved: SyntaxContext,
    frames: Vec<Frame>,
    /// Bindings of the frames that contain a direct eval.
    user: HashSet<Id>,
    /// Own names of function expressions and nested function declarations.
    fn_names: HashSet<Id>,
}

#[derive(Default)]
struct Frame {
    declared: Vec<Id>,
    has_eval: bool,
}

impl EvalScopes {
    fn declare(&mut self, i: &Ident) {
        if let Some(f) = self.frames.last_mut() {
            f.declared.push(i.to_id());
        }
    }

    fn pop(&mut self) {
        let Some(f) = self.frames.pop() else { return };
        if f.has_eval {
            self.user.extend(f.declared);
            if let Some(outer) = self.frames.last_mut() {
                outer.has_eval = true;
            }
        }
    }

    fn in_frame<N: VisitWith<Self>>(&mut self, name: Option<&Ident>, n: &N) {
        self.frames.push(Frame::default());
        if let Some(name) = name {
            self.declare(name);
        }
        n.visit_children_with(self);
        self.pop();
    }
}

impl Visit for EvalScopes {
    fn visit_function(&mut self, f: &Function) {
        self.in_frame(None, f);
    }
    fn visit_arrow_expr(&mut self, a: &ArrowExpr) {
        self.in_frame(None, a);
    }
    fn visit_fn_expr(&mut self, f: &FnExpr) {
        // The name of a function expression is bound inside it.
        if let Some(i) = &f.ident {
            self.fn_names.insert(i.to_id());
        }
        self.in_frame(f.ident.as_ref(), &*f.function);
    }
    fn visit_fn_decl(&mut self, f: &FnDecl) {
        self.declare(&f.ident);
        if self.frames.len() > 1 {
            self.fn_names.insert(f.ident.to_id());
        }
        f.function.visit_with(self);
    }
    fn visit_class_decl(&mut self, c: &ClassDecl) {
        self.declare(&c.ident);
        c.class.visit_with(self);
    }
    fn visit_binding_ident(&mut self, b: &BindingIdent) {
        // Parameters, `var`/`let`/`const` patterns, catch parameters (and
        // simple assignment targets, which only widens the set).
        self.declare(&b.id);
    }
    fn visit_call_expr(&mut self, c: &CallExpr) {
        if matches!(&c.callee, Callee::Expr(e) if matches!(&**e, Expr::Ident(i) if &*i.sym == "eval" && i.ctxt == self.unresolved)) {
            if let Some(f) = self.frames.last_mut() {
                f.has_eval = true;
            }
        }
        c.visit_children_with(self);
    }
}

struct UserTopLevelNames {
    ctxt: SyntaxContext,
    names: HashSet<Atom>,
}

impl Visit for UserTopLevelNames {
    fn visit_ident(&mut self, i: &Ident) {
        if i.ctxt == self.ctxt {
            self.names.insert(i.sym.clone());
        }
    }
}

/// Bindings declared in the program's top-level scope (function-level `var`
/// hoisting included; nested functions are not entered) whose context is not
/// the user's top-level one.
struct GeneratedTopLevel {
    user_ctxt: SyntaxContext,
    ids: HashSet<Id>,
    /// `let`/`const` are kept: only those of top-level statements are in
    /// the top-level scope.
    lexical: bool,
    /// Visiting a top-level statement (not something nested in it).
    top: bool,
}

impl GeneratedTopLevel {
    fn add(&mut self, i: &Ident) {
        if i.ctxt != self.user_ctxt {
            self.ids.insert(i.to_id());
        }
    }
}

impl Visit for GeneratedTopLevel {
    fn visit_script(&mut self, s: &Script) {
        for st in &s.body {
            self.top = matches!(st, Stmt::Decl(Decl::Var(_)));
            st.visit_with(self);
        }
    }
    fn visit_module(&mut self, m: &Module) {
        for item in &m.body {
            self.top = matches!(
                item,
                ModuleItem::Stmt(Stmt::Decl(Decl::Var(_)))
                    | ModuleItem::ModuleDecl(ModuleDecl::ExportDecl(ExportDecl { decl: Decl::Var(_), .. }))
            );
            item.visit_with(self);
        }
    }
    fn visit_var_decl(&mut self, v: &VarDecl) {
        // The first declaration reached from a top-level declaration
        // statement is that statement.
        let top = std::mem::take(&mut self.top);
        if self.lexical && v.kind != VarDeclKind::Var && !top {
            return;
        }
        v.visit_children_with(self);
    }
    fn visit_function(&mut self, _: &Function) {}
    fn visit_arrow_expr(&mut self, _: &ArrowExpr) {}
    fn visit_constructor(&mut self, _: &Constructor) {}
    fn visit_getter_prop(&mut self, _: &GetterProp) {}
    fn visit_setter_prop(&mut self, _: &SetterProp) {}
    fn visit_class(&mut self, _: &Class) {}
    fn visit_catch_clause(&mut self, c: &CatchClause) {
        // The catch parameter is block-scoped; `var`s in the body are not.
        c.body.visit_with(self);
    }

    fn visit_fn_decl(&mut self, f: &FnDecl) {
        self.add(&f.ident);
    }
    fn visit_class_decl(&mut self, c: &ClassDecl) {
        self.add(&c.ident);
    }
    fn visit_binding_ident(&mut self, b: &BindingIdent) {
        // Reached only through declarations (patterns of `var`/`let`/`const`),
        // since functions, arrows and catch parameters are not entered.
        self.add(&b.id);
    }
    fn visit_import_specifier(&mut self, s: &ImportSpecifier) {
        match s {
            ImportSpecifier::Named(n) => self.add(&n.local),
            ImportSpecifier::Default(d) => self.add(&d.local),
            ImportSpecifier::Namespace(n) => self.add(&n.local),
        }
    }
}

/// Renames identifiers spelled like a keyword (`{class: class extends A {}}`
/// gets the name `class` from its key, and the class lowering then emits
/// `function class(…)`). The source cannot bind such a name, so every one is
/// generated; `_<kw>` as in `transform-reserved-words`, clashes are left to
/// the renamer that runs next. (env's `ReservedWords` pass misses this case.)
struct KeywordIdents;

impl VisitMut for KeywordIdents {
    /// Import/export names (`export {x as default}`, `import {class as c}`)
    /// are module API, not bindings: never renamed.
    fn visit_mut_module_export_name(&mut self, _: &mut ModuleExportName) {}

    fn visit_mut_ident(&mut self, i: &mut Ident) {
        if is_keyword(&i.sym) {
            i.sym = format!("_{}", i.sym).into();
        }
    }
}

/// Words reserved in every mode of ES5+ (no `yield`/`await`/`let`/`static`/
/// strict-mode future reserved words: those are valid sloppy identifiers).
fn is_keyword(s: &str) -> bool {
    matches!(
        s,
        "break" | "case" | "catch" | "class" | "const" | "continue" | "debugger" | "default" | "delete"
            | "do" | "else" | "enum" | "export" | "extends" | "false" | "finally" | "for" | "function"
            | "if" | "import" | "in" | "instanceof" | "new" | "null" | "return" | "super" | "switch"
            | "this" | "throw" | "true" | "try" | "typeof" | "var" | "void" | "while" | "with"
    )
}

const SHIELD: &str = "\0taintflow-v:";

/// Swaps `v`-flag regex literals for inert placeholders and back.
struct VShield {
    hidden: Vec<Regex>,
    restore: bool,
}

impl VisitMut for VShield {
    fn visit_mut_regex(&mut self, r: &mut Regex) {
        if !self.restore {
            if r.flags.contains('v') {
                let i = self.hidden.len();
                let orig = std::mem::replace(r, Regex { span: r.span, exp: format!("{SHIELD}{i}").into(), flags: Atom::from("") });
                self.hidden.push(orig);
            }
        } else if let Some(i) = r.exp.strip_prefix(SHIELD).and_then(|i| i.parse::<usize>().ok()) {
            if let Some(orig) = self.hidden.get(i) {
                *r = orig.clone();
            }
        }
    }
}
