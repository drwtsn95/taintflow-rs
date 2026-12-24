//! Babel `scope.isStatic(node)` (@babel/traverse 7.29.7, `scope/index.js`):
//! `this` / `super` → static; an identifier with a binding → `binding.constant`;
//! an unbound identifier → static iff its name is in `Scope.globals` or
//! `Scope.contextVariables`; anything else (literals included) → not static.
//!
//! Bindings are identified by SWC resolver ids (`(Atom, SyntaxContext)`), so
//! `resolver` must have run. A binding is not constant (Babel `Binding.reassign`)
//! when it is:
//! - an assignment target (any operator, destructuring included), an
//!   `++`/`--` argument, a `delete` argument, a for-in/of head without a
//!   declaration (`registerConstantViolation` / `getAssignmentIdentifiers`);
//! - declared more than once (`var x; var x`, param + var, duplicate params,
//!   function + var — `registerBinding` on an existing own binding);
//! - a `var` in a for-in/of head, or a `var` with an initializer / a function
//!   declaration inside a loop body (`Binding` ctor, `isInitInLoop`);
//! - an import other than a namespace import (`kind === "module"`).

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use swc_core::common::{Mark, SyntaxContext};
use swc_core::ecma::ast::*;
use swc_core::ecma::utils::find_pat_ids;
use swc_core::ecma::visit::{Visit, VisitWith};

/// Babel `Scope.globals` + `Scope.contextVariables` (@babel/traverse 7.29.7).
///
/// Generated in `harness/node_modules` with
/// `[...require("@babel/helper-globals/data/builtin-lower.json"),
///   ...require("@babel/helper-globals/data/builtin-upper.json")]`
/// (@babel/helper-globals 7.29.17), followed by the context variables
/// `["arguments","undefined","Infinity","NaN"]` not already present.
pub const BUILTIN_GLOBALS: &[&str] = &[
    "decodeURI", "decodeURIComponent", "encodeURI", "encodeURIComponent", "escape",
    "eval", "globalThis", "isFinite", "isNaN", "parseFloat", "parseInt", "undefined",
    "unescape", "AggregateError", "Array", "ArrayBuffer", "Atomics", "BigInt",
    "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "Error",
    "EvalError", "FinalizationRegistry", "Float16Array", "Float32Array", "Float64Array",
    "Function", "Infinity", "Int16Array", "Int32Array", "Int8Array", "Intl", "Iterator",
    "JSON", "Map", "Math", "NaN", "Number", "Object", "Promise", "Proxy", "RangeError",
    "ReferenceError", "Reflect", "RegExp", "Set", "SharedArrayBuffer", "String", "Symbol",
    "SyntaxError", "TypeError", "Uint16Array", "Uint32Array", "Uint8Array",
    "Uint8ClampedArray", "URIError", "WeakMap", "WeakRef", "WeakSet", "arguments",
];

/// Constancy of every binding of a program.
pub(crate) struct Bindings {
    declared: HashMap<Id, u32>,
    non_const: HashSet<Id>,
    unresolved_ctxt: SyntaxContext,
}

impl Bindings {
    pub(crate) fn collect(program: &Program, unresolved_mark: Mark) -> Self {
        let mut c = Collector {
            b: Bindings {
                declared: Default::default(),
                non_const: Default::default(),
                unresolved_ctxt: SyntaxContext::empty().apply_mark(unresolved_mark),
            },
            in_loop_body: false,
        };
        program.visit_with(&mut c);
        c.b
    }

    /// Babel `scope.isStatic(node)`.
    /// Parentheses are looked through (Babel's AST has none).
    pub(crate) fn is_static(&self, e: &Expr) -> bool {
        match e {
            Expr::Paren(p) => self.is_static(&p.expr),
            Expr::This(_) => true,
            Expr::Ident(i) => {
                let id = i.to_id();
                if i.ctxt != self.unresolved_ctxt && self.declared.contains_key(&id) {
                    self.declared[&id] == 1 && !self.non_const.contains(&id)
                } else {
                    BUILTIN_GLOBALS.contains(&&*i.sym)
                }
            }
            _ => false,
        }
    }

