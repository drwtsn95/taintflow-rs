//! `Options::strict_descriptions` through the whole pipeline: strictness is
//! that of the source, carried through ES5 lowering.

use taintflow::{transform, Lowering, Options, SourceType, FEATURES};

fn run_as(src: &str, source_type: SourceType, strict: bool) -> String {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.strict_descriptions = strict;
    transform(src, &o).unwrap_or_else(|e| panic!("{src}: {e}")).code
}

fn run(src: &str) -> String {
    run_as(src, SourceType::Script, true)
}

/// The description of the member `<obj>.<prop>` of the source, as printed.
fn member(obj: &str, prop: &str, strict: bool) -> String {
    let s = if strict { ",strict:true" } else { "" };
    format!(r#"{{type:"MemberExpression",object:()=>new __rt.Identifier(()=>{obj}),property:()=>new __rt.RValue("{prop}"){s}}})"#)
}

#[test]
fn spec_vectors() {
    assert_eq!(
        run("'use strict'; a.b = 1; delete a.c;"),
        r#"/* taintflow:transformed */"use strict";__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;__rt.intercept({type:"UnaryExpression",operator:"delete",argument:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("c"),strict:true}),strict:true}).value;"#
    );
    assert_eq!(
        run_as("a.b = 1;", SourceType::Module, true),
        r#"/* taintflow:transformed */__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;"#
    );
    assert_eq!(
        run("function f() { 'use strict'; return a.b } g.h;"),
        r#"/* taintflow:transformed */function f(){"use strict";return __rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value;}__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>g),property:()=>new __rt.RValue("h")}).value;"#
    );
}

/// With the option, the output differs from the output without it only by
/// the added properties; without it nothing is added.
#[test]
fn only_the_property_is_added() {
    for (src, st) in [
        ("class A extends B { m() { return [...this.x] } } for (const v of w) if (v) f(v);", SourceType::Script),
        ("export class A { static x = a.b; #p = 1; m() { delete this.y; return this.#p } }", SourceType::Module),
        ("async function f() { 'use strict'; for await (const x of y) z.w = x }", SourceType::Script),
        ("var o = { get x() { 'use strict'; return a?.b }, ...c }; let { d, ...e } = o;", SourceType::Script),
    ] {
        let with = run_as(src, st, true);
        let without = run_as(src, st, false);
        assert!(with.contains(",strict:true}"), "{with}");
        assert!(!without.contains("strict:true"), "{without}");
        assert_eq!(with.replace(",strict:true}", "}"), without, "{src}");
    }
}

/// The class parts that lowering moves out of the strict wrapper function
/// (heritage, computed keys, static fields, static blocks) stay strict, as
/// they are in the original.
#[test]
fn lowered_class_in_a_sloppy_script() {
    let out = run("class C extends a.b { m() { a.c = 1 } static x = a.d; [a.e]() {} static { a.f = 1 } } g.h");
    for p in ["b", "c", "d", "e", "f"] {
        assert!(out.contains(&member("a", p, true)), "a.{p}: {out}");
    }
    assert!(out.contains(&member("g", "h", false)), "{out}");
    // Instance fields and constructors too.
    let out = run("class K { y = a.b; constructor() { a.c = 1 } }");
    assert!(out.contains(&member("a", "b", true)) && out.contains(&member("a", "c", true)), "{out}");
}

/// Helpers are program-level code: strict only in a strict program.
#[test]
fn helpers_follow_the_program() {
    let src = "class C { m() { a.b = 1 } }";
    let sloppy = run(src);
    let helpers = &sloppy[..sloppy.find("var C=").expect("class")];
    assert!(helpers.contains("function _class_call_check(") && !helpers.contains("strict:true"), "{sloppy}");
    let strict = run(&format!("'use strict'; {src}"));
    let helpers = &strict[..strict.find("var C=").expect("class")];
    assert!(helpers.contains(",strict:true}"), "{strict}");
    let module = run_as(src, SourceType::Module, true);
    let helpers = &module[..module.find("var C=").expect("class")];
    assert!(helpers.contains(",strict:true}"), "{module}");
}

/// Lowering drops the directive of a generator body (state machine): the
/// body and the code generated in its place stay strict.
#[test]
fn generator_body_with_a_directive() {
    let out = run("function* g() { 'use strict'; yield a.b } c.d");
    assert!(out.contains(&member("a", "b", true)), "{out}");
    assert!(out.contains(&member("_state", "label", true)), "{out}");
    assert!(out.contains(&member("c", "d", false)), "{out}");
    let sloppy = run("function* g() { yield a.b }");
    assert!(!sloppy.contains("strict:true"), "{sloppy}");
    let out = run("async function f() { 'use strict'; await a.b }");
    assert!(out.contains(&member("a", "b", true)), "{out}");
}

/// A member whose object is a strict function or class is outside it.
#[test]
fn members_of_strict_literals_are_not_strict() {
    for src in [
        "0, function () { 'use strict' }.name = 1;",
        "0, function () { 'use strict' }['name'] = 1;",
        "0, class {}.prototype = 1;",
        "var x = class { static s = 1 }.s;",
    ] {
        let out = run(src);
        assert!(!out.contains("strict:true"), "{src}: {out}");
    }
    let out = run("!function () { 'use strict'; a.b }.call(this);");
    assert!(out.contains(&member("a", "b", true)), "{out}");
    assert!(out.contains(r#"property:()=>new __rt.RValue("call")}"#), "{out}");
}

#[test]
fn arrows_inherit_after_lowering() {
    let out = run("function f() { 'use strict'; return () => a.b } var g = () => { 'use strict'; c.d }; e.f");
    assert!(out.contains(&member("a", "b", true)), "{out}");
    assert!(out.contains(&member("c", "d", true)), "{out}");
    assert!(out.contains(&member("e", "f", false)), "{out}");
}

#[test]
fn without_lowering() {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.strict_descriptions = true;
    o.lowering = Lowering::None;
    let out = transform("function f() { 'use strict'; return a.b } g.h", &o).unwrap().code;
    assert_eq!(out.matches(",strict:true}").count(), 1, "{out}");
}

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"strict-descriptions"));
}

