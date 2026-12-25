//! `Options::direct_eval` through the whole pipeline (ES5 lowering).

use taintflow::{transform, Lowering, Options, SourceType, FEATURES};

fn opts(source_type: SourceType, direct_eval: bool) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.direct_eval = direct_eval;
    o
}

fn run_with(src: &str, o: &Options) -> String {
    transform(src, o).unwrap_or_else(|e| panic!("{src}: {e}")).code
}

fn run(src: &str) -> String {
    run_with(src, &opts(SourceType::Script, true))
}

#[test]
fn spec_vector() {
    assert_eq!(
        run("eval(a, b); eval(); function f(eval) { eval(x) } (0, eval)(y);"),
        r#"/* taintflow:transformed */eval(__rt.prepareEval(a,b));eval();function f(eval){__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>x)]}).value;}__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue((0,eval)),arguments:()=>[new __rt.Identifier(()=>y)]}).value;"#
    );
    // The behaviour vector's function: the eval stays direct.
    assert_eq!(
        run("function g() { var z = 1; return eval(\"z\") }"),
        r#"/* taintflow:transformed */function g(){var z=1;return eval(__rt.prepareEval("z"));}"#
    );
}

#[test]
fn off_is_v1() {
    let src = "eval(a, b); eval(); (eval)(s); function g() { var z = 1; return eval(\"z\") }";
    let out = run_with(src, &opts(SourceType::Script, false));
    assert!(!out.contains("prepareEval"), "{out}");
    let mut v1 = Options::new(SourceType::Script, "u.js");
    v1.runtime_name = Some("__rt".into());
    assert_eq!(transform(src, &v1).unwrap().code, out);
}

/// Direct evals inside code that lowering rewrites stay direct. The forms
/// that lowering turns into ordinary calls are intercepted as such, as in
/// the reference: `eval?.(x)` (an indirect eval anyway) calls a temporary,
/// a spread becomes `eval.apply(…)`, and so does a call with `await` or
/// `yield` in its arguments in the generator state machine (Babel's calls a
/// temporary holding `eval`).
#[test]
fn through_lowering() {
    for src in [
        "class A { m() { return eval(s) } }",
        "var f = () => eval(s);",
        "async function f() { await t; return eval(s) }",
        "function* g() { yield eval(s) }",
        "const f = (a = eval(s)) => a;",
        "for (const k of o) eval(k);",
        "eval(`${s}`);",
        "(eval)(s);",
    ] {
        let out = run(src);
        assert_eq!(out.matches("eval(__rt.prepareEval").count(), 1, "{src}: {out}");
        assert!(!out.contains("Identifier(()=>eval)"), "{src}: {out}");
    }
    for src in [
        "eval?.(s);",
        "eval(...a);",
        "eval(s, ...a);",
        "(0, eval)(s);",
        "o.eval(s);",
        "async function f() { return eval(await s) }",
        "function* g() { eval(yield) }",
    ] {
        let out = run(src);
        assert!(!out.contains("prepareEval"), "{src}: {out}");
    }
    let module = run_with("eval(s); export {};", &opts(SourceType::Module, true));
    assert!(module.contains("eval(__rt.prepareEvalStrict(s))"), "{module}");
}

/// Strictness of the source survives lowering: a class method (moved into
/// the class wrapper), a strict function, a module; `strict_context`.
#[test]
fn strict_code_through_lowering() {
    let out = run("class A { m() { return eval(s) } static k = eval(t) } eval(u);");
    assert_eq!(out.matches("eval(__rt.prepareEvalStrict(").count(), 2, "{out}");
    assert_eq!(out.matches("eval(__rt.prepareEval(").count(), 1, "{out}");
    assert!(out.contains("eval(__rt.prepareEval(u))"), "{out}");
    let out = run("var f = () => { 'use strict'; return eval(s) }; eval(t);");
    assert!(out.contains("eval(__rt.prepareEvalStrict(s))") && out.contains("eval(__rt.prepareEval(t))"), "{out}");
    let mut o = opts(SourceType::Script, true);
    o.strict_context = true;
    let out = run_with("eval(s); function f() { return eval(t) }", &o);
    assert_eq!(out.matches("prepareEvalStrict").count(), 2, "{out}");
    assert!(!out.contains("use strict"), "{out}");
}