    fn declare(&mut self, id: Id) {
        *self.declared.entry(id).or_default() += 1;
    }

    fn declare_pat<T>(&mut self, pat: &T)
    where
        T: VisitWith<swc_core::ecma::utils::DestructuringFinder<Id>>,
    {
        for id in find_pat_ids::<_, Id>(pat) {
            self.declare(id);
        }
    }

    fn reassign(&mut self, id: Id) {
        self.non_const.insert(id);
    }
}

struct Collector {
    b: Bindings,
    /// Inside the `body` of a loop, not crossing a function boundary.
    in_loop_body: bool,
}

impl Collector {
    fn function_parent<T: VisitWith<Self> + ?Sized>(&mut self, n: &T) {
        let saved = std::mem::replace(&mut self.in_loop_body, false);
        n.visit_children_with(self);
        self.in_loop_body = saved;
    }

    fn loop_body(&mut self, body: &Stmt) {
        let saved = std::mem::replace(&mut self.in_loop_body, true);
        body.visit_with(self);
        self.in_loop_body = saved;
    }

    /// Babel `getAssignmentIdentifiers` → `reassign`.
    fn violate_pat(&mut self, p: &Pat) {
        match p {
            Pat::Ident(b) => self.b.reassign(b.id.to_id()),
            Pat::Array(a) => a.elems.iter().flatten().for_each(|e| self.violate_pat(e)),
            Pat::Object(o) => self.violate_object(o),
            Pat::Rest(r) => self.violate_pat(&r.arg),
            Pat::Assign(a) => self.violate_pat(&a.left),
            Pat::Expr(e) => self.violate_expr(e),
            Pat::Invalid(_) => {}
        }
    }

    fn violate_object(&mut self, o: &ObjectPat) {
        for p in &o.props {
            match p {
                ObjectPatProp::KeyValue(kv) => self.violate_pat(&kv.value),
                ObjectPatProp::Assign(a) => self.b.reassign(a.key.id.to_id()),
                ObjectPatProp::Rest(r) => self.violate_pat(&r.arg),
            }
        }
    }

    fn violate_expr(&mut self, e: &Expr) {
        match e {
            Expr::Ident(i) => self.b.reassign(i.to_id()),
            Expr::Paren(p) => self.violate_expr(&p.expr),
            _ => {}
        }
    }

    fn for_x_head(&mut self, left: &ForHead) {
        match left {
            ForHead::Pat(p) => self.violate_pat(p),
            ForHead::VarDecl(v) if v.kind == VarDeclKind::Var => {
                for id in find_pat_ids::<_, Id>(&v.decls) {
                    self.b.reassign(id);
                }
            }
            _ => {}
        }
    }
}

impl Visit for Collector {
    // ---- function parents (Babel `isFunctionParent`) ----
    fn visit_function(&mut self, n: &Function) {
        for p in &n.params {
            self.b.declare_pat(&p.pat);
        }
        self.function_parent(n);
    }
    fn visit_arrow_expr(&mut self, n: &ArrowExpr) {
        self.b.declare_pat(&n.params);
        self.function_parent(n);
    }
    fn visit_constructor(&mut self, n: &Constructor) {
        for p in &n.params {
            match p {
                ParamOrTsParamProp::Param(p) => self.b.declare_pat(&p.pat),
                ParamOrTsParamProp::TsParamProp(p) => self.b.declare_pat(&p.param),
            }
        }
        self.function_parent(n);
    }
    fn visit_static_block(&mut self, n: &StaticBlock) {
        self.function_parent(n);
    }

