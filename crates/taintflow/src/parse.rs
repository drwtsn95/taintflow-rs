//! Parsing: SWC ES-latest, every ES syntax the Babel reference accepts.

use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::sync::Lrc;
use swc_core::common::{BytePos, SourceFile, SourceMap, Spanned};
use swc_core::ecma::ast::{EsVersion, Function, IfStmt, Program, Script, Stmt};
use swc_core::ecma::parser::error::SyntaxError;
use swc_core::ecma::parser::input::Tokens;
use swc_core::ecma::parser::{error::Error as SwcError, lexer::Lexer, Context, EsSyntax, Parser, StringInput, Syntax};
use swc_core::ecma::visit::{Visit, VisitWith};

use crate::{Error, SourceType};

/// `Error::Transform` message for input nested deeper than the limit.
pub(crate) const TOO_DEEP: &str = "input nesting too deep";

pub(crate) fn parse(
    cm: &SourceMap,
    fm: &Lrc<SourceFile>,
    source_type: SourceType,
    comments: &SingleThreadedComments,
    max_nesting: u32,
    strict_context: bool,
) -> Result<Program, Error> {
    // preset-env 7.29 enables `using` declarations (explicit resource management).
    let syntax = Syntax::Es(EsSyntax { explicit_resource_management: true, ..Default::default() });
    // What `parse_file_as_script`/`_module` do, plus the nesting limit of the
    // vendored parser: deeper input is refused before it can overflow the
    // stack of this or any later pass (`stack`).
    let mut lexer = Lexer::new(syntax, EsVersion::latest(), StringInput::from(&**fm), Some(comments));
    if strict_context {
        // A script in a strict context is strict code from its first token,
        // as if it began with `"use strict"`: what only sloppy code allows
        // (`with`, legacy octal literals and escapes, `delete x`, `let` or
        // `static` as a name, assignment to `eval`, …) is refused, as a strict
        // caller would refuse it. Set before the parser reads the first token.
        lexer.set_ctx(lexer.ctx() | Context::Strict);
    }
    let mut parser = Parser::new_from(lexer);
    parser.set_max_nesting(max_nesting);
    parser.set_max_statement_nesting(crate::stack::MAX_STATEMENT_NESTING);
    let program = match source_type {
        SourceType::Script => parser.parse_script().map(Program::Script),
        SourceType::Module => parser.parse_module().map(Program::Module),
    };
    if parser.nesting_too_deep() {
        return Err(Error::Transform(TOO_DEEP.into()));
    }
    let mut recovered = parser.take_errors();
    let program = program.map_err(|e| to_error(cm, &e))?;
    if let Program::Script(script) = &program {
        if !recovered.is_empty() {
            let allowed = if strict_context { vec![] } else { annex_b_if_functions(script) };
            recovered.retain(|e| !(*e.kind() == SyntaxError::DeclNotAllowed && allowed.contains(&e.span().lo)));
        }
    }
    // A recoverable error is still a syntax error for Babel.
    if let Some(e) = recovered.first() {
        return Err(to_error(cm, e));
    }
    // Cheap pre-check: only a source with `import` can have `new import(…)`.
    if fm.src.contains("import") {
        if let Some(lo) = new_import(&program) {
            let loc = cm.lookup_char_pos(lo);
            return Err(Error::Parse { message: NEW_IMPORT.into(), line: loc.line as u32, column: loc.col.0 as u32 });
        }
    }
    Ok(program)
}

/// Babel's message for `new import(…)`.
const NEW_IMPORT: &str = "Cannot use new with import(...).";

/// Start of the first `import(…)` that is the head of the callee of a `new`
/// without parentheses (`new import(x)`, `new import(x).y`): an import call
/// is not a MemberExpression, so ECMAScript refuses it; the parser takes it
/// as `new (import(x))`. `new import.meta` is valid (a MetaProperty is a
/// MemberExpression), as is `new (import(x))`.
fn new_import(program: &Program) -> Option<BytePos> {
    use swc_core::ecma::ast::{Callee, Expr, NewExpr};
    struct V(Option<BytePos>);
    impl Visit for V {
        fn visit_new_expr(&mut self, n: &NewExpr) {
            let mut e = &*n.callee;
            loop {
                e = match e {
                    Expr::Member(m) => &m.obj,
                    Expr::Call(c) => match &c.callee {
                        Callee::Expr(callee) => callee,
                        Callee::Import(_) => {
                            let lo = c.span.lo;
                            self.0 = Some(self.0.map_or(lo, |p| p.min(lo)));
                            break;
                        }
                        Callee::Super(_) => break,
                    },
                    Expr::TaggedTpl(t) => &t.tag,
                    _ => break,
                };
            }
            n.visit_children_with(self);
        }
    }
    let mut v = V(None);
    program.visit_with(&mut v);
    v.0
}

/// Starts of plain function declarations that are the clause of an `if` in
/// sloppy code (`if (x) function f(){}`, Annex B.3.3). SWC reports them as
/// recoverable `DeclNotAllowed` but builds the right AST; Babel accepts them.
fn annex_b_if_functions(script: &Script) -> Vec<BytePos> {
    struct V {
        strict: bool,
        found: Vec<BytePos>,
    }
    fn has_use_strict(stmts: &[Stmt]) -> bool {
        stmts
            .iter()
            .map_while(|s| s.as_expr().and_then(|e| e.expr.as_lit()).and_then(|l| match l {
                swc_core::ecma::ast::Lit::Str(s) => Some(s),
                _ => None,
            }))
            .any(|s| s.raw.as_ref().is_some_and(|r| &r[1..r.len() - 1] == "use strict"))
    }
    impl V {
        fn clause(&mut self, s: &Stmt) {
            if let Some(f) = s.as_decl().and_then(|d| d.as_fn_decl()) {
                if !self.strict && !f.function.is_async && !f.function.is_generator {
                    self.found.push(f.function.span.lo);
                }
            }
        }
    }
    impl Visit for V {
        fn visit_if_stmt(&mut self, n: &IfStmt) {
            self.clause(&n.cons);
            if let Some(alt) = &n.alt {
                self.clause(alt);
            }
            n.visit_children_with(self);
        }
        fn visit_function(&mut self, n: &Function) {
            let old = self.strict;
            self.strict |= n.body.as_ref().is_some_and(|b| has_use_strict(&b.stmts));
            n.visit_children_with(self);
            self.strict = old;
        }
        fn visit_class(&mut self, n: &swc_core::ecma::ast::Class) {
            let old = self.strict;
            self.strict = true;
            n.visit_children_with(self);
            self.strict = old;
        }
    }
    let mut v = V { strict: has_use_strict(&script.body), found: vec![] };
    script.visit_with(&mut v);
    v.found
}

fn to_error(cm: &SourceMap, e: &SwcError) -> Error {
    let loc = cm.lookup_char_pos(e.span().lo);
    Error::Parse { message: e.kind().msg().into_owned(), line: loc.line as u32, column: loc.col.0 as u32 }
}
