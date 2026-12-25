//! `TaintConfig::for_in` on code that is not lowered (the assignments pass
//! runs first, as in the pipeline). Expected strings are those of the
//! reference pipeline with the same options (`refTaintOnly`), up to the
//! printer (`;` before `}`).

use taintflow_transform::test_util::{taint_module_str_with, taint_str, taint_str_with};
use taintflow_transform::TaintConfig;

fn for_in(name: Option<&str>) -> TaintConfig {
    let mut c = match name {
        Some(n) => TaintConfig::with_runtime_name(n).expect("valid name"),
        None => TaintConfig::default(),
    };
    c.for_in = true;
    c
}

const M: &str = "/* taintflow:transformed */";

fn strip(out: String) -> String {
    out.strip_prefix(M).unwrap_or_else(|| panic!("no marker: {out}")).to_string()
}

fn run(src: &str) -> String {
    strip(taint_str_with(src, &for_in(Some("__rt"))))
}

/// `{const _tfForInObject=RIGHT;LABELSfor(const _tfForInKey in …){LEFT;BODY}}`
/// with the first pair of names.
fn shape(right: &str, labels: &str, left: &str, body: &str) -> String {
    format!(
        "{{const _tfForInObject={right};{labels}for(const _tfForInKey in __rt.forInObject(_tfForInObject)){{{left};{{{body}}}}}}}"
    )
}

const KEY: &str = "__rt.forInKey(_tfForInObject,_tfForInKey)";

#[test]
fn spec_vectors() {
    assert_eq!(
        run("for (var k in o) f(k);"),
        r#"{const _tfForInObject=o;for(const _tfForInKey in __rt.forInObject(_tfForInObject)){var k=__rt.forInKey(_tfForInObject,_tfForInKey);{__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>k)]}).value;}}}"#
    );
    assert_eq!(run("lbl: for (const k in o) { continue lbl }"), shape("o", "lbl:", &format!("const k={KEY}"), "continue lbl;"));
    assert_eq!(
        run("for (x.y in o);"),
        shape(
            "o",
            "",
            &format!(r#"__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>x),property:()=>new __rt.RValue("y")}}).value={KEY}"#),
            ""
        )
    );
    assert_eq!(
        run("for (let [a, b] in o) g(a)"),
        shape(
            "o",
            "",
            &format!("let[a,b]={KEY}"),
            r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>g),arguments:()=>[new __rt.Identifier(()=>a)]}).value;"#
        )
    );
}

#[test]
fn off_by_default() {
    assert!(!TaintConfig::default().for_in);
    assert!(!TaintConfig::with_runtime_name("__rt").unwrap().for_in);
    let src = "for (var k in o) f(k); lbl: for (x.y in o) continue lbl;";
    assert_eq!(taint_str_with(src, &TaintConfig::default()), taint_str(src));
    assert!(!taint_str_with(src, &TaintConfig::with_runtime_name("__rt").unwrap()).contains("forIn"));
}

#[test]
fn default_runtime_name() {
    assert_eq!(
        strip(taint_str_with("for (k in o);", &for_in(None))),
        "{const _tfForInObject=o;for(const _tfForInKey in taintflow.forInObject(_tfForInObject)){k=taintflow.forInKey(_tfForInObject,_tfForInKey);{}}}"
    );
}

/// Every label stays on the loop; the block wraps the outermost one, so
/// `continue` and `break` of any of them stay valid.
#[test]
fn labels() {
    assert_eq!(
        run("a: b: for (k in o) { if (k) continue a; break b }"),
        shape("o", "a:b:", &format!("k={KEY}"), "if(__rt.Flow.of(k).release())continue a;break b;")
    );
    assert_eq!(
        run("x: for (k in o) y: for (j in p) continue x;"),
        format!(
            // The inner loop is a block already: the outer body as it is.
            "{{const _tfForInObject2=o;x:for(const _tfForInKey2 in __rt.forInObject(_tfForInObject2)){{k=__rt.forInKey(_tfForInObject2,_tfForInKey2);{}}}}}",
            shape("p", "y:", &format!("j={KEY}"), "continue x;")
        )
    );
    // A label on a block around the loop is not the loop's.
    assert_eq!(run("l: { for (k in o) break l; }"), format!("l:{{{}}}", shape("o", "", &format!("k={KEY}"), "break l;")));
}

#[test]
fn heads() {
    for (src, left) in [
        ("for (var k in o);", format!("var k={KEY}")),
        ("for (let k in o);", format!("let k={KEY}")),
        ("for (const k in o);", format!("const k={KEY}")),
        ("for (k in o);", format!("k={KEY}")),
        ("for ((k) in o);", format!("k={KEY}")),
        ("for (var {a, b: [c]} in o);", format!("var{{a,b:[c]}}={KEY}")),
        ("for ([a, b = f] in o);", format!("[a,b=f]={KEY}")),
        ("for ({length: n} in o);", format!("({{length:n}}={KEY})")),
        // Not the global `location` without assignLocation.
        ("for (location in o);", format!("location={KEY}")),
    ] {
        assert_eq!(run(src), shape("o", "", &left, ""), "{src}");
    }
    // Member targets are intercepted like any assignment target, also in
    // patterns; defaults in patterns are instrumented.
    assert_eq!(
        run("for ({a: o.p = f()} in q);"),
        shape(
            "q",
            "",
            &format!(
                r#"({{a:__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("p")}}).value=__rt.intercept({{type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[]}}).value}}={KEY})"#
            ),
            ""
        )
    );
    assert_eq!(
        run("for (a[i] in o);"),
        shape(
            "o",
            "",
            &format!(r#"__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.Identifier(()=>i)}}).value={KEY}"#),
            ""
        )
    );
}

/// `for (var k = init in o)` (Annex B, sloppy scripts): `init` is evaluated
/// and assigned before `o`, as in the original.
#[test]
fn annex_b_initializer() {
    assert_eq!(
        run("for (var k = 1 in o) g(k);"),
        format!(
            "{{var k=1;{}",
            &shape(
                "o",
                "",
                &format!("var k={KEY}"),
                r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>g),arguments:()=>[new __rt.Identifier(()=>k)]}).value;"#
            )[1..]
        )
    );
}

