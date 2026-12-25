//! `Options::dynamic_import` through the whole pipeline.

use taintflow::{transform, DynamicImport, Error, Lowering, Options, SourceMarkers, SourceType, FEATURES};

const URL: &str = "https://example.test/s.js";

fn opts(source_type: SourceType) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.dynamic_import = Some(DynamicImport::new("__dynImport", URL));
    o
}

fn script(src: &str) -> String {
    transform(src, &opts(SourceType::Script)).unwrap().code
}

fn module(src: &str) -> String {
    transform(src, &opts(SourceType::Module)).unwrap().code
}

/// The rewrite alone: an already transformed program is not instrumented
/// (the rewrite still runs).
fn rewritten(src: &str, source_type: SourceType) -> String {
    let code = transform(&format!("/* taintflow:transformed */{src}"), &opts(source_type)).unwrap().code;
    code.strip_prefix("/* taintflow:transformed */").unwrap().to_string()
}

#[test]
fn spec_vectors() {
    assert_eq!(
        script("import('./a.js').then(f); import(u, {with: {type: 'json'}});"),
        r#"/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>undefined),new __rt.RValue("https://example.test/s.js")]}),property:()=>new __rt.RValue("then")}),arguments:()=>[new __rt.Identifier(()=>f)]}).value;__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.Identifier(()=>u),new __rt.RValue({"with":{type:"json"}}),new __rt.RValue("https://example.test/s.js")]}).value;"#
    );
    // The module vectors also carry `strict:true` on the descriptions of a
    // module (`strictDescriptions`); without it they are the same without.
    // The module form passes the resolver itself (an intercepted member, not called).
    let resolver = r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(import.meta),property:()=>new __rt.RValue("resolve")})"#;
    assert_eq!(
        module("import('./a.js', o); export {};"),
        format!(r#"/* taintflow:transformed */__rt.intercept({{type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>o),{resolver}]}}).value;export{{}};"#)
    );
    assert_eq!(
        module("import('./a.js').then(f); export {};"),
        format!(r#"/* taintflow:transformed */__rt.intercept({{type:"CallExpression",callee:()=>__rt.intercept({{type:"MemberExpression",object:()=>__rt.intercept({{type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>undefined),{resolver}]}}),property:()=>new __rt.RValue("then")}}),arguments:()=>[new __rt.Identifier(()=>f)]}}).value;export{{}};"#)
    );
}

/// The second argument as written, or `undefined`; never `?? undefined`;
/// the third argument is the URL in a script, the resolver in a module.
#[test]
fn arguments() {
    let s = |src| rewritten(src, SourceType::Script);
    let m = |src| rewritten(src, SourceType::Module);
    assert_eq!(s("import(u)"), r#"__dynImport(u,undefined,"https://example.test/s.js");"#);
    assert_eq!(s("import(u, {with:o})"), r#"__dynImport(u,{"with":o},"https://example.test/s.js");"#);
    assert_eq!(s("import(u,)"), r#"__dynImport(u,undefined,"https://example.test/s.js");"#);
    assert_eq!(s("import(u, o,)"), r#"__dynImport(u,o,"https://example.test/s.js");"#);
    assert_eq!(s("import(a + b, void 0)"), r#"__dynImport(a+b,void 0,"https://example.test/s.js");"#);
    assert_eq!(m("import(u)"), "__dynImport(u,undefined,import.meta.resolve);");
    assert_eq!(m("import(u, o)"), "__dynImport(u,o,import.meta.resolve);");
    assert_eq!(m("import(`./${x}.js`)"), r#"__dynImport("./".concat(x,".js"),undefined,import.meta.resolve);"#);
    assert_eq!(m("import(import('a'))"), "__dynImport(__dynImport(\"a\",undefined,import.meta.resolve),undefined,import.meta.resolve);");
    // Nested, in every kind of function, in arguments of the rewritten call.
    assert_eq!(
        s("import(import('a'), import('b', c))"),
        r#"__dynImport(__dynImport("a",undefined,"https://example.test/s.js"),__dynImport("b",c,"https://example.test/s.js"),"https://example.test/s.js");"#
    );
    let code = s("async function f() { await import(a) } class K { m() { return import(b) } } var g = () => import(c);");
    assert_eq!(code.matches("__dynImport(").count(), 3, "{code}");
    assert!(!code.contains("import("), "{code}");
    for out in [script("import(u, o)"), module("import(u, o)"), s("import(u)"), m("import(u)")] {
        assert!(!out.contains("??"), "{out}");
    }
}

/// Phased imports and `import.meta` alone are left as they are.
#[test]
fn other_import_forms() {
    assert_eq!(rewritten("import.source(x); import.defer(y);", SourceType::Script), r#"import.source(x);import.defer(y);"#);
    assert_eq!(rewritten("import.meta.url; export {}", SourceType::Module), "import.meta.url;export{};");
}

/// The URL is a string literal whatever its characters.
#[test]
fn script_url_literal() {
    let mut o = opts(SourceType::Script);
    o.dynamic_import = Some(DynamicImport::new("__dynImport", "https://x.test/a\"b'\\c\u{2028}d é.js"));
    let code = transform("import(u)", &o).unwrap().code;
    // The output parses (transformed again: lowered again, nothing rewritten).
    let again = transform(&code, &o).unwrap().code;
    assert_eq!(again.matches("__dynImport").count(), 1, "{again}");
    assert!(code.contains(r#"new __rt.RValue("https://x.test/a\"b'\\c\u2028d \xe9.js")"#), "{code}");
}

#[test]
fn helper_name_is_checked() {
    for bad in ["", "1x", "a-b", "class", "let", "await", "eval", "arguments", "undefined", "NaN", "Infinity", "globalThis"] {
        let mut o = opts(SourceType::Script);
        o.dynamic_import = Some(DynamicImport::new(bad, URL));
        match transform("a", &o) {
            Err(Error::Transform(m)) => assert!(m.starts_with(&format!("invalid dynamic import helper {bad:?}: ")), "{m}"),
            other => panic!("{bad}: {other:?}"),
        }
    }
    for good in ["__dynImport", "$", "_", "dyn$1", "ünï"] {
        let mut o = opts(SourceType::Script);
        o.dynamic_import = Some(DynamicImport::new(good, URL));
        assert!(transform("import(a)", &o).unwrap().code.contains(&format!("new __rt.Identifier(()=>{good})")));
    }
}

/// Without the option: v1 (`import(…)` and its arguments untouched).
#[test]
fn off_by_default() {
    let src = "import('y', o).then(f); var g = () => import(z);";
    let mut o = opts(SourceType::Script);
    o.dynamic_import = None;
    let code = transform(src, &o).unwrap().code;
    assert!(code.contains(r#"new __rt.RValue(import("y",o))"#), "{code}");
    assert!(code.contains("return import(z);"), "{code}");
    // Code without `import(…)` is the same with and without the option.
    for (t, plain) in [
        (SourceType::Script, "var a = b.c(d); class K { m() { return this.x } }"),
        (SourceType::Module, "var a = b.c(d); class K { m() { return this.x } } export {};"),
    ] {
        let mut off = opts(t);
        off.dynamic_import = None;
        assert_eq!(transform(plain, &opts(t)).unwrap().code, transform(plain, &off).unwrap().code);
    }
    assert!(Options::new(SourceType::Script, "u.js").dynamic_import.is_none());
    assert!(FEATURES.contains(&"dynamic-import"));
    assert!(FEATURES.contains(&"dynamic-import-resolver"));
}

/// Without `runtimeName` the helper call is intercepted under `taintflow`.
#[test]
fn default_runtime_name() {
    let mut o = opts(SourceType::Script);
    o.runtime_name = None;
    let code = transform("import(u)", &o).unwrap().code;
    assert_eq!(
        code,
        r#"/* taintflow:transformed */taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>__dynImport),arguments:()=>[new taintflow.Identifier(()=>u),new taintflow.Identifier(()=>undefined),new taintflow.RValue("https://example.test/s.js")]}).value;"#
    );
}

/// Markers stay where they are (the call keeps the span of `import(…)`);
/// coercion methods see the rewritten call.
#[test]
fn with_markers_and_coercion() {
    let mut o = opts(SourceType::Script);
    o.source_markers = Some(SourceMarkers::new("ID"));
    o.coercion_methods = true;
    let src = "var g = () => import(a); var o = { toString: () => import(b) }; function f() { import(c) }";
    let code = transform(src, &o).unwrap().code;
    assert!(code.contains(r#"var g=function g(){return /*tf:ID:8:23*/__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport)"#), "{code}");
    assert!(code.contains(r#"return __rt.coercionResult(/*tf:ID:45:60*/__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.Identifier(()=>b)"#), "{code}");
    assert!(code.contains(r#"function f(){/*tf:ID:64:90*/__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport)"#), "{code}");
    // The same markers as without the option.
    let markers = |c: &str| c.match_indices("/*tf:").map(|(i, _)| c[i..i + c[i..].find("*/").unwrap()].to_string()).collect::<Vec<_>>();
    let mut off = o.clone();
    off.dynamic_import = None;
    assert_eq!(markers(&code), markers(&transform(src, &off).unwrap().code));
    // Unlowered.
    o.lowering = Lowering::None;
    let code = transform("var g = () => import(a);", &o).unwrap().code;
    assert!(code.starts_with(r#"/* taintflow:transformed */var g=()=>/*tf:ID:8:23*/__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport)"#), "{code}");
}

// ---- source map ----

/// Decoded `mappings` of line 1: (generated column, source line, source column).
fn mappings(map: &str) -> Vec<(i64, i64, i64)> {
    let v: serde_json::Value = serde_json::from_str(map).unwrap();
    let m = v["mappings"].as_str().unwrap();
    let line = m.split(';').next().unwrap();
    let (mut col, mut src_line, mut src_col) = (0i64, 0i64, 0i64);
    let mut out = vec![];
    for seg in line.split(',').filter(|s| !s.is_empty()) {
        let mut fields = vec![];
        let (mut value, mut shift) = (0i64, 0);
        for c in seg.bytes() {
            let d = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|&x| x == c).unwrap() as i64;
            value += (d & 31) << shift;
            if d & 32 != 0 {
                shift += 5;
            } else {
                fields.push(if value & 1 != 0 { -(value >> 1) } else { value >> 1 });
                value = 0;
                shift = 0;
            }
        }
        col += fields[0];
        if fields.len() >= 4 {
            src_line += fields[2];
            src_col += fields[3];
            out.push((col, src_line, src_col));
        }
    }
    out
}

/// The helper maps to `import`, the arguments to themselves; the generated
/// `undefined` and URL have no mapping of their own.
#[test]
fn source_map() {
    let src = "x;  import(spec)";
    let out = transform(src, &opts(SourceType::Script)).unwrap();
    let (code, map) = (out.code, out.map.unwrap());
    let m = mappings(&map);
    let at = |needle: &str| {
        let col = code.find(needle).unwrap_or_else(|| panic!("{needle} in {code}")) as i64 + needle.len() as i64;
        m.iter().rev().find(|(c, _, _)| *c <= col).map(|&(_, l, c)| (l, c)).unwrap()
    };
    assert_eq!(at("Identifier(()=>__dynImport").1, 4); // `import`
    assert_eq!(at("Identifier(()=>spec").1, 11);
    assert!(m.iter().all(|&(_, l, c)| l == 0 && (c as usize) <= src.len()), "{m:?}");
}

/// A spread argument is a parse error, as no or three arguments are (the
/// parser's message); the first in the source is reported.
#[test]
fn spread_argument_is_a_parse_error() {
    let want = |line, column| Error::Parse { message: "`import()` requires exactly one or two arguments".into(), line, column };
    for (src, line, column) in [
        ("import(...a)", 1, 0),
        ("x;\n  import(a, ...b)", 2, 2),
        ("f(import(...a), import(...b))", 1, 2),
        ("import(import(...a))", 1, 7),
        ("import(...import(...a))", 1, 0),
        ("var f = () => { import(...a) }", 1, 16),
    ] {
        assert_eq!(transform(src, &opts(SourceType::Script)).unwrap_err(), want(line, column), "{src}");
        assert_eq!(transform(src, &opts(SourceType::Module)).unwrap_err(), want(line, column), "{src}");
    }
    // The parser's own errors are the same.
    assert_eq!(transform("import()", &opts(SourceType::Script)).unwrap_err(), want(1, 0));
    assert_eq!(transform("import(a, b, c)", &opts(SourceType::Script)).unwrap_err(), want(1, 0));
    // Without the option: as v1.
    let mut o = opts(SourceType::Script);
    o.dynamic_import = None;
    assert!(transform("import(...a)", &o).unwrap().code.contains("import(...a)"));
}

/// The helper cannot be the runtime (by default `taintflow`).
#[test]
fn helper_is_not_the_runtime_name() {
    let err = |o: &Options| match transform("import(a)", o) {
        Err(Error::Transform(m)) => m,
        other => panic!("{other:?}"),
    };
    let mut o = opts(SourceType::Script);
    o.dynamic_import = Some(DynamicImport::new("__rt", URL));
    assert_eq!(err(&o), r#"invalid dynamic import helper "__rt": the runtime name"#);
    o.runtime_name = None;
    o.dynamic_import = Some(DynamicImport::new("taintflow", URL));
    assert_eq!(err(&o), r#"invalid dynamic import helper "taintflow": the runtime name"#);
    // `taintflow` is fine with another runtime name, `__rt` without one.
    o.runtime_name = Some("__rt".into());
    assert!(transform("import(a)", &o).is_ok());
    o.runtime_name = None;
    o.dynamic_import = Some(DynamicImport::new("__rt", URL));
    assert!(transform("import(a)", &o).is_ok());
}

/// `new import(x)` is a syntax error (an import call is not a
/// MemberExpression), with or without the option; `new import.meta` and
/// `new (import(x))` are not.
#[test]
fn new_import_is_a_parse_error() {
    let want = |line, column| Error::Parse { message: "Cannot use new with import(...).".into(), line, column };
    let mut off = opts(SourceType::Script);
    off.dynamic_import = None;
    for o in [opts(SourceType::Script), off] {
        for (src, line, column) in [
            ("new import(x)", 1, 4),
            ("new import(x)(y)", 1, 4),
            ("new import(x).y", 1, 4),
            ("new import(x)`t`", 1, 4),
            ("a;\nf(new  import('a', o))", 2, 7),
            ("new (new import(x))", 1, 9),
            ("function f() { return new import(x) }", 1, 26),
        ] {
            assert_eq!(transform(src, &o).unwrap_err(), want(line, column), "{src}");
        }
        for src in ["new (import(x))", "new (import(x).y)", "new a[import(x)]", "new f(import(x))", "new (import(x))(y)"] {
            assert!(transform(src, &o).is_ok(), "{src}");
        }
    }
    let mut m = opts(SourceType::Module);
    assert_eq!(transform("new import(x); export {}", &m).unwrap_err(), want(1, 4));
    for src in ["new import.meta; export {}", "new import.meta.resolve(x); export {}", "new import.meta.x(y); export {}"] {
        assert!(transform(src, &m).is_ok(), "{src}");
        m.dynamic_import = None;
        assert!(transform(src, &m).is_ok(), "{src}");
        m = opts(SourceType::Module);
    }
}
