//! Strict code (ECMAScript §11.2.2), decided on the source as parsed.
//!
//! Strict are: module code; a script whose directive prologue holds
//! `"use strict"`; a function (also a method, getter or setter, or an arrow
//! with a block body) whose body's prologue holds it; everything inside a class
//! (heritage, computed keys, methods, fields, static blocks). Nested code
//! inherits strictness.
//!
//! The taint pass runs on the lowered program, where classes are gone and
//! code may have moved (a static field initialiser after the class, a
//! generator body inside a state machine). So the strict parts of the source
//! are recorded as byte ranges before lowering, and a node of the lowered
//! program is strict when its own span, or the span of its nearest
//! ancestor that has one, lies entirely in such a range. Code generated without a
//! span takes the strictness of the place it was inserted at; a function
//! of the lowered program with a `"use strict"` directive (the wrapper
//! function of a lowered class) is strict as a whole.

use std::collections::HashMap;

use swc_core::common::{BytePos, Span, Spanned};
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{Visit, VisitWith};

/// The strict parts of a program: see the module documentation.
/// Computed with [`StrictCode::of`] on the program as parsed.
#[derive(Debug, Clone, Default)]
pub struct StrictCode {
    /// The whole program is strict (a module, or a script with the directive).
    program: bool,
    /// Disjoint byte ranges `[lo, hi]`, sorted.
    ranges: Vec<(BytePos, BytePos)>,
    /// The first position of the source: a span starting below it is not a
    /// position of the source (the source-markers pre-pass tags spans with
    /// positions of an internal file placed before the source).
    floor: BytePos,
    /// The original position of each internal one (see [`Self::unmark`]).
    internal: HashMap<BytePos, BytePos>,
}

impl StrictCode {
    /// The strict parts of `program`, which must be the program as parsed
    /// (spans of the source, nothing lowered yet).
    pub fn of(program: &Program) -> Self {
        Self::of_in(program, false)
    }

    /// [`StrictCode::of`] for a program that runs in a strict context
    /// (`strict_context`: as if the script began with `"use strict"`).
    pub fn of_in(program: &Program, strict_context: bool) -> Self {
        let floor = program.span().lo;
        let whole = strict_context
            || match program {
                Program::Module(_) => true,
                Program::Script(s) => has_use_strict(&s.body),
            };
        if whole {
            return StrictCode { program: true, ranges: vec![], floor, internal: HashMap::default() };
        }
        let mut c = Collect { ranges: vec![] };
        program.visit_with(&mut c);
        // No range is collected inside another one, so once sorted they are
        // disjoint.
        c.ranges.sort_unstable();
        StrictCode { program: false, ranges: c.ranges, floor, internal: HashMap::default() }
    }

    /// The whole program is strict.
    pub fn program(&self) -> bool {
        self.program
    }

    /// Tells where the internal positions below the source stand in it
    /// (internal position -> original one): the source-markers pre-pass
    /// tags spans of functions, bodies and first statements with them.
    pub fn unmark(&mut self, internal: HashMap<BytePos, BytePos>) {
        self.internal = internal;
    }

    /// `span` as a span of the source as parsed; `None` for a dummy span,
    /// or an internal position that stands for none. Such code takes the
    /// strictness of the place it sits at, like generated code.
    pub(crate) fn resolve(&self, span: Span) -> Option<Span> {
        let pos = |p: BytePos| match p {
            _ if p.is_dummy() => None,
            _ if p >= self.floor => Some(p),
            _ => self.internal.get(&p).copied(),
        };
        Some(Span::new(pos(span.lo)?, pos(span.hi)?))
    }

    /// Whether a node with this (source) span is strict code: it lies
    /// entirely inside a strict range. A node that only starts in one is
    /// outside it (`function () { "use strict" }.call(x)` is sloppy, only the
    /// function is strict).
    pub(crate) fn contains(&self, span: Span) -> bool {
        if self.program {
            return true;
        }
        let i = self.ranges.partition_point(|&(lo, _)| lo <= span.lo);
        i > 0 && span.hi <= self.ranges[i - 1].1
    }
}

/// Whether a directive prologue (the leading string-literal expression
/// statements of `body`) holds `"use strict"`, written without escapes or
/// line continuations.
pub(crate) fn has_use_strict(body: &[Stmt]) -> bool {
    for stmt in body {
        let Stmt::Expr(ExprStmt { expr, .. }) = stmt else { return false };
        let Expr::Lit(Lit::Str(s)) = &**expr else { return false };
        let strict = match &s.raw {
            Some(raw) => raw.len() == 12 && &raw[1..11] == "use strict",
            None => s.value == "use strict",
        };
        if strict {
            return true;
        }
    }
    false
}

/// Whether a function body (absent only in TypeScript declarations) starts with a `"use strict"` directive.
pub(crate) fn body_is_strict(body: Option<&FunctionBody>) -> bool {
    body.is_some_and(|b| has_use_strict(&b.stmts))
}

struct Collect {
    ranges: Vec<(BytePos, BytePos)>,
}

impl Collect {
    fn push(&mut self, span: Span) {
        if !span.is_dummy() {
            self.ranges.push((span.lo, span.hi));
        }
    }
}

impl Collect {
    fn member(&mut self, key: &PropName, f: &Function) {
        key.visit_with(self);
        if body_is_strict(f.body.as_ref()) {
            self.push(Span::new(key.span().hi.max(f.span.lo), f.span.hi));
        } else {
            f.visit_children_with(self);
        }
    }
}

impl Visit for Collect {
    fn visit_class(&mut self, c: &Class) {
        self.push(c.span);
    }

    fn visit_function(&mut self, f: &Function) {
        if body_is_strict(f.body.as_ref()) {
            self.push(f.span);
        } else {
            f.visit_children_with(self);
        }
    }

    fn visit_arrow_expr(&mut self, a: &ArrowExpr) {
        match &*a.body {
            ArrowFunctionBody::FunctionBody(b) if has_use_strict(&b.stmts) => self.push(a.span),
            _ => a.visit_children_with(self),
        }
    }

    // A computed key of an object literal member is evaluated outside the
    // member's function: the range of a strict member starts after the key.
    fn visit_method_prop(&mut self, p: &MethodProp) {
        self.member(&p.key, &p.function);
    }

    fn visit_getter_prop(&mut self, p: &GetterProp) {
        self.member(&p.key, &p.function);
    }

    fn visit_setter_prop(&mut self, p: &SetterProp) {
        self.member(&p.key, &p.function);
    }
}
