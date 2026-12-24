//! `await`/`yield` never end up inside a generated arrow: the node that holds
//! one is left un-intercepted, await-free parts below it are instrumented.

use swc_core::common::{sync::Lrc, FileName, SourceMap};
use swc_core::ecma::ast::EsVersion;
use swc_core::ecma::parser::{parse_file_as_module, Syntax};
use taintflow_transform::test_util::{taint_module_str, taint_str};

fn assert_module_parses(code: &str) {
    let cm: Lrc<SourceMap> = Default::default();
    let fm = cm.new_source_file(Lrc::new(FileName::Anon), code.to_string());
    let mut errors = vec![];
    let r = parse_file_as_module(&fm, Syntax::Es(Default::default()), EsVersion::latest(), None, &mut errors);
    assert!(r.is_ok() && errors.is_empty(), "output does not parse as a module: {code}");
}

/// No `await`/`yield` inside a parameterless expression-bodied arrow (ours),
/// unless a nested function holds it.
fn assert_no_suspend_in_arrow(code: &str) {
    use swc_core::ecma::ast::{ArrowExpr, AwaitExpr, Function, YieldExpr};
    use swc_core::ecma::visit::{Visit, VisitWith};
    struct V { depth: usize, bad: bool }
    impl Visit for V {
        fn visit_arrow_expr(&mut self, a: &ArrowExpr) {
            let ours = a.params.is_empty() && a.body.is_expr() && !a.is_async;
            let old = self.depth;
            self.depth = if ours { old + 1 } else { 0 };
            a.visit_children_with(self);
            self.depth = old;
        }
        fn visit_function(&mut self, f: &Function) {
            let old = std::mem::replace(&mut self.depth, 0);
            f.visit_children_with(self);
            self.depth = old;
        }
        fn visit_await_expr(&mut self, e: &AwaitExpr) {
            self.bad |= self.depth > 0;
            e.visit_children_with(self);
        }
        fn visit_yield_expr(&mut self, e: &YieldExpr) {
            self.bad |= self.depth > 0;
            e.visit_children_with(self);
        }
    }
    let cm: Lrc<SourceMap> = Default::default();
    let fm = cm.new_source_file(Lrc::new(FileName::Anon), code.to_string());
    let m = parse_file_as_module(&fm, Syntax::Es(Default::default()), EsVersion::latest(), None, &mut vec![])
        .unwrap_or_else(|_| panic!("does not parse: {code}"));
    let mut v = V { depth: 0, bad: false };
    m.visit_with(&mut v);
    assert!(!v.bad, "await/yield inside a generated arrow: {code}");
}

