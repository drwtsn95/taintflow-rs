use taintflow::{transform, Error, Lowering, Options, Output, SourceType};

fn opts(source_type: SourceType, lowering: Lowering, wrap: bool) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.lowering = lowering;
    o.wrap_try_catch = wrap;
    o
}
fn es5(src: &str) -> Output {
    transform(src, &opts(SourceType::Script, Lowering::Es5, false)).expect("transform")
}
fn es5m(src: &str) -> Output {
    transform(src, &opts(SourceType::Module, Lowering::Es5, false)).expect("transform")
}
fn with_try(src: &str) -> Output {
    transform(src, &opts(SourceType::Script, Lowering::Es5, true)).expect("transform")
}
fn es5_err(src: &str) -> Error {
    match transform(src, &opts(SourceType::Script, Lowering::Es5, false)) {
        Ok(o) => panic!("expected an error, got {:?}", o.code),
        Err(e) => e,
    }
}

/// `code` with the contents of string literals blanked out, so that helper
/// messages ("Cannot call a class as a function") are not mistaken for syntax.
fn without_strings(code: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(_) if c == '\\' => {
                chars.next();
            }
            Some(q) if c == q => {
                quote = None;
                out.push(c);
            }
            Some(_) => {}
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out
}

/// `bad` occurs in `code` as a token: word tokens must not be part of a
/// longer identifier (helper names such as `_async_to_generator` are fine).
fn has_token(code: &str, bad: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let word = bad.trim_end().chars().all(ident);
    code.match_indices(bad).any(|(i, _)| {
        if !word {
            return true;
        }
        let before = code[..i].chars().next_back().is_some_and(ident);
        let after = code[i + bad.trim_end().len()..].chars().next().is_some_and(ident);
        !before && !after
    })
}

#[test]
fn lowers_es2015_plus() {
    // No post-ES5 construct except the interception arrows.
    let o = es5("class A extends B{m(){return `${x}`}};let [a,...r]=y;const f=async()=>{await g?.h};function*k(){yield 1}");
    let code = without_strings(&o.code);
    for bad in ["class ", "let ", "const ", "`", "...", "async", "await", "?.", "function*", "yield"] {
        assert!(!has_token(&code, bad), "{bad} in {}", o.code);
    }
}

