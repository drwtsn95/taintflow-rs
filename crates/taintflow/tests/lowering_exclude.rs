//! `Options::lowering_exclude` through the whole pipeline. Behaviour (the
//! output run in a VM) is tested by the addon's tests.

use taintflow::{transform, Error, Lowering, Options, SourceType, FEATURES};

fn opts(exclude: &[&str], source_type: SourceType) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.source_map = false;
    o.lowering_exclude = exclude.iter().map(|s| s.to_string()).collect();
    o
}

fn run(src: &str, exclude: &[&str]) -> String {
    transform(src, &opts(exclude, SourceType::Script)).unwrap().code
}

fn body(code: &str) -> &str {
    code.strip_prefix("/* taintflow:transformed */").unwrap()
}

const BS: &[&str] = &["block-scoping"];

const FN: &[&str] = &["function-name"];
const ALL: &[&str] = &["block-scoping", "function-name"];

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"lowering-exclude:block-scoping"));
    assert!(FEATURES.contains(&"lowering-exclude:function-name"));
}

/// `let`/`const` stay, a block binding shadowing a top-level one keeps its
/// name (full lowering makes it a renamed `var`).
#[test]
fn spec_vector() {
    let src = "let a = 1; const b = () => a; { let a = 2; }";
    assert_eq!(run(src, BS), "/* taintflow:transformed */let a=1;const b=function b(){return a;};{let a=2;}");
    assert_eq!(run(src, &[]), "/* taintflow:transformed */var a=1;var b=function b(){return a;};{var a1=2;}");
}

#[test]
fn classes_stay_let_like() {
    let out = run("class K {} { class B {} } var x = class C {};", BS);
    assert!(body(&out).contains("let K=function K(){"), "{out}");
    assert!(out.contains("{let B=function B(){"), "{out}");
    assert!(out.contains("var x=function C(){"), "{out}");
    let m = transform("export let x = 1; export class C {} export default class D {}", &opts(BS, SourceType::Module)).unwrap().code;
    assert!(m.contains("export let x=1;export let C=function C(){"), "{m}");
    assert!(m.contains("let D=function D(){") && m.ends_with("export{D as default};"), "{m}");
}

/// Generator and async bodies are block scoped (regenerator hoists their
/// declarations); ordinary functions nested in them are not.
#[test]
fn generator_bodies_are_block_scoped() {
    let out = run(
        "function* g(t) { if (t) { let t = 3; yield t; } for (let i = 0; i < 2; i++) yield () => i; \
         function h() { let u = 1; for (const j of t) h(() => j); } }",
        BS,
    );
    // The block `t` is renamed (not the parameter), the loop body with the
    // captured `i` became `_loop`, `h` keeps its `let`/`const`.
    assert!(out.contains("function g(t){var _loop,_$t,i;function h(){let u=1;"), "{out}");
    assert!(out.contains("{const j=__rt.intercept("), "{out}");
    assert!(out.contains("_$t=3;return[4,_$t];"), "{out}");
    assert!(out.contains("_loop=function(i){"), "{out}");

    let out = run("async function f(e, t) { if (x) { let t = new Date() } return t() }", BS);
    assert!(!out.contains("let ") && !out.contains("const "), "{out}");
    assert!(out.contains("_$t=__rt.intercept({type:\"NewExpression\""), "{out}");

    // A generator nested in an ordinary function nested in a generator:
    // its hoisted `x` is renamed, as `yield x` is `b`'s.
    let out = run("function* a() { function b() { let x = 1; function* c() { { let x = 2; } yield x; } } }", BS);
    assert!(out.contains("function b(){let x=1;function c(){var x1;"), "{out}");
    assert!(out.contains("x1=2;}return[4,x];"), "{out}");
}

/// Outside generator bodies a function declared in a block stays a
/// declaration: in sloppy mode it is also a `var` of the enclosing function
/// (Annex B), which `let f = function f() {}` would not be.
#[test]
fn block_functions_outside_generators() {
    let out = run("if (a) { function f(){} } f();", BS);
    assert!(out.contains("){function f(){}}"), "{out}");
    let out = run("function* g() { { function f(){} } yield f; }", BS);
    // Hoisted out of its block: renamed, as with full lowering (`f` after
    // the block is a global).
    assert!(out.contains("function g(){var _$f;"), "{out}");
}

