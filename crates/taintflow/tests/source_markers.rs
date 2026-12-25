//! `Options::source_markers` through the whole pipeline.

use taintflow::{transform, Error, Lowering, Options, SourceMarkers, SourceType, FEATURES};

fn opts(markers: bool, lowering: Lowering) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    o.lowering = lowering;
    if markers {
        o.source_markers = Some(SourceMarkers::new("ID"));
    }
    o
}

fn run(src: &str, lowering: Lowering) -> String {
    transform(src, &opts(true, lowering)).unwrap().code
}

/// `(start, end)` of every `/*tf:ID:<start>:<end>*/` of `code`, in order.
fn markers(code: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut rest = code;
    while let Some(i) = rest.find("/*tf:") {
        let tail = &rest[i + 5..];
        let end = tail.find("*/").expect("unterminated marker");
        let parts: Vec<&str> = tail[..end].split(':').collect();
        assert_eq!(parts.len(), 3, "{}", &tail[..end]);
        assert_eq!(parts[0], "ID");
        out.push((parts[1].parse().unwrap(), parts[2].parse().unwrap()));
        rest = &tail[end + 2..];
    }
    out
}

/// The texts of the markers (UTF-16 ranges of `src`), sorted.
fn texts(src: &str, code: &str) -> Vec<String> {
    let units: Vec<u16> = src.encode_utf16().collect();
    let mut t: Vec<String> = markers(code).into_iter().map(|(s, e)| String::from_utf16(&units[s..e]).unwrap()).collect();
    t.sort();
    t
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

#[test]
fn spec_vectors() {
    let src = "function f(a) { return a }\nvar g = (x) => x * 2;\nclass C { m() {} }\nclass D extends C { constructor() { super() } }\nvar o = { get p() { return 1 } };";
    let mut m = markers(&run(src, Lowering::Es5));
    m.sort();
    assert_eq!(m, [(0, 26), (35, 47), (49, 67), (59, 65), (68, 115), (126, 146)]);
    assert_eq!(
        texts(src, &run(src, Lowering::Es5)),
        sorted(&[
            "function f(a) { return a }",
            "(x) => x * 2",
            "class C { m() {} }",
            "m() {}",
            "class D extends C { constructor() { super() } }",
            "get p() { return 1 }"
        ])
    );

    let src = "function e() {}\nclass K {}\nvar h = () => {};";
    let mut m = markers(&run(src, Lowering::Es5));
    m.sort();
    assert_eq!(m, [(0, 15), (16, 26), (35, 43)]);
}

/// Placement: first in the body, the inner comment of an empty body, the
/// returned expression of an arrow with an expression body.
#[test]
fn placement() {
    let code = run("let b = () => a", Lowering::Es5);
    assert_eq!(code, "/* taintflow:transformed */var b=function b(){return /*tf:ID:8:15*/a;};");
    let code = run("function e() {} function f() { g() }", Lowering::Es5);
    assert!(code.contains("function e(){/*tf:ID:0:15*/}"), "{code}");
    assert!(code.contains("function f(){/*tf:ID:16:36*/__rt.intercept("), "{code}");
    // Statements that print no comment of their own: at the label, at the object.
    let code = run("function l() { a: for (;;) break a } function w(o) { with (o) x }", Lowering::None);
    assert!(code.contains("function l(){/*tf:ID:0:36*/a:for"), "{code}");
    assert!(code.contains("with(/*tf:ID:37:65*/o)"), "{code}");
    // Directives: before the first one.
    let code = run("function s() { 'use strict'; x() }", Lowering::Es5);
    assert!(code.contains(r#"function s(){/*tf:ID:0:34*/"use strict";"#), "{code}");
    // Without lowering the functions keep their form.
    let code = run("var h = (x) => x; var o = { m() {}, get p() { return 1 } };", Lowering::None);
    assert_eq!(code, "/* taintflow:transformed */var h=x=>/*tf:ID:8:16*/x;var o={m(){/*tf:ID:28:34*/},get p(){/*tf:ID:36:56*/return 1;}};");
}

/// Statements that lowering puts in front of the original ones (parameter
/// defaults, the class-call check, field initializers) come after the marker.
#[test]
fn marker_precedes_lowered_prologue() {
    let code = run("function dp(a = () => 1) { return a }", Lowering::Es5);
    assert!(code.contains("function dp(){/*tf:ID:0:37*/var a="), "{code}");
    let code = run("class A { x = () => 1; constructor() { go() } }", Lowering::Es5);
    let i = code.find("function A(){/*tf:ID:0:47*/").unwrap_or_else(|| panic!("{code}"));
    assert!(code[i..].find("/*tf:ID:14:21*/").is_some());
    // Async functions: the outer function, not the generator inside.
    let code = run("async function af(a) { await a }", Lowering::Es5);
    assert!(code.contains("function af(a){/*tf:ID:0:32*/"), "{code}");
}

/// Classes without a constructor get the default one; the marker is the
/// class's. An empty explicit constructor keeps its marker inside the
/// lowered constructor (not after it).
#[test]
fn constructors() {
    let src = "class K {} class E extends K {} class L { constructor(){} }";
    let code = run(src, Lowering::Es5);
    assert!(code.contains("function K(){/*tf:ID:0:10*/"), "{code}");
    assert!(code.contains("function E(){/*tf:ID:11:31*/"), "{code}");
    assert!(code.contains("function L(){/*tf:ID:32:59*/"), "{code}");
    assert_eq!(texts(src, &code), sorted(&["class K {}", "class E extends K {}", "class L { constructor(){} }"]));
    // Written out as `constructor() { void 0 }` / `constructor(...args) { super(...args) }`.
    let code = run("class K {} class E extends K {}", Lowering::None);
    assert!(code.contains(r#"class K{constructor(){/*tf:ID:0:10*/__rt.intercept({type:"UnaryExpression",operator:"void""#), "{code}");
    assert!(code.contains("class E extends K{constructor(...args){/*tf:ID:11:31*/super(...args);}}"), "{code}");
    // The empty explicit one stays empty.
    let code = run("class L { constructor(){} }", Lowering::None);
    assert_eq!(code, "/* taintflow:transformed */class L{constructor(){/*tf:ID:0:27*/}}");
}

/// Static methods: the text after `static` (what `toString` returns).
#[test]
fn static_methods() {
    let src = "class A { static /*c*/ m(){} static get x(){return 1} static async *g(){} static #p(){} static(){} }";
    assert!(texts(src, &run(src, Lowering::Es5)).iter().any(|t| t == "m(){}"));
    assert_eq!(
        texts(src, &run(src, Lowering::None)),
        sorted(&[src, "m(){}", "get x(){return 1}", "async *g(){}", "#p(){}", "static(){}"])
    );
}

/// Offsets are UTF-16 code units of the source as given: astral characters
/// count 2, U+FFFD 1, a leading BOM 1.
#[test]
fn utf16_offsets() {
    for (src, want) in [
        ("var s='😀'; function f(){}", (12, 26)),
        ("\u{feff}function f(){}", (1, 15)),
        ("var s='\u{fffd}'; function f(){}", (11, 25)),
        ("/*ü𝒳*/ var g = () => '𝒳';", (16, 26)),
    ] {
        assert_eq!(markers(&run(src, Lowering::Es5)), [want], "{src}");
    }
}

/// An already transformed program gets no new markers and keeps its own.
#[test]
fn already_transformed() {
    let src = "/* taintflow:transformed */var f=function(){/*tf:ID:8:32*/return a.b;}; var g=()=>1;";
    let code = run(src, Lowering::Es5);
    assert_eq!(code, "/* taintflow:transformed */var f=function f(){/*tf:ID:8:32*/return a.b;};var g=function g(){return 1;};");
    // Without the option no comment but the transformation marker.
    let code = transform(src, &opts(false, Lowering::Es5)).unwrap().code;
    assert!(!code.contains("/*tf:"), "{code}");
}

/// Markers change nothing else: without the markers the code is that of
/// a run without the option (classes without constructor aside), and the
/// source map maps the same generated code to the same places.
#[test]
fn nothing_else_changes() {
    let src = "function f(a, b = 2) { var x = a.b; return () => x + b }\nvar o = { m() { return this.p }, get q() { return 1 } };\n\
               async function* g() { for await (const v of w) yield v }\nlabel: for (;;) { break label }\n\
               var h = (x) => ({ x }); var k = x => (y => x + y);\n\
               var t = ([e, u]) => `${u}.${e}`; var s = (q) => q.r = 1; class F { constructor() { go() } m() {} }";
    for lowering in [Lowering::Es5, Lowering::None] {
        let plain = transform(src, &opts(false, lowering)).unwrap();
        let marked = transform(src, &opts(true, lowering)).unwrap();
        assert_eq!(markers(&marked.code).len(), 12);
        assert_eq!(strip(&marked.code), plain.code);
        assert_eq!(map_without_markers(&marked.code, marked.map.as_deref().unwrap()), segments(&plain.code, plain.map.as_deref().unwrap()));
    }
}

fn strip(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while let Some(i) = rest.find("/*tf:") {
        out.push_str(&rest[..i]);
        rest = &rest[i + rest[i..].find("*/").unwrap() + 2..];
    }
    out.push_str(rest);
    out
}

/// The mappings of a single-line `code` as (generated column, source line,
/// source column), generated columns counted in `code` with the markers
/// taken out.
fn map_without_markers(code: &str, map: &str) -> Vec<(usize, i64, i64)> {
    // Column in `code` → column without the markers before it.
    let mut shift = vec![0usize; code.len() + 1];
    let mut removed = 0;
    let mut i = 0;
    while i < code.len() {
        if code[i..].starts_with("/*tf:") {
            let len = code[i..].find("*/").unwrap() + 2;
            for s in &mut shift[i..i + len] {
                *s = removed;
            }
            removed += len;
            i += len;
        } else {
            shift[i] = removed;
            i += 1;
        }
    }
    shift[code.len()] = removed;
    segments(code, map).into_iter().map(|(c, l, sc)| (c - shift[c], l, sc)).collect()
}

/// Decoded mappings of the first line: (generated column, source line, source column).
fn segments(code: &str, map: &str) -> Vec<(usize, i64, i64)> {
    assert!(!code.contains('\n'));
    let v: serde_json::Value = serde_json::from_str(map).unwrap();
    let line = v["mappings"].as_str().unwrap().split(';').next().unwrap().to_string();
    let mut out = vec![];
    let (mut col, mut sl, mut sc) = (0i64, 0i64, 0i64);
    for seg in line.split(',').filter(|s| !s.is_empty()) {
        let f = vlq(seg);
        col += f[0];
        if f.len() >= 4 {
            sl += f[2];
            sc += f[3];
            out.push((col as usize, sl, sc));
        }
    }
    out
}

fn vlq(s: &str) -> Vec<i64> {
    const B64: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = vec![];
    let (mut v, mut shift) = (0i64, 0);
    for c in s.chars() {
        let d = B64.find(c).unwrap() as i64;
        v |= (d & 31) << shift;
        if d & 32 != 0 {
            shift += 5;
        } else {
            out.push(if v & 1 == 1 { -(v >> 1) } else { v >> 1 });
            v = 0;
            shift = 0;
        }
    }
    out
}

#[test]
fn script_id_is_checked() {
    for id in ["", "a:b", "a*/b", "a b", "é", &"x".repeat(65)] {
        let mut o = opts(false, Lowering::Es5);
        o.source_markers = Some(SourceMarkers::new(id));
        match transform("f()", &o) {
            Err(Error::Transform(m)) => assert!(m.contains("scriptId"), "{m}"),
            r => panic!("{id:?}: {r:?}"),
        }
    }
    for id in ["0123456789abcdef", "A-z_9", &"x".repeat(64)] {
        let mut o = opts(false, Lowering::Es5);
        o.source_markers = Some(SourceMarkers::new(id));
        assert!(transform("function f(){}", &o).unwrap().code.contains(&format!("/*tf:{id}:0:14*/")));
    }
}

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"source-markers"));
}

/// Modules too; every kind of function.
#[test]
fn every_function_kind() {
    let src = "export default class { #m() {} static { (function () {})() } }\nexport const a = async () => 1, b = function* () {};\n\
               var o = { async *[k]() {}, set s(v) {}, f: function named() {} };";
    let mut o = opts(true, Lowering::Es5);
    o.source_type = SourceType::Module;
    let code = transform(src, &o).unwrap().code;
    assert_eq!(
        texts(src, &code),
        sorted(&[
            "class { #m() {} static { (function () {})() } }",
            "#m() {}",
            "function () {}",
            "async () => 1",
            "function* () {}",
            "async *[k]() {}",
            "set s(v) {}",
            "function named() {}"
        ])
    );
}