/// `strict:true` count of the output, with or without source markers.
fn strict_count(src: &str, markers: bool, lowering: Lowering) -> usize {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    o.strict_descriptions = true;
    o.lowering = lowering;
    if markers {
        o.source_markers = Some(taintflow::SourceMarkers::new("S"));
    }
    let code = transform(src, &o).unwrap_or_else(|e| panic!("{src}: {e}")).code;
    code.matches("strict:true").count()
}

/// Source markers retag the spans of functions, bodies and first statements
/// with positions below the source; the code generated from them keeps the
/// strictness of its place.
#[test]
fn source_markers_keep_strictness() {
    let repro = r#"try{"use strict"; class g { m(){ let {d:e} = h.get(); return e } } }catch(x){}"#;
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    o.strict_descriptions = true;
    o.source_markers = Some(taintflow::SourceMarkers::new("S"));
    let code = transform(repro, &o).unwrap().code;
    assert!(code.contains(r#"property:()=>new __rt.RValue("d"),strict:true"#), "{code}");

    let samples = [
        repro,
        "'use strict'; class A extends B { constructor(x = a.b) { super(x.c); } static s = q.r; get v() { return this.w.x } }",
        "class A { m(a = b.c, {d} = e.f) { return a.g + d.h } static { z.y = 1 } }",
        "function* g(a) { 'use strict'; var x = b.c; var y = yield a.d; return x.e }",
        "function* g(a = b.c) { var x = yield a.d; return x.e } class K { *m() { yield p.q } }",
        "var o = { m(x) { 'use strict'; return x.c }, n(y = d.e) { return y.f } }; (function () { 'use strict'; return (z = w.v) => z.u })();",
        "async function f() { 'use strict'; for (const {a} of b.c) await a.d } class C { async m({e} = f.g) { await e.h } }",
    ];
    // A strict generator is lowered to a state machine whose function and
    // switch take the span of the original body: all five descriptions stay
    // strict (four of them before the fix).
    let gen = "function* g(a) { 'use strict'; var x = b.c; var y = yield a.d; return x.e }";
    assert_eq!(strict_count(gen, false, Lowering::Es5), 5);
    assert_eq!(strict_count(gen, true, Lowering::Es5), 5);

    for lowering in [Lowering::Es5, Lowering::None] {
        for src in samples {
            assert_eq!(strict_count(src, true, lowering), strict_count(src, false, lowering), "{lowering:?}: {src}");
        }
    }
}
