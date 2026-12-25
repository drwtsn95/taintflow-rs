//! `Options::for_in` through the whole pipeline (ES5 lowering and none).

use taintflow::{transform, Lowering, Options, SourceType, FEATURES};

fn opts(source_type: SourceType, for_in: bool, lowering: Lowering) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.for_in = for_in;
    o.lowering = lowering;
    o
}

fn run_with(src: &str, o: &Options) -> String {
    transform(src, o).unwrap_or_else(|e| panic!("{src}: {e}")).code
}

fn run(src: &str) -> String {
    run_with(src, &opts(SourceType::Script, true, Lowering::Es5))
}

const M: &str = "/* taintflow:transformed */";
const CALL_F_K: &str = r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>k)]}).value;"#;

/// The spec vector, byte-exact with ES5 lowering and without.
#[test]
fn spec_vector() {
    let want = format!("{M}{{const _tfForInObject=o;for(const _tfForInKey in __rt.forInObject(_tfForInObject)){{var k=__rt.forInKey(_tfForInObject,_tfForInKey);{{{CALL_F_K}}}}}}}");
    assert_eq!(run("for (var k in o) f(k);"), want);
    assert_eq!(run_with("for (var k in o) f(k);", &opts(SourceType::Script, true, Lowering::None)), want);
}

/// The other spec cases through ES5 lowering: the label stays on the loop
/// (`const k` lowered to `var k`), the member head and the pattern head are
/// assigned the key (directly or through the destructuring temporary).
#[test]
fn spec_cases_es5() {
    assert_eq!(
        run("lbl: for (const k in o) { continue lbl }"),
        format!("{M}{{const _tfForInObject=o;lbl:for(const _tfForInKey in __rt.forInObject(_tfForInObject)){{var k=__rt.forInKey(_tfForInObject,_tfForInKey);{{continue lbl;}}}}}}")
    );
    for src in ["for (x.y in o);", "for (let [a, b] in o) g(a)"] {
        let out = run(src);
        assert_eq!(out.matches("__rt.forInObject(").count(), 1, "{out}");
        assert_eq!(out.matches("__rt.forInKey(").count(), 1, "{out}");
        assert!(out.contains(r#"const _tfForInObject=o;"#), "{out}");
    }
    let out = run("for (x.y in o);");
    assert!(out.contains(r#"property:()=>new __rt.RValue("y")}).value="#), "{out}");
}

#[test]
fn off_is_v1() {
    for src in ["for (var k in o) f(k);", "lbl: for (const k in o) { continue lbl }", "for (x.y in o);", "function* g(o) { for (var k in o) yield k }"] {
        for lowering in [Lowering::Es5, Lowering::None] {
            let out = run_with(src, &opts(SourceType::Script, false, lowering));
            assert!(!out.contains("forIn"), "{out}");
            let mut v1 = Options::new(SourceType::Script, "u.js");
            v1.runtime_name = Some("__rt".into());
            v1.lowering = lowering;
            assert_eq!(transform(src, &v1).unwrap().code, out);
        }
    }
    assert!(!Options::default().for_in);
}

/// The only post-ES5 syntax added is the two `const` temporaries per loop;
/// they are block scoped (inside the block, never top-level statements).
#[test]
fn es5_output_has_only_the_temporaries_as_const() {
    let src = "for (var a in o) for (let b in a) f(b); lbl: for (c in p) { continue lbl } function h(q) { for (var d in q); }";
    let out = run(src);
    assert_eq!(out.matches("const ").count(), 8, "{out}");
    assert_eq!(out.matches("{const _tfForInObject").count(), 4, "{out}");
    assert_eq!(out.matches("for(const _tfForInKey").count(), 4, "{out}");
    assert!(!out.contains("let "), "{out}");
}

/// Generators and async functions are lowered before the taint pass: a loop
/// with a suspension in its body becomes a key collection loop
/// `for (_tmp in obj) keys.push(_tmp)`, which is rewritten (the keys come from
/// the unwrapped object and are tainted), a loop without one stays a loop.
#[test]
fn generators_and_async() {
    for src in [
        "function* g(o) { for (var k in o) { yield k } }",
        "async function h(o) { for (const k in o) await k }",
        "function* g(o) { for (var k in o) f(k); yield 1 }",
        "async function h(o) { l: for (let k in await o) { if (await k) continue l; } }",
    ] {
        let out = run(src);
        assert_eq!(out.matches("__rt.forInObject(").count(), 1, "{src}: {out}");
        assert_eq!(out.matches(" in __rt.forInObject(").count(), 1, "{src}: {out}");
        assert!(!out.contains("function*") && !out.contains("async "), "{src}: {out}");
    }
}

/// A user binding with a temporary's name keeps it; the temporary gets the
/// next free name. Modules and strict scripts get the same shape.
#[test]
fn names_and_source_types() {
    let out = run("var _tfForInObject = 1; for (k in o);");
    assert!(out.contains("var _tfForInObject=1;{const _tfForInObject2=o;"), "{out}");
    let out = run_with("for (const k in o) f(k);", &opts(SourceType::Module, true, Lowering::Es5));
    assert!(out.starts_with(&format!("{M}{{const _tfForInObject=o;")), "{out}");
    let out = run("'use strict'; for (var k in o) f(k);");
    assert!(out.starts_with(&format!("{M}\"use strict\";{{const _tfForInObject=o;")), "{out}");
}

/// `for (var k = init in o)` (Annex B) parses in a function body as at the
/// top level, and is rewritten the same way there.
#[test]
fn annex_b_initializer_in_a_function_body() {
    let top = run("for (var k = g() in o) f(k);");
    let body = top.strip_prefix(M).unwrap();
    assert_eq!(run("function h() { for (var k = g() in o) f(k); }"), format!("{M}function h(){{{body}}}"));
    let out = run("var h = () => { l: for (var k = 1 in o); };");
    assert!(out.contains("{var k=1;const _tfForInObject=o;l:for(const _tfForInKey"), "{out}");
}

/// The generated `for` keeps the span of the loop: the map points at it.
#[test]
fn source_map_points_to_the_loop() {
    let mut o = opts(SourceType::Script, true, Lowering::None);
    o.source_map = true;
    let r = transform("x;\nfor (var k in o) f(k);", &o).unwrap();
    let map: serde_json::Value = serde_json::from_str(r.map.as_deref().unwrap()).unwrap();
    let col = r.code.find("for(const").unwrap() as u32;
    let segs = decode(map["mappings"].as_str().unwrap());
    assert!(segs.iter().any(|&(gl, gc, sl, sc)| (gl, gc, sl, sc) == (0, col, 1, 0)), "{segs:?} {col} {}", r.code);
}

#[test]
fn feature() {
    assert!(FEATURES.contains(&"for-in"));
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