    // ---- declarations ----
    fn visit_var_decl(&mut self, n: &VarDecl) {
        for d in &n.decls {
            let ids = find_pat_ids::<_, Id>(&d.name);
            let in_loop = n.kind == VarDeclKind::Var && d.init.is_some() && self.in_loop_body;
            for id in ids {
                if in_loop {
                    self.b.reassign(id.clone());
                }
                self.b.declare(id);
            }
        }
        n.visit_children_with(self);
    }
    fn visit_fn_decl(&mut self, n: &FnDecl) {
        let id = n.ident.to_id();
        if self.in_loop_body {
            self.b.reassign(id.clone());
        }
        self.b.declare(id);
        n.visit_children_with(self);
    }
    fn visit_class_decl(&mut self, n: &ClassDecl) {
        self.b.declare(n.ident.to_id());
        n.visit_children_with(self);
    }
    fn visit_fn_expr(&mut self, n: &FnExpr) {
        if let Some(i) = &n.ident {
            self.b.declare(i.to_id());
        }
        n.visit_children_with(self);
    }
    fn visit_class_expr(&mut self, n: &ClassExpr) {
        if let Some(i) = &n.ident {
            self.b.declare(i.to_id());
        }
        n.visit_children_with(self);
    }
    fn visit_catch_clause(&mut self, n: &CatchClause) {
        if let Some(p) = &n.param {
            self.b.declare_pat(p);
        }
        n.visit_children_with(self);
    }
    fn visit_import_specifier(&mut self, n: &ImportSpecifier) {
        let local = match n {
            ImportSpecifier::Named(s) => &s.local,
            ImportSpecifier::Default(s) => &s.local,
            ImportSpecifier::Namespace(s) => &s.local,
        };
        self.b.declare(local.to_id());
        if !matches!(n, ImportSpecifier::Namespace(_)) {
            self.b.reassign(local.to_id());
        }
    }

    // ---- constant violations ----
    fn visit_assign_expr(&mut self, n: &AssignExpr) {
        match &n.left {
            AssignTarget::Simple(SimpleAssignTarget::Ident(b)) => self.b.reassign(b.id.to_id()),
            AssignTarget::Simple(SimpleAssignTarget::Paren(p)) => self.violate_expr(&p.expr),
            AssignTarget::Pat(AssignTargetPat::Array(a)) => {
                a.elems.iter().flatten().for_each(|e| self.violate_pat(e))
            }
            AssignTarget::Pat(AssignTargetPat::Object(o)) => self.violate_object(o),
            _ => {}
        }
        n.visit_children_with(self);
    }
    fn visit_update_expr(&mut self, n: &UpdateExpr) {
        self.violate_expr(&n.arg);
        n.visit_children_with(self);
    }
    fn visit_unary_expr(&mut self, n: &UnaryExpr) {
        if n.op == UnaryOp::Delete {
            self.violate_expr(&n.arg);
        }
        n.visit_children_with(self);
    }

    // ---- loops ----
    fn visit_for_in_stmt(&mut self, n: &ForInStmt) {
        self.for_x_head(&n.left);
        n.left.visit_with(self);
        n.right.visit_with(self);
        self.loop_body(&n.body);
    }
    fn visit_for_of_stmt(&mut self, n: &ForOfStmt) {
        self.for_x_head(&n.left);
        n.left.visit_with(self);
        n.right.visit_with(self);
        self.loop_body(&n.body);
    }
    fn visit_for_stmt(&mut self, n: &ForStmt) {
        n.init.visit_with(self);
        n.test.visit_with(self);
        n.update.visit_with(self);
        self.loop_body(&n.body);
    }
    fn visit_while_stmt(&mut self, n: &WhileStmt) {
        n.test.visit_with(self);
        self.loop_body(&n.body);
    }
    fn visit_do_while_stmt(&mut self, n: &DoWhileStmt) {
        self.loop_body(&n.body);
        n.test.visit_with(self);
    }
}