/// Lowering moves parameters into the body and unpacks destructured `var`
/// loop heads with `let`s, which only block scoping made `var`s: here they
/// are `var`s too (a `let x` next to the body's `var x` would not parse).
#[test]
fn bindings_made_by_lowering_are_vars() {
    let out = run("function g(x = 1) { var x; let y; return x + y; }", BS);
    assert!(out.contains("function g(){var x=") && out.contains("var x;let y;"), "{out}");
    let out = run("f(([e, s]) => { var e = e + 1; });", BS);
    assert!(out.contains("function(param){var _param="), "{out}");
    let out = run("for (var [a, b] of c) {} for (const [d] of e) {}", BS);
    assert!(out.contains("){var _step_value=") && out.contains("){const _step_value="), "{out}");
    // In a loop body, without initializer: reset each iteration.
    let out = run("for (;;) { (function (p = 1) {}); }", BS);
    assert!(!out.contains("let "), "{out}");
    // The source's own `let`/`const`/`class`, also destructured, stay.
    let out = run("let {a: [x1] = []} = o; const k = 1; class C {}", BS);
    assert!(out.contains("let tmp="), "{out}");
    assert!(out.contains("const k=1;let C="), "{out}");
}

/// A destructured catch parameter is unpacked into a `let` of the clause:
/// one binding per execution, as in the source.
#[test]
fn destructured_catch_parameter_stays_let() {
    let out = run("for (let i = 0; i < 3; i++) { try { throw {v: i} } catch ({v}) { fs.push(() => v) } }", BS);
    assert!(out.contains("catch(param){let v="), "{out}");
}

#[test]
fn tdz_and_loops_outside_generators_are_native() {
    let out = run("for (let i = 0; i < 3; i++) fs.push(() => i); x; let x = 1;", BS);
    assert!(out.contains("for(let i=0;"), "{out}");
    assert!(!out.contains("_loop"), "{out}");
    assert!(out.ends_with("let x=1;"), "{out}");
}

#[test]
fn no_exclusion_is_full_lowering() {
    for src in ["let a = 1; { let a = 2; } class K {}", "if (a) { function f(){} }", "for (let i of x) f(() => i);"] {
        let mut o = opts(&[], SourceType::Script);
        assert_eq!(transform(src, &o).unwrap().code, run(src, &[]));
        o.lowering_exclude.insert("block-scoping".into());
        assert_ne!(transform(src, &o).unwrap().code, run(src, &[]), "{src}");
    }
    // Only generator bodies: block scoped either way.
    let src = "function* g() { for (let i of x) yield () => i; { let i = 1; } } async function f(t) { if (t) { const t = 1 } }";
    assert_eq!(run(src, BS), run(src, &[]));
}

#[test]
fn without_lowering_the_exclusion_changes_nothing() {
    let src = "let a = 1; function* g() { { let a = 2; yield a; } }";
    let mut o = opts(BS, SourceType::Script);
    o.lowering = Lowering::None;
    let mut d = o.clone();
    d.lowering_exclude.clear();
    assert_eq!(transform(src, &o).unwrap().code, transform(src, &d).unwrap().code);
}

#[test]
fn unknown_names_are_transform_errors() {
    for n in ["transform-function-name", "transform-block-scoping", "", "Block-Scoping", "function_name"] {
        match transform("a", &opts(&[n], SourceType::Script)) {
            Err(Error::Transform(m)) => {
                assert!(m.starts_with(&format!("unknown lowering.exclude name {n:?}")), "{n:?}: {m}")
            }
            other => panic!("{n:?}: {other:?}"),
        }
    }
    // Also when nothing would be lowered.
    let mut o = opts(&["x"], SourceType::Script);
    o.lowering = Lowering::None;
    assert!(matches!(transform("a", &o), Err(Error::Transform(_))));
}

