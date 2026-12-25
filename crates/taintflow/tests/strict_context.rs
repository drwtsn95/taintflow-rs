//! `Options::strict_context` at parse time: the script is strict code from its
//! first token, so what only sloppy code allows is a syntax error.

use taintflow::{transform, Error, Lowering, Options, SourceType};

fn opts(source_type: SourceType, strict_context: bool) -> Options {
    let mut o = Options::new(source_type, "s.js");
    o.strict_context = strict_context;
    o
}

fn parse_error(src: &str, o: &Options) -> String {
    match transform(src, o) {
        Err(Error::Parse { message, .. }) => message,
        other => panic!("{src}: expected a parse error, got {other:?}"),
    }
}

/// Valid sloppy code, invalid strict code.
const SLOPPY_ONLY: &[&str] = &[
    "with (o) x;",
    "var a = 010;",
    "010;",
    "var a = 08;",
    "08.5;",
    "var s = '\\01';",
    "var s = '\\8';",
    "var s = '\\9';",
    "var s = '\\08';",
    "var s = '\\09';",
    "delete x;",
    "delete (x);",
    "function f(a, a) {}",
    "(function (a, b, a) {});",
    "var o = { m: function (a, a) {} };",
    "var let = 1;",
    "let = 1;",
    "var static = 1;",
    "var implements = 1;",
    "var interface, package, private, protected, public;",
    "var yield = 1;",
    "function let() {}",
    "eval = 1;",
    "arguments = 1;",
    "arguments++;",
    "--eval;",
    "eval += 1;",
    "[eval] = a;",
    "({ a: arguments } = o);",
    "({ eval } = o);",
    "({ arguments = 1 } = o);",
    "for (eval in o);",
    "function eval() {}",
    "function f(eval) {}",
    "var arguments;",
    "try {} catch (eval) {}",
    "var {eval} = o;",
    "let {arguments = 1} = o;",
    "try {} catch ({eval}) {}",
    "function f({arguments}) {}",
    "if (x) function f() {}",
    "label: function f() {}",
];

#[test]
fn sloppy_only_syntax_is_refused() {
    for src in SLOPPY_ONLY {
        transform(src, &opts(SourceType::Script, false)).unwrap_or_else(|e| panic!("{src}: {e}"));
        let message = parse_error(src, &opts(SourceType::Script, true));
        assert!(!message.is_empty(), "{src}");
        // The same as with a directive, and as in a module.
        parse_error(&format!("'use strict'; {src}"), &opts(SourceType::Script, false));
        parse_error(src, &opts(SourceType::Module, false));
    }
}

/// Positions are those of the source (no directive is added before it).
#[test]
fn error_positions() {
    let e = transform("x;\n  with (o) y;", &opts(SourceType::Script, true)).unwrap_err();
    assert!(matches!(e, Error::Parse { line: 2, column: 2, .. }), "{e:?}");
    let e = transform("010", &opts(SourceType::Script, true)).unwrap_err();
    assert!(matches!(e, Error::Parse { line: 1, column: 0, .. }), "{e:?}");
}

/// Also refused in strict functions and classes of a sloppy script (the
/// parser's strictness, as for a directive).
#[test]
fn strict_functions_and_classes() {
    for src in [
        "function f(a, a) { 'use strict' }",
        "function f() { 'use strict'; var s = '\\8' }",
        "class A { m(a, a) {} }",
        "class A { m() { delete x } }",
    ] {
        parse_error(src, &opts(SourceType::Script, false));
    }
}

/// Valid strict code: the output is the same with and without the option
/// (alone it changes nothing but a function declared in a block, see
/// below), and ordinary sloppy-compatible forms parse.
#[test]
fn valid_code_is_unchanged() {
    for src in [
        "var s = '\\0'; var n = 0o10 + 0x1 + 0b1 + 0.5 + 0; delete o.x; function f(a, b) { return a + b }",
        "var o = { eval, arguments }; o.eval = 1; o.let = 2; var x = o.static;",
        "<!-- an html comment in a script\nx = 1;",
        "var await = 1; async function g() { await x }",
        "function f(a, b = 1, ...c) {} (a, b) => a; ({ m(a, b) {} });",
        "l: for (;;) break l;",
        "class A { static m() { return new.target } }",
        "var t = `\\0`;",
    ] {
        for lowering in [Lowering::Es5, Lowering::None] {
            let mut on = opts(SourceType::Script, true);
            on.lowering = lowering;
            let mut off = opts(SourceType::Script, false);
            off.lowering = lowering;
            let a = transform(src, &on).unwrap_or_else(|e| panic!("{src}: {e}"));
            let b = transform(src, &off).unwrap();
            assert_eq!(a.code, b.code, "{src}");
            assert_eq!(a.map, b.map, "{src}");
        }
    }
}

/// A function declared in a block: in strict code it is the block's only,
/// without the `var` sloppy mode code gives it (Annex B.3.3).
#[test]
fn block_function_has_no_annex_b_var() {
    let src = "if (x) { function f() {} } l: for (;;) break l;";
    let on = transform(src, &opts(SourceType::Script, true)).unwrap().code;
    assert_eq!(on, "/* taintflow:transformed */if(taintflow.Flow.of(x).release()){var f=function f(){};}l:for(;;)break l;");
    let off = transform(src, &opts(SourceType::Script, false)).unwrap().code;
    assert!(off.contains("var f;if("), "{off}");
    let mut none = opts(SourceType::Script, true);
    none.lowering = Lowering::None;
    let mut none_off = opts(SourceType::Script, false);
    none_off.lowering = Lowering::None;
    assert_eq!(transform(src, &none).unwrap().code, transform(src, &none_off).unwrap().code);
}

/// Modules are strict anyway: the option does not change what they accept.
#[test]
fn modules() {
    let src = "import x from 'y'; export const z = x;";
    assert_eq!(transform(src, &opts(SourceType::Module, true)).unwrap().code, transform(src, &opts(SourceType::Module, false)).unwrap().code);
    parse_error("with (o) x;", &opts(SourceType::Module, true));
}
