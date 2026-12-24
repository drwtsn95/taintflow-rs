//! `TaintConfig::direct_eval` on code that is not lowered. Expected strings
//! are those of the reference pipeline with the same options (`refTaintOnly`),
//! up to the printer (`;` before `}`, parentheses around `yield`).

use taintflow_transform::test_util::{taint_module_str_with, taint_str, taint_str_with};
use taintflow_transform::TaintConfig;

fn direct_eval(name: Option<&str>) -> TaintConfig {
    let mut c = match name {
        Some(n) => TaintConfig::with_runtime_name(n).expect("valid name"),
        None => TaintConfig::default(),
    };
    c.direct_eval = true;
    c
}

fn rt() -> TaintConfig {
    direct_eval(Some("__rt"))
}

fn run(src: &str) -> String {
    let out = taint_str_with(src, &rt());
    out.strip_prefix("/* taintflow:transformed */").unwrap_or_else(|| panic!("no marker: {out}")).to_string()
}

const M: &str = "/* taintflow:transformed */";

#[test]
fn spec_vector() {
    assert_eq!(
        taint_str_with("eval(a, b); eval(); function f(eval) { eval(x) } (0, eval)(y);", &rt()),
        r#"/* taintflow:transformed */eval(__rt.prepareEval(a,b));eval();function f(eval){__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>x)]}).value;}__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue((0,eval)),arguments:()=>[new __rt.Identifier(()=>y)]}).value;"#
    );
}

#[test]
fn off_by_default() {
    assert!(!TaintConfig::default().direct_eval);
    let src = "eval(a, b); eval(); (eval)(x);";
    assert_eq!(taint_str_with(src, &TaintConfig::default()), taint_str(src));
    let mut named = TaintConfig::with_runtime_name("__rt").unwrap();
    assert!(!named.direct_eval);
    assert!(!taint_str_with(src, &named).contains("prepareEval"));
    named.direct_eval = true;
    assert!(taint_str_with(src, &named).contains("prepareEval"));
}

#[test]
fn default_runtime_name() {
    assert_eq!(taint_str_with("eval(s)", &direct_eval(None)), format!("{M}eval(taintflow.prepareEval(s));"));
}

/// A parenthesised callee is still a direct eval (ECMAScript: the reference
/// `eval` is kept through the parentheses).
#[test]
fn parenthesised_callee_is_direct() {
    assert_eq!(run("(eval)(s); ((eval))(s);"), "eval(__rt.prepareEval(s));eval(__rt.prepareEval(s));");
}

/// The arguments are instrumented as everywhere else, but not quoted: they
/// are the arguments of `prepareEval`.
#[test]
fn arguments_are_instrumented() {
    assert_eq!(
        run("eval(a.b, f(c));"),
        r#"eval(__rt.prepareEval(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value,__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>c)]}).value));"#
    );
    assert_eq!(run("eval(eval(s));"), "eval(__rt.prepareEval(eval(__rt.prepareEval(s))));");
    assert_eq!(run("x = eval('1') + 1;").matches("eval(__rt.prepareEval(\"1\"))").count(), 1);
}

/// Spread arguments (only without lowering; ES5 lowering turns
/// `eval(...a)` into an ordinary `eval.apply(…)`) are passed on as they are.
#[test]
fn spread_arguments() {
    assert_eq!(run("eval(...a); eval(s, ...a);"), "eval(__rt.prepareEval(...a));eval(__rt.prepareEval(s,...a));");
}

/// Any binding of `eval` makes it an ordinary call.
#[test]
fn bound_eval_is_an_ordinary_call() {
    let ordinary = r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>s)]}).value"#;
    for src in [
        "function f(eval) { return eval(s) }",
        "function f() { var eval = g; return eval(s) }",
        "try {} catch (eval) { eval(s) }",
        "var eval = g; eval(s);",
        "function eval() {} eval(s);",
        "function f() { eval(s); function eval() {} }",
        "var f = function eval() { eval(s) };",
    ] {
        let out = run(src);
        assert!(out.contains(ordinary), "{src}: {out}");
        assert!(!out.contains("prepareEval"), "{src}: {out}");
    }
    // A binding elsewhere does not count.
    assert_eq!(run("function f(eval) {} eval(s);").matches("eval(__rt.prepareEval(s))").count(), 1);
}

