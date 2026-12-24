//! `TaintConfig::runtime_name` / `skip_runtime_members`. Expected strings are
//! those of the reference pipeline with the same option (`harness/reference`,
//! `refTaintOnly`, script).

use taintflow_transform::test_util::{taint_module_str_with, taint_str, taint_str_with};
use taintflow_transform::{check_runtime_name, TaintConfig};

const M: &str = "/* taintflow:transformed */";

fn rt(name: &str) -> TaintConfig {
    TaintConfig::with_runtime_name(name).expect("valid name")
}

fn body(src: &str, name: &str) -> String {
    let out = taint_str_with(src, &rt(name));
    out.strip_prefix(M).unwrap_or_else(|| panic!("no marker in {out:?}")).to_string()
}

#[test]
fn spec_vector() {
    assert_eq!(
        taint_str_with("a.b(c); taintflow.x;", &rt("__rt")),
        r#"/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}),arguments:()=>[new __rt.Identifier(()=>c)]}).value;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("x")}).value;"#
    );
}

#[test]
fn default_is_v1() {
    let c = TaintConfig::default();
    assert_eq!(&*c.runtime_name, "taintflow");
    assert!(!c.skip_runtime_members);
    let src = "a.b(c); taintflow.x; taintflow.f(y); if (a) {}";
    assert_eq!(taint_str_with(src, &c), taint_str(src));
    // Without the option even `taintflow.x` is intercepted (v1).
    assert!(taint_str(src).contains(r#"object:()=>new taintflow.Identifier(()=>taintflow),property:()=>new taintflow.RValue("x")"#));
}

#[test]
fn user_taintflow_is_instrumented_under_another_name() {
    assert_eq!(
        body("taintflow.f(x); taintflow.intercept;", "__rt"),
        r#"__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("f")}),arguments:()=>[new __rt.Identifier(()=>x)]}).value;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("intercept")}).value;"#
    );
}

#[test]
fn release_uses_the_name() {
    assert_eq!(body("while (a) {}", "__rt"), "while(__rt.Flow.of(a).release()){}");
    assert_eq!(
        body("x = a ? b : c; if (d) {} for (;e;) {} do {} while (f); switch (g) { case h: }", "R"),
        "x=R.Flow.of(a).release()?b:c;if(R.Flow.of(d).release()){}for(;R.Flow.of(e).release();){}do{}while(R.Flow.of(f).release())switch(R.Flow.of(g).release()){case R.Flow.of(h).release():}"
    );
}

#[test]
fn runtime_members_are_not_intercepted() {
    assert_eq!(
        body("__rt.x; __rt[k]; __rt.p.q;", "__rt"),
        r#"__rt.x;__rt[k];__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(__rt.p),property:()=>new __rt.RValue("q")}).value;"#
    );
    assert_eq!(
        body("__rt.y(a.b); new __rt.Z(c.d);", "__rt"),
        r#"__rt.y(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value);new __rt.Z(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>c),property:()=>new __rt.RValue("d")}).value);"#
    );
    assert_eq!(
        body("x = __rt.x.y(z)", "__rt"),
        r#"x=__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(__rt.x),property:()=>new __rt.RValue("y")}),arguments:()=>[new __rt.Identifier(()=>z)]}).value;"#
    );
    // Assignment target; computed key still instrumented.
    assert_eq!(
        body("__rt.x = a.b; __rt[c.d] = 1;", "__rt"),
        r#"__rt.x=__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value;__rt[__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>c),property:()=>new __rt.RValue("d")}).value]=1;"#
    );
    // Parentheses do not matter; a tagged template of a member is a call.
    assert_eq!(body("(__rt).x; (__rt.f)(1);", "__rt"), "__rt.x;__rt.f(1);");
    assert_eq!(body("__rt.t`a`;", "__rt"), "__rt.t`a`;");
    // In a module, and with the default name given explicitly.
    assert_eq!(
        taint_module_str_with("taintflow.x(a);", &rt("taintflow")),
        "/* taintflow:transformed */taintflow.x(a);"
    );
}

#[test]
fn runtime_members_are_matched_by_name() {
    // Also where a binding of that name is in scope.
    assert_eq!(body("function f(__rt) { return __rt.x }", "__rt"), "function f(__rt){return __rt.x;}");
}

#[test]
fn compound_assignment_to_a_runtime_member() {
    // `__rt.n += 1` memoises the object (`_t = __rt`): no longer the bare
    // runtime identifier, so it is intercepted, as in the reference.
    let out = body("__rt.n += 1;", "__rt");
    assert!(out.starts_with(r#"var "#), "{out}");
    assert!(out.contains(r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue("#), "{out}");
    assert!(!out.contains("taintflow"), "{out}");
}

#[test]
fn valid_names() {
    for n in ["__rt", "$", "_", "rt1", "$rt$", "RT", "ünï", "a\u{200c}b", "taintflow", "int", "async", "of", "get", "window", "self", "Eval", "args"] {
        assert_eq!(check_runtime_name(n), Ok(()), "{n:?}");
    }
}

#[test]
fn invalid_names() {
    for n in ["", "1a", "a-b", "a b", "a.b", "\\u0061", " a", "a\n", "#a", "@a"] {
        let e = check_runtime_name(n).unwrap_err();
        assert!(e.ends_with("not an identifier"), "{n:?}: {e}");
        assert!(TaintConfig::with_runtime_name(n).is_err());
    }
    for n in [
        "class", "function", "var", "this", "null", "true", "false", "enum", "typeof", "let", "static", "yield", "await",
        "implements", "package", "super", "import", "export",
    ] {
        let e = check_runtime_name(n).unwrap_err();
        assert!(e.ends_with("a reserved word"), "{n:?}: {e}");
    }
    for n in ["arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"] {
        let e = check_runtime_name(n).unwrap_err();
        assert_eq!(e, format!("invalid runtime name {n:?}: a global that cannot hold the runtime"));
        assert!(TaintConfig::with_runtime_name(n).is_err());
    }
}
