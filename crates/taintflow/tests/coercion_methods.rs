//! `Options::coercion_methods` through the whole pipeline.

use taintflow::{transform, Lowering, Options, SourceMarkers, SourceType, FEATURES};

fn opts(lowering: Lowering, markers: bool) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    o.lowering = lowering;
    o.coercion_methods = true;
    if markers {
        o.source_markers = Some(SourceMarkers::new("ID"));
    }
    o
}

fn run(src: &str) -> String {
    transform(src, &opts(Lowering::Es5, false)).unwrap().code
}

fn count(code: &str) -> usize {
    code.matches("coercionResult(").count()
}

/// The lowered methods without their names (`function toString(){` →
/// `function(){`): the form of the vectors.
fn anonymous(code: &str) -> String {
    let mut out = code.to_string();
    for name in ["toString", "valueOf", "toJSON", "value"] {
        out = out.replace(&format!("function {name}("), "function(");
    }
    out
}

const MEMBER_V: &str = r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(this),property:()=>new __rt.RValue("v")}).value"#;

#[test]
fn spec_vectors() {
    let src = "var o = { toString() { return this.v }, valueOf: function () { return 1 }, toJSON: () => x }; o.toString = function () { return 'a' };";
    assert_eq!(
        anonymous(&run(src)),
        format!(
            r#"/* taintflow:transformed */var o={{toString:function(){{return __rt.coercionResult({MEMBER_V});}},valueOf:function(){{return __rt.coercionResult(1);}},toJSON:function(){{return __rt.coercionResult(x);}}}};__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("toString")}}).value=function(){{return __rt.coercionResult("a");}};"#
        )
    );
    let src = "var o = { toString() { function inner() { return 1 } return inner() } };";
    assert!(run(src).contains(r#"toString:function toString(){function inner(){return 1;}return __rt.coercionResult(__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>inner),arguments:()=>[]}).value);}"#), "{}", run(src));
    let src = "class A { [Symbol.toPrimitive](h) { return h } toString() { return 's' } }";
    assert_eq!(count(&run(src)), 2, "{}", run(src));
}

/// Without lowering, the shapes of the source stay.
#[test]
fn unlowered() {
    let o = opts(Lowering::None, false);
    let out = |src: &str| transform(src, &o).unwrap().code;
    assert_eq!(
        out("var o = { toJSON: () => x, valueOf: () => { if (a) return 1; return; } };"),
        "/* taintflow:transformed */var o={toJSON:()=>__rt.coercionResult(x),valueOf:()=>{if(__rt.Flow.of(a).release())return __rt.coercionResult(1);return;}};"
    );
}

/// Which functions are coercion methods.
#[test]
fn keys_and_positions() {
    let yes = [
        "var o = { toString() { return 1 } }",
        "var o = { valueOf: function () { return 1 } }",
        "var o = { toJSON: () => 1 }",
        "var o = { 'toString': function () { return 1 } }",
        "var o = { ['valueOf']() { return 1 } }",
        "var o = { [Symbol.toPrimitive](h) { return 1 } }",
        "var o = { toString: (function () { return 1 }) }",
        "var o = { async toString() { return 1 } }",
        "var o = { *toString() { return 1 } }",
        "class A { toString() { return 1 } }",
        "class A { static toString() { return 1 } }",
        "class A { ['toJSON']() { return 1 } }",
        "class A { toString = () => 1 }",
        "class A { static valueOf = function () { return 1 } }",
        "class A { [Symbol.toPrimitive] = () => 1 }",
        "o.toString = function () { return 1 }",
        "o['valueOf'] = () => 1",
        "o[Symbol.toPrimitive] = function () { return 1 }",
        "a.b.toJSON = () => 1",
        "(o.toString) = () => 1",
        "class B extends A { m() { super.toString = () => 1 } }",
    ];
    for src in yes {
        assert_eq!(count(&run(src)), 1, "{src}: {}", run(src));
    }
    let no = [
        "var o = { get toString() { return 1 } }",
        "var o = { set toString(v) { return } }",
        "var o = { toString }",
        "var o = { tostring() { return 1 } }",
        "var o = { [toString]() { return 1 } }",
        "var o = { [`toString`]() { return 1 } }",
        "var o = { [Symbol.iterator]() { return 1 } }",
        "var o = { [Symbol['toPrimitive']]() { return 1 } }",
        "var o = { toString: f }",
        "var o = { toString: class { m() { return 1 } } }",
        "class A { get toString() { return 1 } }",
        "class A { #toString() { return 1 } }",
        "class A { constructor() { return {} } }",
        "o.toString += function () { return 1 }",
        "o.toString ||= function () { return 1 }",
        "o.toString = f",
        "toString = function () { return 1 }",
        "o.x = function toString() { return 1 }",
        "function toString() { return 1 }",
    ];
    for src in no {
        assert_eq!(count(&run(src)), 0, "{src}: {}", run(src));
    }
}

/// Only the returns of the method's own body; nested coercion methods have
/// their own.
#[test]
fn own_returns_only() {
    let src = "var o = { toString() { var f = function () { return 1 }; var g = () => 2; class C { m() { return 3 } } \
               for (;;) { try { return 4 } catch (e) { switch (e) { case 1: return 5 } } } \
               return { valueOf() { return 6 } } } }";
    let out = run(src);
    // 4, 5, the object literal, and 6 of its own `valueOf`.
    assert_eq!(count(&out), 4, "{out}");
    for n in ["coercionResult(4)", "coercionResult(5)", "coercionResult({valueOf:", "coercionResult(6)"] {
        assert!(out.contains(n), "{n}: {out}");
    }
    // `return;` stays as it is.
    assert!(run("var o = { toString() { return } }").contains("toString(){return;}"));
}

/// The generated calls are not instrumented, their arguments are; also
/// without `runtimeName` (where other `taintflow.x` members are).
#[test]
fn calls_not_instrumented() {
    let out = run("var o = { toString() { return a.b } }");
    assert!(out.contains(r#"return __rt.coercionResult(__rt.intercept({type:"MemberExpression""#), "{out}");
    let mut o = Options::new(SourceType::Script, "u.js");
    o.coercion_methods = true;
    let out = transform("var o = { toJSON: () => x }; taintflow.y;", &o).unwrap().code;
    assert!(out.contains("return taintflow.coercionResult(x);"), "{out}");
    assert!(out.contains(r#"object:()=>new taintflow.Identifier(()=>taintflow),property:()=>new taintflow.RValue("y")"#), "{out}");
}

/// Already transformed: nothing is rewritten.
#[test]
fn already_transformed() {
    let src = "/* taintflow:transformed */var o = { toString() { return 1 } };";
    assert_eq!(count(&run(src)), 0);
}

/// Without the option the output is that of the previous version.
#[test]
fn off_by_default() {
    assert!(!Options::default().coercion_methods);
    let src = "var o = { toString() { return this.v }, toJSON: () => x }; o.valueOf = function () { return 1 };";
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let off = transform(src, &o).unwrap();
    assert_eq!(count(&off.code), 0);
    o.coercion_methods = true;
    let on = transform(src, &o).unwrap();
    assert_eq!(count(&on.code), 3);
}

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"coercion-methods"));
}

/// With source markers: the markers stay where they are, and the marker of
/// an arrow with an expression body goes inside the call, before the
/// original expression.
#[test]
fn with_source_markers() {
    let src = "var o = { toString() { return this.v }, valueOf: function () { return 1 }, toJSON: () => x, a: () => (y = 1), b: () => (p, q) };";
    let both = transform(src, &opts(Lowering::Es5, true)).unwrap().code;
    assert!(both.contains("toString(){/*tf:ID:10:38*/return __rt.coercionResult("), "{both}");
    assert!(both.contains("valueOf(){/*tf:ID:49:73*/return __rt.coercionResult(1);}"), "{both}");
    assert!(both.contains("toJSON(){return __rt.coercionResult(/*tf:ID:83:90*/x);}"), "{both}");
    // Not a coercion method: before the return (an assignment).
    assert!(both.contains("a(){/*tf:ID:95:108*/return y=1;}"), "{both}");
    // The same markers as without the option.
    let mut o = opts(Lowering::Es5, true);
    o.coercion_methods = false;
    let markers_only = transform(src, &o).unwrap().code;
    assert_eq!(marker_list(&both), marker_list(&markers_only));
    // Unlowered.
    let out = transform("var o = { toJSON: () => x }", &opts(Lowering::None, true)).unwrap().code;
    assert_eq!(out, "/* taintflow:transformed */var o={toJSON:()=>__rt.coercionResult(/*tf:ID:18:25*/x)};");
    // An assignment inside the call needs no parentheses.
    let out = transform("var o = { toJSON: () => (y = 1) }", &opts(Lowering::Es5, true)).unwrap().code;
    assert!(out.contains("return __rt.coercionResult(/*tf:ID:18:31*/"), "{out}");
}

fn marker_list(code: &str) -> Vec<&str> {
    let mut v: Vec<&str> = code.match_indices("/*tf:").map(|(i, _)| &code[i..i + code[i..].find("*/").unwrap()]).collect();
    v.sort();
    v
}