#[test]
fn location_head_with_assign_location() {
    let mut c = for_in(Some("__rt"));
    c.assign_location = true;
    assert_eq!(
        strip(taint_str_with("for (location in o);", &c)),
        shape("o", "", &format!("__rt.assignLocation({KEY})"), "")
    );
    assert_eq!(
        strip(taint_str_with("function f() { var location; for (location in o); }", &c)),
        format!("function f(){{var location;{}}}", shape("o", "", &format!("location={KEY}"), ""))
    );
}

/// The body is a block of its own (`let k` of the head and of the body are
/// separate bindings); an empty body is an empty block.
#[test]
fn bodies() {
    assert_eq!(run("for (let k in o) { let k = 1 }"), shape("o", "", &format!("let k={KEY}"), "let k=1;"));
    assert_eq!(run("for (k in o) {}"), shape("o", "", &format!("k={KEY}"), ""));
    assert_eq!(run("for (k in o) var x = 1;"), shape("o", "", &format!("k={KEY}"), "var x=1;"));
    assert_eq!(
        run("if (c) for (k in o); else x;"),
        format!("if(__rt.Flow.of(c).release()){}else x;", shape("o", "", &format!("k={KEY}"), ""))
    );
    assert_eq!(
        run("switch (s) { case 1: l: for (k in o) break l; }"),
        format!("switch(__rt.Flow.of(s).release()){{case __rt.Flow.of(1).release():{}}}", shape("o", "l:", &format!("k={KEY}"), "break l;"))
    );
}

/// RIGHT and BODY are instrumented before the rewrite; nothing generated is.
#[test]
fn right_and_body_instrumented() {
    assert_eq!(
        run("for (k in a.b) c.d;"),
        shape(
            r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value"#,
            "",
            &format!("k={KEY}"),
            r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>c),property:()=>new __rt.RValue("d")}).value;"#
        )
    );
    // Without a runtime name there is no exemption for runtime members, but
    // the generated calls are not visited.
    let out = strip(taint_str_with("for (k in o);", &for_in(None)));
    assert!(!out.contains("intercept"), "{out}");
}

/// Fresh names: not used anywhere in the program (bindings, references,
/// the runtime name), numbered as Babel's `generateUid`; inner loops first
/// (the rewrite is on exit).
#[test]
fn fresh_names() {
    assert_eq!(
        run("var _tfForInObject, _tfForInKey2; for (k in o);"),
        format!(
            "var _tfForInObject,_tfForInKey2;{{const _tfForInObject2=o;for(const _tfForInKey in __rt.forInObject(_tfForInObject2)){{k=__rt.forInKey(_tfForInObject2,_tfForInKey);{{}}}}}}"
        )
    );
    let out = run("for (a in o) for (b in p); for (c in q);");
    for n in ["_tfForInObject=p", "_tfForInObject2=o", "_tfForInObject3=q", "_tfForInKey3 in"] {
        assert!(out.contains(n), "{n}: {out}");
    }
    let out = strip(taint_str_with("for (k in o);", &for_in(Some("_tfForInObject"))));
    assert!(out.starts_with("{const _tfForInObject2=o;for(const _tfForInKey in _tfForInObject.forInObject(_tfForInObject2))"), "{out}");
}

/// Unlowered generators, async functions and module top-level await: the
/// suspension stays where it was (RIGHT, BODY, a member head).
#[test]
fn suspending() {
    assert_eq!(
        run("function* g(o) { for (const k in yield o) yield k }"),
        format!("function*g(o){{{}}}", shape("yield o", "", &format!("const k={KEY}"), "yield k;"))
    );
    assert_eq!(
        run("async function h() { for ((await t).x in o); }"),
        format!(
            "async function h(){{{}}}",
            shape("o", "", &format!("(await t).x={KEY}"), "")
        )
    );
    assert_eq!(
        strip(taint_module_str_with("for (k in await o) f;", &for_in(Some("__rt")))),
        shape("await o", "", &format!("k={KEY}"), "f;")
    );
}

#[test]
fn strict_member_head() {
    let mut c = for_in(Some("__rt"));
    c.strict_descriptions = true;
    let out = strip(taint_module_str_with("for (o.p in q);", &c));
    assert!(out.contains(r#"property:()=>new __rt.RValue("p"),strict:true}).value=__rt.forInKey("#), "{out}");
}

/// RIGHT of a `let`/`const` head sees the head's bindings in their temporal
/// dead zone: a `let` of the names it mentions follows `$o`.
#[test]
fn tdz_of_lexical_heads() {
    assert_eq!(
        run("for (let k in k);"),
        format!("{{const _tfForInObject=k;let k;for(const _tfForInKey in __rt.forInObject(_tfForInObject)){{let k={KEY};{{}}}}}}")
    );
    let out = run("for (const [a, {b, c: [d = e]}, ...f] in g(a, d, x));");
    assert!(out.contains(".value;let a,d;for("), "{out}");
    // Names RIGHT does not mention, `var` heads: nothing added.
    assert_eq!(run("for (let k in o);"), shape("o", "", &format!("let k={KEY}"), ""));
    assert!(!run("for (var k in k);").contains("let "));
}