/// Bindings that a direct eval can see keep their names when lowering adds
/// a binding of the same name in their function (the generated one is
/// renamed, as in Babel); without a direct eval, or without the option,
/// nothing changes.
#[test]
fn eval_scopes_keep_user_names() {
    let cases = [
        ("var o = { m() { var _this = 5; var g = () => this; return eval('_this') } };", "var _this=5;"),
        ("function f() { var _loop = 1; for (let i = 0; i < 1; i++) setTimeout(() => i); return eval('_loop') }", "var _loop=1;"),
        ("function f() { var _class_call_check = 7; class A {} return eval('_class_call_check') }", "var _class_call_check=7;"),
        ("function f() { var _this = 1; return () => { this.x; return eval('_this') } }", "var _this=1;"),
    ];
    for (src, kept) in cases {
        let out = run(src);
        assert!(out.contains(kept), "{src}: {out}");
        // Off: the v1 renaming.
        assert!(!run_with(src, &opts(SourceType::Script, false)).contains(kept), "{src}");
    }
    // Function names given by lowering keep the user's name (`name` of the function).
    let out = run("function f() { var g = () => 1; class A {} return eval('g.name + A.name') }");
    assert!(out.contains("var g=function g()") && out.contains("function A()"), "{out}");
    // No direct eval: the same output as without the option, up to the eval rewrite.
    let src = "var o = { m() { var _this = 5; var g = () => this; return (0, eval)('_this') } };";
    assert_eq!(run(src), run_with(src, &opts(SourceType::Script, false)));
}

/// Both the `eval(` call and the `prepareEval(` call map to the original
/// `eval(` position.
#[test]
fn source_map_points_to_the_eval_call() {
    let o = transform("var u;\n  x = eval(s, t);\n", &opts(SourceType::Script, true)).unwrap();
    let map: serde_json::Value = serde_json::from_str(o.map.as_deref().unwrap()).unwrap();
    let segs = decode(map["mappings"].as_str().unwrap());
    let at = |needle: &str| {
        let col = o.code.find(needle).unwrap_or_else(|| panic!("{needle} in {}", o.code)) as u32;
        segs.iter()
            .find(|s| s.0 == 0 && s.1 == col)
            .map(|s| (s.2 + 1, s.3))
            .unwrap_or_else(|| panic!("no mapping at {col}: {} {map}", o.code))
    };
    assert_eq!(at("eval(__rt.prepareEval("), (2, 6), "{}", o.code);
    assert_eq!(at("__rt.prepareEval("), (2, 6), "{}", o.code);
}

#[test]
fn no_lowering() {
    let mut o = opts(SourceType::Script, true);
    o.lowering = Lowering::None;
    assert_eq!(run_with("eval(...a);", &o), "/* taintflow:transformed */eval(__rt.prepareEval(...a));");
}

#[test]
fn feature() {
    assert!(FEATURES.contains(&"direct-eval"));
    assert!(FEATURES.contains(&"direct-eval-strict"));
}

/// Decoded mapping: (gen_line, gen_col, src_line, src_col), all 0-based.
fn decode(mappings: &str) -> Vec<(u32, u32, u32, u32)> {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = vec![];
    let (mut sl, mut sc, mut src) = (0i64, 0i64, 0i64);
    for (gl, line) in mappings.split(';').enumerate() {
        let mut gc = 0i64;
        for seg in line.split(',').filter(|s| !s.is_empty()) {
            let mut vals = vec![];
            let (mut v, mut shift) = (0i64, 0);
            for ch in seg.bytes() {
                let d = B64.iter().position(|&b| b == ch).unwrap() as i64;
                v += (d & 31) << shift;
                if d & 32 != 0 {
                    shift += 5;
                } else {
                    vals.push(if v & 1 == 1 { -(v >> 1) } else { v >> 1 });
                    v = 0;
                    shift = 0;
                }
            }
            gc += vals[0];
            if vals.len() >= 4 {
                src += vals[1];
                sl += vals[2];
                sc += vals[3];
                let _ = src;
                out.push((gl as u32, gc as u32, sl as u32, sc as u32));
            }
        }
    }
    out
}

