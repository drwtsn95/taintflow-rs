//! `TaintConfig::strict_descriptions` on code that is not lowered: strictness
//! of the program the pass runs on. Expected strings are those of the
//! reference pipeline with the same options (`refTaintOnly`).

use taintflow_transform::test_util::{taint_module_str_with, taint_str, taint_str_with};
use taintflow_transform::TaintConfig;

fn strict(name: Option<&str>) -> TaintConfig {
    let mut c = match name {
        Some(n) => TaintConfig::with_runtime_name(n).expect("valid name"),
        None => TaintConfig::default(),
    };
    c.strict_descriptions = true;
    c
}

fn rt() -> TaintConfig {
    strict(Some("__rt"))
}

/// Number of descriptions with `strict:true` in the output of `src`.
fn count(src: &str) -> usize {
    taint_str_with(src, &rt()).matches(",strict:true}").count()
}

#[test]
fn spec_vector_script_directive() {
    assert_eq!(
        taint_str_with("'use strict'; a.b = 1; delete a.c;", &rt()),
        r#"/* taintflow:transformed */"use strict";__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;__rt.intercept({type:"UnaryExpression",operator:"delete",argument:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("c"),strict:true}),strict:true}).value;"#
    );
}

#[test]
fn spec_vector_module() {
    assert_eq!(
        taint_module_str_with("a.b = 1;", &rt()),
        r#"/* taintflow:transformed */__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;"#
    );
}

#[test]
fn spec_vector_function_directive() {
    assert_eq!(
        taint_str_with("function f() { 'use strict'; return a.b } g.h;", &rt()),
        r#"/* taintflow:transformed */function f(){"use strict";return __rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value;}__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>g),property:()=>new __rt.RValue("h")}).value;"#
    );
}

#[test]
fn off_by_default() {
    assert!(!TaintConfig::default().strict_descriptions);
    let src = "'use strict'; a.b = 1; delete a.c; function f() { 'use strict'; return a.b }";
    assert_eq!(taint_str_with(src, &TaintConfig::default()), taint_str(src));
    assert!(!taint_str(src).contains("strict:true"));
}

#[test]
fn only_the_property_is_added() {
    for src in [
        "'use strict'; a.b(c.d); new e.f(g[h]); delete i.j; typeof k.l; x = m.n ? o.p : q.r; s.t += 1;",
        "function f() { 'use strict'; for (var k in o.p) if (q.r) s.t++; return a.b || c[d] }",
    ] {
        let with = taint_str_with(src, &strict(None));
        assert!(with.contains(",strict:true}"), "{with}");
        assert_eq!(with.replace(",strict:true}", "}"), taint_str(src), "{src}");
    }
}

#[test]
fn sloppy_code_gets_nothing() {
    assert_eq!(count("a.b = 1; delete a.c; function f() { return a.b } var g = () => { c.d };"), 0);
}

#[test]
fn which_descriptions() {
    // Members everywhere (callee, assignment target, operand); of the unary
    // operators only `delete`.
    let out = taint_str_with("'use strict'; f.g(a.b); typeof c.d; void e.f; delete g[h]; i.j = 1;", &rt());
    assert_eq!(out.matches(r#"{type:"MemberExpression""#).count(), 6, "{out}");
    assert_eq!(out.matches(",strict:true}").count(), 7, "{out}");
    assert!(out.contains(r#"{type:"UnaryExpression",operator:"typeof",argument:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>c),property:()=>new __rt.RValue("d"),strict:true})}"#), "{out}");
    // Other descriptions never.
    let out = taint_str_with("'use strict'; f(a + b, c && d, new E());", &rt());
    assert!(!out.contains("strict:true"), "{out}");
}

#[test]
fn directive_prologue() {
    // After another directive: still the prologue.
    assert_eq!(count("'a'; 'use strict'; x.y"), 1);
    // Not in the prologue, not a plain string literal, or with an escape.
    assert_eq!(count("x.y; 'use strict'; z.w"), 0);
    assert_eq!(count("('use strict'); x.y"), 0);
    assert_eq!(count("'use\\x20strict'; x.y"), 0);
    assert_eq!(count("'use strict' + 1; x.y"), 0);
    assert_eq!(count("function f() { g(); 'use strict'; x.y }"), 0);
    // Double quotes.
    assert_eq!(count("\"use strict\"; x.y"), 1);
}

#[test]
fn functions_and_nesting() {
    // Nested functions and arrows inherit; an outer function does not.
    assert_eq!(count("function f() { a.b; function g() { 'use strict'; c.d; var h = function () { e.f }; var i = () => g.h } }"), 3);
    // Arrow with a block body and a directive.
    assert_eq!(count("var f = () => { 'use strict'; a.b }; c.d"), 1);
    // Methods, getters and setters of object literals: the body is strict, a
    // computed key is not.
    assert_eq!(
        count("var o = { [a.b]() { 'use strict'; c.d }, get [e.f]() { 'use strict'; return g.h }, set x(v) { 'use strict'; i.j = v } }"),
        3
    );
    let out = taint_str_with("var o = { [a.b]() { 'use strict'; c.d } }", &rt());
    assert!(out.contains(r#"property:()=>new __rt.RValue("b")}"#), "{out}");
    // A strict function's parameters (only simple ones can be) and name.
    assert_eq!(count("(function f(a) { 'use strict'; return a.b })(c.d)"), 1);
}

/// A member whose object is a strict function or class is outside it.
#[test]
fn members_of_strict_literals_are_not_strict() {
    assert_eq!(count("0, function () { 'use strict' }.name = 1;"), 0);
    assert_eq!(count("0, function () { 'use strict' }['name'] = 1;"), 0);
    assert_eq!(count("0, class {}.prototype = 1;"), 0);
    assert_eq!(count("x = class { static s = 1 }.s;"), 0);
    assert_eq!(count("delete function () { 'use strict' }.x;"), 0);
    let out = taint_str_with("!function () { 'use strict'; a.b }.call(this);", &rt());
    assert_eq!(out.matches(",strict:true}").count(), 1, "{out}");
    assert!(out.contains(r#"property:()=>new __rt.RValue("b"),strict:true}"#), "{out}");
    assert!(out.contains(r#"property:()=>new __rt.RValue("call")}"#), "{out}");
}

#[test]
fn classes_without_lowering() {
    // Everything inside a class is strict: heritage, computed keys, methods,
    // fields, static blocks.
    assert_eq!(
        count("class C extends a.b { [c.d]() { e.f } static x = g.h; y = i.j; static { k.l = 1 } } m.n"),
        6
    );
    assert_eq!(count("var D = class { m() { delete this.x } }"), 2);
}

#[test]
fn default_runtime_name() {
    let out = taint_str_with("'use strict'; a.b", &strict(None));
    assert_eq!(
        out,
        r#"/* taintflow:transformed */"use strict";taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>a),property:()=>new taintflow.RValue("b"),strict:true}).value;"#
    );
}