#[test]
fn helpers_are_instrumented() {
    // The classCallCheck helper went through interception.
    let o = es5("class A{}");
    assert!(!o.code.contains("instanceof "), "{}", o.code);
    assert!(o.code.contains(r#"operator:"instanceof""#), "{}", o.code);
}

#[test]
fn module_keeps_import_export() {
    let o = es5m("import a from'x';export default a");
    assert!(o.code.contains("import a from"), "{}", o.code);
    assert!(o.code.contains("export default"), "{}", o.code);
}

#[test]
fn output_starts_with_marker_and_drops_comments() {
    let o = es5("/* c */ var b = 1; // d\nf(b)");
    assert!(o.code.starts_with("/* taintflow:transformed */"), "{}", o.code);
    assert_eq!(o.code.matches("/*").count(), 1, "{}", o.code);
    assert!(!o.code.contains("//"), "{}", o.code);
    // `/*#__PURE__*/` annotations of lowered classes are not printed either.
    for o in [es5("class A{}; class B extends A{}"), es5m("export class A{}; export class B extends A{}")] {
        assert!(o.code.starts_with("/* taintflow:transformed */"), "{}", o.code);
        assert_eq!(o.code.matches("/*").count(), 1, "{}", o.code);
    }
}

#[test]
fn hashbang_precedes_marker() {
    let o = es5("#!/usr/bin/env node\n\nf(x)");
    assert!(o.code.starts_with("#!/usr/bin/env node\n/* taintflow:transformed */taintflow.intercept("), "{}", o.code);
    let map: serde_json::Value = serde_json::from_str(o.map.as_deref().unwrap()).unwrap();
    let line2 = o.code.lines().nth(1).unwrap();
    let col = line2.find("taintflow.intercept({type:\"CallExpression\"").unwrap() as u32;
    assert_eq!(original_at(&map, 1, col), (3, 0), "{} {map}", o.code);
}

#[test]
fn hashbang_precedes_try() {
    let o = with_try("#!/usr/bin/env node\nf(x)");
    assert!(o.code.starts_with("#!/usr/bin/env node\ntry {/* taintflow:transformed */taintflow.intercept("), "{}", o.code);
    assert!(o.code.ends_with("\n} catch(e) {console.log(e.stack);}"), "{}", o.code);
    let map: serde_json::Value = serde_json::from_str(o.map.as_deref().unwrap()).unwrap();
    let line2 = o.code.lines().nth(1).unwrap();
    let col = line2.find("taintflow.intercept({type:\"CallExpression\"").unwrap() as u32;
    assert_eq!(original_at(&map, 1, col), (2, 0), "{} {map}", o.code);
}

#[test]
fn user_globals_win_over_helper_names() {
    // Scripts share the global scope: the user's top-level names are never
    // renamed; the inlined helper takes a fresh name instead (as in Babel).
    let o = es5(r#"var _class_call_check="user"; class A{}"#);
    assert!(o.code.contains(r#"var _class_call_check="user""#), "{}", o.code);
    let helper = "function _class_call_check1(";
    assert!(o.code.contains(helper), "{}", o.code);
    assert!(o.code.contains("new taintflow.Identifier(()=>_class_call_check1)"), "{}", o.code);
    // Same for a module, and for names generated by lowering (`_loop`).
    let o = es5m(r#"export var _class_call_check="user"; class A{}"#);
    assert!(o.code.contains(r#"export var _class_call_check="user""#), "{}", o.code);
    let o = es5("var _loop=1; for(let i of a){setTimeout(()=>i)}");
    assert!(o.code.contains("var _loop=1"), "{}", o.code);
}

#[test]
fn already_transformed_is_not_instrumented_again() {
    let once = es5("f(a.b(x))").code;
    let twice = es5(&once).code; // lowered again (the arrows), not re-instrumented
    let n = |s: &str| s.matches("taintflow.intercept(").count();
    assert_eq!(n(&twice), n(&once), "{twice}");
    assert_eq!(twice.matches("/* taintflow:transformed */").count(), 1, "{twice}");
    // Marker gating also turns off the assignments pass (Babel `path.stop()`).
    let o = es5("/* taintflow:transformed */a.b+=1");
    assert!(o.code.starts_with("/* taintflow:transformed */"), "{}", o.code);
    assert!(o.code.contains("+="), "{}", o.code);
    assert!(!o.code.contains("intercept"), "{}", o.code);
}

#[test]
fn lowering_none_skips_lowering() {
    let o = transform("let a=()=>1", &opts(SourceType::Script, Lowering::None, false)).unwrap();
    assert!(o.code.contains("let a="), "{}", o.code);
}

#[test]
fn no_map_unless_asked() {
    let mut op = opts(SourceType::Script, Lowering::Es5, false);
    op.source_map = false;
    assert!(transform("f(x)", &op).unwrap().map.is_none());
}

// --- source maps -----------------------------------------------------------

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

/// Original (line 1-based, col) of the last mapping at or before `gen_col` on line 0.
fn original_at(map: &serde_json::Value, gen_line: u32, gen_col: u32) -> (u32, u32) {
    let segs = decode(map["mappings"].as_str().unwrap());
    let s = segs
        .iter()
        .filter(|s| s.0 == gen_line && s.1 <= gen_col)
        .max_by_key(|s| s.1)
        .unwrap_or_else(|| panic!("no mapping at {gen_line}:{gen_col}"));
    (s.2 + 1, s.3)
}

#[test]
fn source_map_points_to_original() {
    let o = es5("\n\nf(x)");
    let map: serde_json::Value = serde_json::from_str(o.map.as_deref().unwrap()).unwrap();
    assert_eq!(map["version"], 3);
    assert_eq!(map["sources"], serde_json::json!(["u.js"]));
    assert!(map.get("sourcesContent").is_none() || map["sourcesContent"].is_null(), "{map}");
    let col = o.code.find("taintflow.intercept({type:\"CallExpression\"").unwrap() as u32;
    assert_eq!(original_at(&map, 0, col).0, 3, "{} {map}", o.code);
}

#[test]
fn wrap_try_catch() {
    let o = with_try("x");
    assert!(o.code.starts_with("try {/* taintflow:transformed */"), "{}", o.code);
    assert!(o.code.ends_with("\n} catch(e) {console.log(e.stack);}"), "{}", o.code);
}

#[test]
fn wrap_try_catch_shifts_first_line_of_map() {
    let plain = es5("\n\nf(x)");
    let wrapped = with_try("\n\nf(x)");
    let pm: serde_json::Value = serde_json::from_str(plain.map.as_deref().unwrap()).unwrap();
    let wm: serde_json::Value = serde_json::from_str(wrapped.map.as_deref().unwrap()).unwrap();
    let a = decode(pm["mappings"].as_str().unwrap());
    let b = decode(wm["mappings"].as_str().unwrap());
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!((x.0, x.1 + 5, x.2, x.3), *y);
    }
}

#[test]
fn parse_error_has_position() {
    assert!(matches!(es5_err("a b"), Error::Parse { line: 1, .. }));
    match es5_err("\n\n  a b") {
        Error::Parse { line, column, .. } => assert_eq!((line, column), (3, 4)),
        e => panic!("{e:?}"),
    }
}

#[test]
fn no_rename_without_a_clash() {
    // Lowered classes keep their names (`A.name === "A"`).
    for o in [es5("class A{}; class B extends A{}"), es5m("export class A{}; export class B extends A{}")] {
        assert!(o.code.contains("function A("), "{}", o.code);
        assert!(o.code.contains("function B("), "{}", o.code);
        assert!(!o.code.contains("A1") && !o.code.contains("B1"), "{}", o.code);
    }
    // A named function expression shadowing a global keeps its name.
    let o = es5("var x; var f=function x(){return 1}");
    assert!(o.code.contains("function x("), "{}", o.code);
    // Direct eval sees the local binding: the shadowing param / let is not renamed.
    let o = es5(r#"var e="glob"; function ev(e){return eval("e")}; function ev2(){let e="loc2"; return eval("e")}"#);
    assert!(o.code.contains("function ev(e)"), "{}", o.code);
    assert!(o.code.contains(r#"var e="loc2""#), "{}", o.code);
    assert!(!o.code.contains("e1"), "{}", o.code);
}

#[test]
fn generated_binding_does_not_capture_user_global() {
    // Arrow lowering creates `var _this=this` inside `m`, where the user's
    // global `_this` is referenced: the generated one must be renamed.
    let o = es5(r#"var _this="u"; var o={m:function(){return ()=>[this,_this]}}"#);
    assert!(o.code.contains(r#"var _this="u""#), "{}", o.code);
    assert!(o.code.contains("var _this1=this"), "{}", o.code);
    assert!(o.code.contains("return[_this1,_this]"), "{}", o.code);
}

#[test]
fn for_in_member_head_is_kept() {
    // `for (o.x in obj)` is ES5: it stays a member head, with no temporary
    // (an undeclared one would be an implicit global, or a ReferenceError in
    // strict code), and the user's own `ref` keeps its name.
    let head = r#"for(taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>o),property:()=>new taintflow.RValue("x")}).value in obj)"#;
    for src in [
        "var ref=1; for (o.x in obj) f(ref);",
        "\"use strict\"; var ref=1; for (o.x in obj) f(ref);",
        "var ref=1; for ((o.x) in obj) f(ref);",
        "var ref=1; function g(){ l: for (o.x in obj) { if (ref) continue l; } }",
    ] {
        let o = es5(src);
        assert!(o.code.contains(head), "{}", o.code);
        assert!(o.code.contains("var ref=1;"), "{}", o.code);
        assert!(!o.code.contains("ref1") && !o.code.contains("_$ref"), "{}", o.code);
    }
    let o = es5m("export var ref=1; for (o[k] in obj) f(ref);");
    assert!(o.code.contains("var ref=1;"), "{}", o.code);
    assert!(o.code.contains(").value in obj)"), "{}", o.code);
    assert!(!o.code.contains("ref1"), "{}", o.code);
    // for-of lowering assigns the member each iteration, also without a temporary.
    let o = es5("var ref=1; function g(){ for (this.x of arr) f(ref); }");
    assert!(o.code.contains("var ref=1;") && !o.code.contains("ref1"), "{}", o.code);
}

#[test]
fn for_in_pattern_head_declares_its_temporary() {
    // `for ({x: o.y} in obj)` → `for (var ref in obj) { ({x: o.y} = ref); … }`.
    let o = es5("for ({x: o.y} in obj) f();");
    assert!(o.code.contains("for(var ref1 in obj){"), "{}", o.code);
    assert!(o.code.contains("var ref;"), "{}", o.code);
    let o = es5("var ref=1; function g(){ for ([a.b, c[d]] in obj) f(ref); }");
    assert!(o.code.contains("var ref=1;"), "{}", o.code);
    assert!(o.code.contains("for(var ref2 in obj){"), "{}", o.code);
}