/// Calls that are not direct evals: through a sequence, optional, a member
/// named `eval`, `new`.
#[test]
fn other_calls_of_eval_are_ordinary() {
    for src in ["(0, eval)(s)", "o.eval(s)", "o[\"eval\"](s)", "window.eval(s)", "new eval(s)", "eval?.(s)", "(eval?.(s))"] {
        assert!(!run(src).contains("prepareEval"), "{src}: {}", run(src));
    }
    assert_eq!(
        run("new eval(s)"),
        r#"__rt.intercept({type:"NewExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>s)]}).value;"#
    );
    // An optional call is left as it is (optional chains are lowered before
    // this pass); its argument is instrumented.
    assert_eq!(
        run("eval?.(a.b)"),
        r#"eval?.(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value);"#
    );
}

/// An `await`/`yield` in the arguments does not stop the rewrite (no arrow
/// is generated); the rest still follows the suspension rules.
#[test]
fn suspending_arguments() {
    assert_eq!(run("async function f() { return eval(await s) }"), "async function f(){return eval(__rt.prepareEval(await s));}");
    assert_eq!(run("function* g() { eval(yield) }"), "function*g(){eval(__rt.prepareEval((yield)));}");
    assert_eq!(
        taint_module_str_with("eval(await s, a.b);", &rt()),
        format!(
            r#"{M}eval(__rt.prepareEvalStrict(await s,__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}}).value));"#
        )
    );
}

/// The direct eval as a callee, in conditions, with the runtime exemption.
#[test]
fn in_context() {
    assert_eq!(
        run("eval(s)(t);"),
        r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue(eval(__rt.prepareEval(s))),arguments:()=>[new __rt.Identifier(()=>t)]}).value;"#
    );
    assert_eq!(run("if (eval(s)) {}"), "if(__rt.Flow.of(eval(__rt.prepareEval(s))).release()){}");
    assert_eq!(run("eval(__rt.x);"), "eval(__rt.prepareEval(__rt.x));");
}

/// In strict code the runtime function is `prepareEvalStrict`; strictness
/// is that of `strict_descriptions`, also when that option is off.
#[test]
fn strict_code_calls_prepare_eval_strict() {
    assert_eq!(run("'use strict'; eval(s);"), r#""use strict";eval(__rt.prepareEvalStrict(s));"#);
    assert_eq!(
        run("function f() { 'use strict'; return eval(s) } eval(t);"),
        r#"function f(){"use strict";return eval(__rt.prepareEvalStrict(s));}eval(__rt.prepareEval(t));"#
    );
    assert_eq!(run("class A { m() { return eval(s) } } eval(t);"), "class A{m(){return eval(__rt.prepareEvalStrict(s));}}eval(__rt.prepareEval(t));");
    assert_eq!(run("eval(s);"), "eval(__rt.prepareEval(s));");
    assert_eq!(taint_module_str_with("eval(s);", &rt()), format!("{M}eval(__rt.prepareEvalStrict(s));"));
    // Only the call is affected: no `strict` in descriptions without that option.
    assert_eq!(
        run("'use strict'; eval(a.b);"),
        r#""use strict";eval(__rt.prepareEvalStrict(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value));"#
    );
    let mut both = rt();
    both.strict_descriptions = true;
    assert_eq!(
        taint_str_with("'use strict'; eval(a.b);", &both),
        format!(
            r#"{M}"use strict";eval(__rt.prepareEvalStrict(__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}}).value));"#
        )
    );
}

/// `strict_context`: the whole script is strict code, without a directive.
#[test]
fn strict_context() {
    let mut c = rt();
    c.strict_context = true;
    assert_eq!(taint_str_with("eval(s); function f() { eval(t) }", &c), format!("{M}eval(__rt.prepareEvalStrict(s));function f(){{eval(__rt.prepareEvalStrict(t));}}"));
    c.strict_descriptions = true;
    assert_eq!(
        taint_str_with("a.b = 1;", &c),
        format!(r#"{M}__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}}).value=1;"#)
    );
    // Alone it changes nothing.
    let mut alone = TaintConfig::with_runtime_name("__rt").unwrap();
    alone.strict_context = true;
    let src = "a.b = 1; eval(s); delete a.c;";
    assert_eq!(taint_str_with(src, &alone), taint_str_with(src, &TaintConfig::with_runtime_name("__rt").unwrap()));
    assert!(!TaintConfig::default().strict_context);
}