/// Class methods named like an outer binding they use (a known pitfall of
/// class lowering) under this profile: the method still sees the outer
/// binding.
#[test]
fn class_method_named_like_outer_binding() {
    let out = run("class k { k(n) { return n ? new k().k(n - 1) + 1 : 0 } static s() { return k } }", BS);
    assert!(out.contains("let k=__rt.intercept({type:\"CallExpression\",callee:()=>new __rt.RValue(function(){\"use strict\";function k(){"), "{out}");
    // The method's function is renamed, so `k` in it is the class.
    assert!(out.contains("{key:\"k\",value:function k1(n){"), "{out}");
}

/// `var f = function () { f() }` keeps `f` as is: no name added (full
/// lowering names it, and renames that name `f1` since the body uses `f`).
#[test]
fn function_name_spec_vector() {
    let src = "var f = function () { return f };";
    assert_eq!(run(src, FN), "/* taintflow:transformed */var f=function(){return f;};");
    assert_eq!(run(src, ALL), "/* taintflow:transformed */var f=function(){return f;};");
    assert_eq!(run(src, &[]), "/* taintflow:transformed */var f=function f1(){return f;};");
    // The spec vector's block-scoping and function-name parts, both excluded.
    let src = "let a = 1; const b = () => a; { let a = 2; } var f = function () { return f };";
    assert_eq!(run(src, ALL), "/* taintflow:transformed */let a=1;const b=function(){return a;};{let a=2;}var f=function(){return f;};");
    assert_eq!(run(src, FN), "/* taintflow:transformed */var a=1;var b=function(){return a;};{var a1=2;}var f=function(){return f;};");
}

/// Every form the plugin names stays anonymous: function expressions bound
/// by `var`/`let`/`const`, `=`, a logical assignment or an object key, and
/// the functions lowering makes of arrows and methods.
#[test]
fn function_name_leaves_functions_anonymous() {
    let cases = [
        ("var g = function () {};", "var g=function(){};"),
        ("var a = () => 1;", "var a=function(){return 1;};"),
        ("x = function () { return x };", "x=function(){return x;};"),
        ("var o = { m() { return m }, k: function () {}, n: () => 1 };", "var o={m:function(){return m;},k:function(){},n:function(){return 1;}};"),
        ("var q = function* () {};", "var q=function(){"),
        ("var n = function named() { return named };", "var n=function named(){return named;};"),
    ];
    for (src, want) in cases {
        let out = run(src, FN);
        assert!(body(&out).starts_with(want) || body(&out).contains(want), "{src}: {out}");
        assert_eq!(run(src, ALL).replace("let ", "var "), out.replace("let ", "var "), "{src}");
    }
    let out = run("var o = { k: function () {} }; y ||= function () {};", FN);
    assert!(out.contains("k:function(){}") && out.contains("(y=function(){})"), "{out}");
    assert!(!out.contains("function k") && !out.contains("function y"), "{out}");
    // Full lowering names all of them.
    let out = run("var g = function () {}; var o = { m() {}, k: function () {} }; var a = () => 1;", &[]);
    assert!(out.contains("var g=function g(){}") && out.contains("m:function m(){}") && out.contains("k:function k(){}"), "{out}");
    assert!(out.contains("var a=function a(){return 1;}"), "{out}");
}

/// Class lowering names the constructor function itself (not this plugin):
/// unchanged by the exclusion.
#[test]
fn function_name_keeps_class_names() {
    for src in [
        "var K = class { m() { return K } };",
        "var L = class {}; var o = { J: class {} };",
        "class C { static s = () => C }",
    ] {
        assert_eq!(run(src, FN), run(src, &[]), "{src}");
    }
    assert!(run("var L = class {};", FN).contains("var L=function L(){"));
    let m = transform("export default class { m() {} } export const f = () => 1;", &opts(FN, SourceType::Module)).unwrap().code;
    assert!(m.contains("export var f=function(){return 1;};"), "{m}");
}

/// Programs without an anonymous function expression to name are unchanged.
#[test]
fn function_name_changes_nothing_else() {
    for src in [
        "function f() { return f } var x = function named() {}; a.b = 1;",
        "class K { m() { return 1 } } let [p, ...q] = r; for (const i of j) k(`${i}`);",
        "a.b = function () {}; o[k] = () => 1; f(function () {}); var { d = function () {} } = o;",
    ] {
        assert_eq!(run(src, FN), run(src, &[]), "{src}");
        assert_eq!(run(src, ALL), run(src, BS), "{src}");
    }
}
