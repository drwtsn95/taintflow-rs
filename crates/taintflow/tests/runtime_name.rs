//! `Options::runtime_name` through the whole pipeline.

use taintflow::{transform, Error, Lowering, Options, SourceType, FEATURES};

fn run(src: &str, name: Option<&str>, lowering: Lowering) -> Result<String, Error> {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = name.map(str::to_string);
    o.lowering = lowering;
    transform(src, &o).map(|out| out.code)
}

#[test]
fn spec_vector() {
    assert_eq!(
        run("a.b(c); taintflow.x;", Some("__rt"), Lowering::Es5).unwrap(),
        r#"/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}),arguments:()=>[new __rt.Identifier(()=>c)]}).value;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("x")}).value;"#
    );
}

/// Lowered code (helpers included) talks to the runtime under the new name only.
#[test]
fn lowered_code_uses_the_name() {
    let src = "class A extends B { m() { return [...this.x] } } for (const v of w) if (v) f(v);";
    let v1 = run(src, None, Lowering::Es5).unwrap();
    let out = run(src, Some("__rt"), Lowering::Es5).unwrap();
    let body = out.strip_prefix("/* taintflow:transformed */").unwrap();
    assert!(!body.contains("taintflow"), "{out}");
    assert!(body.contains("__rt.Flow.of("), "{out}");
    // The same code otherwise: only the runtime identifier differs.
    assert_eq!(body.replace("__rt.", "taintflow."), v1.strip_prefix("/* taintflow:transformed */").unwrap());
}

#[test]
fn explicit_default_name_skips_runtime_members() {
    let v1 = run("taintflow.x(a.b);", None, Lowering::Es5).unwrap();
    assert!(v1.contains(r#"object:()=>new taintflow.Identifier(()=>taintflow),property:()=>new taintflow.RValue("x")"#), "{v1}");
    let given = run("taintflow.x(a.b);", Some("taintflow"), Lowering::Es5).unwrap();
    assert_eq!(
        given,
        r#"/* taintflow:transformed */taintflow.x(taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>a),property:()=>new taintflow.RValue("b")}).value);"#
    );
}

#[test]
fn invalid_names_are_transform_errors() {
    for n in ["", "1x", "a-b", "class", "let", "await", "null", "arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"] {
        match run("a.b", Some(n), Lowering::Es5) {
            Err(Error::Transform(m)) => assert!(m.starts_with("invalid runtime name"), "{n:?}: {m}"),
            other => panic!("{n:?}: {other:?}"),
        }
    }
    // Checked before the source is parsed.
    assert!(matches!(run("a b", Some("1x"), Lowering::Es5), Err(Error::Transform(_))));
}

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"runtime-name"));
}