fn member(obj: &str, prop: &str) -> String {
    format!(r#"taintflow.intercept({{type:"MemberExpression",object:()=>new taintflow.Identifier(()=>{obj}),property:()=>new taintflow.RValue("{prop}")}})"#)
}

#[test]
fn tla_binary_keeps_await_plain() {
    let c = taint_module_str("x = a.b + await f(c.d)");
    assert_module_parses(&c);
    assert_no_suspend_in_arrow(&c);
    assert!(c.contains(&format!("{}.value+await", member("a", "b"))), "{c}");
    assert!(c.contains(&format!("arguments:()=>[{}]", member("c", "d"))), "{c}");
    assert!(c.contains(r#"await taintflow.intercept({type:"CallExpression""#), "{c}");
    assert!(!c.contains(r#"type:"BinaryExpression""#), "{c}");
}

#[test]
fn tla_member_and_call_chains() {
    for src in [
        "const config = (await import(u)).default; g(config.x)",
        "(await f()).p = q.r",
        "h(await g(), k.l)",
        "new (await load())(m.n)",
        "x = !(await y)",
        "if (await ready(o.p)) s.t()",
        "x = (await a) ? b.c : d.e",
        "for (const v of await list()) w(v)",
        "y = [await a, b.c]; z = {k: await a, l: m.n}",
        "x = async () => (await a).b; y = (await c).d",
    ] {
        let c = taint_module_str(src);
        assert_module_parses(&c);
        assert_no_suspend_in_arrow(&c);
    }
}

#[test]
fn await_in_nested_async_function_does_not_suspend_outer() {
    // The outer call is instrumented: the await is inside its own (async) function.
    let c = taint_module_str("o.f(async function () { return await p.q; })");
    assert!(c.starts_with(r#"/* taintflow:transformed */taintflow.intercept({type:"CallExpression""#), "{c}");
    assert_module_parses(&c);
}

#[test]
fn unlowered_async_and_generator_bodies() {
    // With lowering off, `await`/`yield` in function bodies follow the same rule.
    let c = taint_str("async function f(){ return a.b + await g(c.d); } function* h(){ x = y.z + (yield w.v); }");
    assert_no_suspend_in_arrow(&c);
    assert!(c.contains(&member("c", "d")) && c.contains(&member("y", "z")) && c.contains(&member("w", "v")), "{c}");
}

#[test]
fn await_free_module_unchanged() {
    assert_eq!(taint_module_str("x = a.b"), format!("/* taintflow:transformed */x={}.value;", member("a", "b")));
}

// A call that is not intercepted (its arguments suspend) keeps a plain member
// callee, so `this` is still the receiver; object/computed property are still
// instrumented.
#[test]
fn suspended_call_keeps_receiver() {
    let c = taint_module_str("o.m(await x)");
    assert_eq!(c, "/* taintflow:transformed */o.m(await x);");

    let c = taint_module_str("o[k.j](await x)");
    assert_eq!(c, format!("/* taintflow:transformed */o[{}.value](await x);", member("k", "j")));

    let c = taint_module_str("(o.m)(await x, a.b)");
    assert!(c.starts_with("/* taintflow:transformed */o.m(await x,"), "{c}");
    assert!(c.contains(&member("a", "b")), "{c}");

    let c = taint_module_str("o.m`${await x}`");
    assert_eq!(c, "/* taintflow:transformed */o.m`${await x}`;");
    assert_no_suspend_in_arrow(&c);
}

#[test]
fn unsuspended_call_still_intercepts_member_callee() {
    let c = taint_module_str("o.m(x)");
    assert!(c.contains(&format!("callee:()=>{}", member("o", "m"))), "{c}");
    // Tagged templates (lowering off) keep Babel's behaviour: the tag is intercepted.
    let c = taint_str("o.m`a`");
    assert!(c.contains(&format!("{}.value`a`", member("o", "m"))), "{c}");
}

// A non-member callee that is intercepted (it does not suspend) while the call
// is not (its arguments do) is called through `(0, …)`: `this` must not be
// the interception (`(o.m || 0)(await x)` calls `o.m` with `this` undefined).
#[test]
fn suspended_call_with_intercepted_callee_drops_this() {
    let c = taint_module_str("(o.m || 0)(await x)");
    assert!(c.starts_with(r#"/* taintflow:transformed */(0,taintflow.intercept({type:"LogicalExpression""#), "{c}");
    assert!(c.ends_with(".value)(await x);"), "{c}");
    assert_module_parses(&c);
    assert_no_suspend_in_arrow(&c);

    let c = taint_module_str("f()(await x)");
    assert!(c.starts_with(r#"/* taintflow:transformed */(0,taintflow.intercept({type:"CallExpression""#), "{c}");
    assert!(c.ends_with(".value)(await x);"), "{c}");

    let c = taint_module_str("(o.m || 0)`${await x}`");
    assert!(c.starts_with(r#"/* taintflow:transformed */(0,taintflow.intercept({type:"LogicalExpression""#), "{c}");
    assert!(c.ends_with(".value)`${await x}`;"), "{c}");
    assert_no_suspend_in_arrow(&c);

    // Plain identifiers and already-sequenced callees are left as they are.
    assert_eq!(taint_module_str("f(await x)"), "/* taintflow:transformed */f(await x);");
    let c = taint_module_str("(0, o.m)(await x)");
    assert!(c.starts_with(&format!("/* taintflow:transformed */(0,{}.value)(await x)", member("o", "m"))), "{c}");
}
