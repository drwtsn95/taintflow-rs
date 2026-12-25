//! `taintflow-rs serve` driven through pipes.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use taintflow::{transform, Options, SourceType};

fn frame(body: &[u8]) -> Vec<u8> {
    let mut f = (body.len() as u32).to_le_bytes().to_vec();
    f.extend_from_slice(body);
    f
}

fn frames(reqs: &[Value]) -> Vec<u8> {
    reqs.iter().flat_map(|r| frame(r.to_string().as_bytes())).collect()
}

/// Runs a session: writes `input` (then closes stdin), returns the exit
/// code (minus the signal number if killed), the decoded frames (hello first) and stderr.
fn session(args: &[&str], input: Vec<u8>) -> (i32, Vec<Value>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_taintflow-rs"))
        .arg("serve")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = c.stdin.take().unwrap();
    // Written concurrently: large frames would fill both pipes otherwise.
    let writer = std::thread::spawn(move || {
        // The server may stop reading (protocol error): a broken pipe is fine.
        let _ = stdin.write_all(&input);
    });
    let mut out = vec![];
    c.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    let mut err = String::new();
    c.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    let status = c.wait().unwrap();
    writer.join().unwrap();
    let res = parse_frames(&out);
    // Killed by a signal: minus its number.
    use std::os::unix::process::ExitStatusExt;
    (status.code().unwrap_or_else(|| -status.signal().unwrap()), res, err)
}

/// stdout as a sequence of frames, each a JSON object; anything else
/// (a partial frame, bytes that are not a frame) fails the test.
fn parse_frames(out: &[u8]) -> Vec<Value> {
    let mut res = vec![];
    let mut i = 0;
    while i < out.len() {
        assert!(out.len() - i >= 4, "partial frame header at {i}: {:?}", String::from_utf8_lossy(&out[i..]));
        let n = u32::from_le_bytes(out[i..i + 4].try_into().unwrap()) as usize;
        assert!(out.len() - i - 4 >= n, "partial frame at {i}: {:?}", String::from_utf8_lossy(&out[i..]));
        let v: Value = serde_json::from_slice(&out[i + 4..i + 4 + n])
            .unwrap_or_else(|e| panic!("not a JSON frame at {i}: {e}: {:?}", String::from_utf8_lossy(&out[i..])));
        assert!(v.is_object(), "{v}");
        res.push(v);
        i += 4 + n;
    }
    res
}

fn req(id: u64, source: &str) -> Value {
    json!({"id": id, "source": source, "sourceType": "script", "filename": "u.js"})
}

/// `<crate version>` or `<crate version>+g<12 hex>[-dirty.<8 hex>]`.
fn version_ok(v: &str) -> bool {
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    match v.strip_prefix(env!("CARGO_PKG_VERSION")) {
        Some("") => true,
        Some(rest) => match rest.strip_prefix("+g").map(|r| r.split_once("-dirty.").unwrap_or((r, ""))) {
            Some((sha, "")) => hex(sha, 12),
            Some((sha, h)) => hex(sha, 12) && hex(h, 8),
            None => false,
        },
        None => false,
    }
}

fn hello_ok(v: &Value) {
    assert_eq!(v["type"], "hello");
    let version = v["version"].as_str().unwrap();
    assert!(version_ok(version), "{version}");
    assert_eq!(v["protocol"], 1);
    assert_eq!(v["features"], json!(taintflow::FEATURES));
}

fn lib(source: &str, st: SourceType, map: bool, wrap: bool) -> taintflow::Output {
    let mut o = Options::new(st, "u.js");
    o.source_map = map;
    o.wrap_try_catch = wrap;
    transform(source, &o).unwrap()
}

/// Asserts that `r` is the library's result for `src`, with the map as an
/// object (not a string).
fn same_as_lib(r: &Value, id: u64, src: &str, st: SourceType, map: bool, wrap: bool) {
    let want = lib(src, st, map, wrap);
    assert_eq!(r["id"], id, "{r}");
    assert_eq!(r["code"].as_str(), Some(want.code.as_str()), "{r}");
    match want.map {
        Some(m) => {
            assert!(r["map"].is_object(), "{r}");
            assert_eq!(r["map"], serde_json::from_str::<Value>(&m).unwrap());
            assert_eq!(r["map"]["sources"], json!(["u.js"]));
        }
        None => assert!(r["map"].is_null(), "{r}"),
    }
}

fn err_code(r: &Value) -> &str {
    r["error"]["code"].as_str().unwrap_or_else(|| panic!("no error in {r}"))
}

#[test] fn handshake_then_eof_exits_0() {
    let (code, res, err) = session(&[], vec![]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), 1);
    hello_ok(&res[0]);
}

#[test] fn batch_in_one_session() {
    let srcs = ["a.b", "var x = a[b] + c(d);", "let f = (x) => x.y; f(o);", "if (a) { b.c = 1 }"];
    let mut reqs: Vec<Value> = srcs.iter().enumerate().map(|(i, s)| req(i as u64, s)).collect();
    reqs.push(json!({"id": 10, "source": "export const a = b.c;", "sourceType": "module", "filename": "u.js",
        "options": {"sourceMap": false, "wrapTryCatch": true}}));
    reqs.push(json!({"id": 11, "source": "a.b", "sourceType": "script", "filename": "u.js",
        "options": {"wrapTryCatch": false, "someFutureOption": {"x": 1}, "sourceMap": null}}));
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    hello_ok(&res[0]);
    assert_eq!(res.len(), reqs.len() + 1);
    for (i, s) in srcs.iter().enumerate() {
        same_as_lib(&res[i + 1], i as u64, s, SourceType::Script, true, false);
    }
    same_as_lib(&res[5], 10, "export const a = b.c;", SourceType::Module, false, true);
    // Unknown option keys are ignored, `null` is the default.
    same_as_lib(&res[6], 11, "a.b", SourceType::Script, true, false);
}

/// `options.runtimeName`: the library's result with `Options::runtime_name`;
/// an invalid name or a value of the wrong type is a `Transform` error.
#[test] fn runtime_name_option() {
    let src = "a.b(c); taintflow.x; __rt.y(d);";
    let with = |id: u64, name: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": name}});
    let reqs = vec![with(1, json!("__rt")), with(2, json!("1x")), with(3, json!(7)), with(4, Value::Null), with(5, json!("class"))];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let want = transform(src, &o).unwrap();
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    assert!(want.code.contains("__rt.y(") && !want.code.contains("taintflow.intercept"), "{}", want.code);
    assert_eq!(err_code(&res[2]), "Transform");
    assert_eq!(res[2]["error"]["message"], r#"invalid runtime name "1x": not an identifier"#);
    assert_eq!(err_code(&res[3]), "Transform");
    assert_eq!(res[3]["error"]["message"], "options.runtimeName must be a string, got a number");
    // `null` is the default.
    same_as_lib(&res[4], 4, src, SourceType::Script, true, false);
    assert_eq!(err_code(&res[5]), "Transform");
    assert!(taintflow::FEATURES.contains(&"runtime-name"));
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("runtime-name")));
}

#[test] fn strict_descriptions_option() {
    let src = "'use strict'; a.b = 1; delete a.c;";
    let with = |id: u64, v: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": "__rt", "strictDescriptions": v}});
    let reqs = vec![with(1, json!(true)), with(2, json!(false)), with(3, Value::Null), with(4, json!("yes"))];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let plain = transform(src, &o).unwrap();
    o.strict_descriptions = true;
    let want = transform(src, &o).unwrap();
    assert!(want.code.contains(",strict:true}"), "{}", want.code);
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    // false and null are the default.
    assert_eq!(res[2]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(res[3]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.strictDescriptions must be a boolean, got \"yes\"");
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("strict-descriptions")));
}

#[test] fn direct_eval_option() {
    let src = "function g() { var z = 1; return eval('z') } eval();";
    let with = |id: u64, v: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": "__rt", "directEval": v}});
    let reqs = vec![with(1, json!(true)), with(2, json!(false)), with(3, Value::Null), with(4, json!(1))];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let plain = transform(src, &o).unwrap();
    o.direct_eval = true;
    let want = transform(src, &o).unwrap();
    assert!(want.code.contains("return eval(__rt.prepareEval(\"z\"))"), "{}", want.code);
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    // false and null are the default.
    assert_eq!(res[2]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(res[3]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.directEval must be a boolean, got a number");
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("direct-eval")));
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("direct-eval-strict")));
}

#[test] fn assign_location_option() {
    let src = "location = u + '#x'; function g(location) { location = 1 }";
    let with = |id: u64, v: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": "__rt", "assignLocation": v}});
    let reqs = vec![with(1, json!(true)), with(2, json!(false)), with(3, Value::Null), with(4, json!("yes"))];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let plain = transform(src, &o).unwrap();
    o.assign_location = true;
    let want = transform(src, &o).unwrap();
    assert!(want.code.contains("__rt.assignLocation("), "{}", want.code);
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    assert_eq!(res[2]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(res[3]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.assignLocation must be a boolean, got \"yes\"");
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("assign-location")));
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("assign-location-classic")));
}

#[test] fn for_in_option() {
    let src = "for (var k in o) f(k);";
    let with = |id: u64, v: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": "__rt", "forIn": v}});
    let reqs = vec![with(1, json!(true)), with(2, json!(false)), with(3, Value::Null), with(4, json!(1))];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let plain = transform(src, &o).unwrap();
    o.for_in = true;
    let want = transform(src, &o).unwrap();
    assert!(want.code.contains("__rt.forInObject("), "{}", want.code);
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    assert_eq!(res[2]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(res[3]["code"].as_str(), Some(plain.code.as_str()));
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.forIn must be a boolean, got a number");
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("for-in")));
}

/// `options.lowering.exclude`: the library's result with
/// `Options::lowering_exclude`; an unknown name or a value of the wrong type
/// is a `Transform` error.
#[test] fn lowering_exclude_option() {
    let src = "let a = 1; { let a = 2; } function* g() { for (let i of a) yield () => i; } var f = function () { return f };";
    let with = |id: u64, lowering: Value| json!({"id": id, "source": src, "sourceType": "script", "filename": "u.js",
        "options": {"runtimeName": "__rt", "lowering": lowering}});
    let reqs = vec![
        with(1, json!({"exclude": ["block-scoping"]})),
        with(2, json!({"exclude": ["transform-function-name"]})),
        with(3, json!({"exclude": "block-scoping"})),
        with(4, json!(["block-scoping"])),
        with(5, json!({})),
        with(6, json!({"exclude": ["function-name"]})),
        with(7, json!({"exclude": ["function-name", "block-scoping"]})),
        with(8, json!({"exclude": ["reserved-words"]})),
        with(9, json!({"exclude": ["reserved-words", "function-name", "block-scoping"]})),
    ];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let full = transform(src, &o).unwrap();
    o.lowering_exclude.insert("block-scoping".into());
    let want = transform(src, &o).unwrap();
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    assert!(want.code.contains("let a=1;{let a=2;}"), "{}", want.code);
    assert_eq!(err_code(&res[2]), "Transform");
    assert!(res[2]["error"]["message"].as_str().unwrap().starts_with(r#"unknown lowering.exclude name "transform-function-name""#));
    assert_eq!(err_code(&res[3]), "Transform");
    assert_eq!(res[3]["error"]["message"], r#"options.lowering.exclude must be an array of strings, got "block-scoping""#);
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.lowering must be an object, got an array");
    assert_eq!(res[5]["code"].as_str(), Some(full.code.as_str()));
    assert!(full.code.contains("var f=function f1(){return f;}"), "{}", full.code);
    o.lowering_exclude.insert("function-name".into());
    let both = transform(src, &o).unwrap();
    assert_eq!(res[7]["code"].as_str(), Some(both.code.as_str()));
    assert!(both.code.contains("let a=1;{let a=2;}") && both.code.ends_with("var f=function(){return f;};"), "{}", both.code);
    o.lowering_exclude.remove("block-scoping");
    let fname = transform(src, &o).unwrap();
    assert_eq!(res[6]["code"].as_str(), Some(fname.code.as_str()));
    assert!(fname.code.contains("var a=1;{var a1=2;}") && fname.code.ends_with("var f=function(){return f;};"), "{}", fname.code);
    // `src` has no ES3-only reserved word; `double` is one.
    assert_eq!(res[8]["code"].as_str(), Some(full.code.as_str()));
    o.lowering_exclude.insert("block-scoping".into());
    assert_eq!(res[9]["code"].as_str(), Some(both.code.as_str()));
    let rw = |exclude: &[&str]| {
        let reqs = vec![json!({"id": 1, "source": "function double() { return int }", "sourceType": "script", "filename": "u.js",
            "options": {"runtimeName": "__rt", "lowering": {"exclude": exclude}}})];
        let (code, res, err) = session(&[], frames(&reqs));
        assert_eq!(code, 0, "{err}");
        res[1]["code"].as_str().unwrap().to_string()
    };
    assert!(rw(&["reserved-words"]).contains("function double(){"));
    assert!(rw(&[]).contains("function _double(){"));
    let features = res[0]["features"].as_array().unwrap();
    assert!(features.contains(&json!("lowering-exclude:block-scoping")));
    assert!(features.contains(&json!("lowering-exclude:function-name")));
    assert!(features.contains(&json!("lowering-exclude:reserved-words")));
}

/// `options.helperSuffix`: the library's result with `Options::helper_suffix`
/// (scripts only); an invalid value is a `Transform` error.
#[test] fn helper_suffix_option() {
    let src = "class A {} a.b += 1;";
    let with = |id: u64, st: &str, sfx: Value| json!({"id": id, "source": src, "sourceType": st, "filename": "u.js",
        "options": {"runtimeName": "__rt", "helperSuffix": sfx}});
    let reqs = vec![with(1, "script", json!("$h1")), with(2, "module", json!("$h1")), with(3, "script", json!("")),
        with(4, "script", json!(1)), with(5, "script", Value::Null)];
    let (code, res, err) = session(&[], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    let plain = transform(src, &o).unwrap();
    o.helper_suffix = Some("$h1".into());
    let want = transform(src, &o).unwrap();
    assert_eq!(res[1]["code"].as_str(), Some(want.code.as_str()));
    assert!(want.code.contains("function _class_call_check$h1(") && want.code.contains("var _t1$h1;"), "{}", want.code);
    o.source_type = SourceType::Module;
    o.helper_suffix = None;
    assert_eq!(res[2]["code"].as_str(), Some(transform(src, &o).unwrap().code.as_str()));
    assert_eq!(err_code(&res[3]), "Transform");
    assert_eq!(res[3]["error"]["message"], r#"invalid helper suffix "": not a string of identifier characters"#);
    assert_eq!(err_code(&res[4]), "Transform");
    assert_eq!(res[4]["error"]["message"], "options.helperSuffix must be a string, got a number");
    assert_eq!(res[5]["code"].as_str(), Some(plain.code.as_str()));
    assert!(res[0]["features"].as_array().unwrap().contains(&json!("isolate-helpers")));
}

/// Errors (parse, nesting, limit, panic, bad field types) are answered and
/// the session goes on.
#[test] fn errors_do_not_break_the_session() {
    let ok = "var x = a.b;";
    let limit = lib(ok, SourceType::Script, true, false).code.len();
    let too_deep = format!("x={}1;", "a+".repeat(500_000));
    let big = "var x = a.b + c[d] * e(f);\n".repeat(100);
    let reqs = vec![
        req(1, ok),
        req(2, "a b"),
        req(3, ok),
        req(4, &too_deep),
        req(5, ok),
        json!({"id": 6, "source": "f(...a)", "sourceType": "script", "filename": "u.js", "options": {"_lowering": "none"}}),
        req(7, ok),
        req(8, &big),
        req(9, ok),
        json!({"id": 10, "source": 5, "sourceType": "script", "filename": "u.js"}),
        json!({"id": 11, "source": ok, "sourceType": "jsx", "filename": "u.js"}),
        json!({"id": 12, "source": ok, "sourceType": "script"}),
        json!({"id": 13, "source": ok, "sourceType": "script", "filename": "u.js", "options": {"sourceMap": "yes"}}),
        json!({"id": 14, "source": ok, "sourceType": "script", "filename": "u.js", "options": []}),
        json!({"id": -15, "source": ok, "sourceType": "script", "filename": "u.js"}),
    ];
    let lim = limit.to_string();
    let (code, res, err) = session(&["--max-output-bytes", &lim], frames(&reqs));
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), reqs.len() + 1);
    let r = &res[1..];
    for i in [0, 2, 4, 6, 8] {
        same_as_lib(&r[i], i as u64 + 1, ok, SourceType::Script, true, false);
    }
    assert_eq!(err_code(&r[1]), "Parse");
    assert_eq!(r[1]["id"], 2);
    assert_eq!(r[1]["error"]["line"], 1);
    assert_eq!(r[1]["error"]["column"], 2);
    assert_eq!(err_code(&r[3]), "Transform");
    assert_eq!(r[3]["error"]["message"], "input nesting too deep");
    assert!(r[3]["error"].get("line").is_none());
    assert_eq!(err_code(&r[5]), "Internal");
    assert!(r[5]["error"]["message"].as_str().unwrap().contains("panic"));
    assert_eq!(err_code(&r[7]), "Limit");
    assert_eq!(r[7]["id"], 8);
    for i in 9..14 {
        assert_eq!(err_code(&r[i]), "Transform", "{}", r[i]);
        assert_eq!(r[i]["id"], i as u64 + 1);
    }
    // Any integer id is echoed.
    assert_eq!(r[14]["id"], -15);
    assert_eq!(r[14]["code"], r[0]["code"]);
    // A caught panic is not reported on stderr.
    assert!(err.is_empty(), "{err}");
}

#[test] fn output_ratio_limit() {
    let src = "var x = a.b + c[d] * e(f);\n".repeat(100);
    // Output about as long as the input.
    let lit = format!("x = \"{}\";", "z".repeat(1000));
    let (code, res, _) = session(&["--max-output-ratio", "1.5"], frames(&[req(1, &src), req(2, &lit)]));
    assert_eq!(code, 0);
    assert_eq!(err_code(&res[1]), "Limit");
    same_as_lib(&res[2], 2, &lit, SourceType::Script, true, false);
}

/// Frames over 16 MiB both ways (a 17 MiB string literal).
#[test] fn large_frames() {
    let src = format!("var s = \"{}\"; s.length;", "ab\u{e9}".repeat((17 << 20) / 4));
    let reqs = [req(1, "a.b"), req(2, &src), req(3, "a.b")];
    let input = frames(&reqs);
    assert!(input.len() > 17 << 20);
    let (code, res, err) = session(&[], input);
    assert_eq!(code, 0, "{err}");
    assert_eq!(res.len(), 4);
    let code2 = res[2]["code"].as_str().unwrap();
    assert!(code2.len() > 17 << 20);
    same_as_lib(&res[2], 2, &src, SourceType::Script, true, false);
    same_as_lib(&res[3], 3, "a.b", SourceType::Script, true, false);
}

/// Lone surrogates (as JSON encoders write them for JS strings) become
/// U+FFFD, like through the Node addon; pairs are kept.
#[test] fn lone_surrogates() {
    let body = br#"{"id":1,"source":"x = '\ud800-\ud83d\ude00-\udfff';","sourceType":"script","filename":"u.js"}"#;
    let (code, res, _) = session(&[], frame(body));
    assert_eq!(code, 0);
    same_as_lib(&res[1], 1, "x = '\u{FFFD}-\u{1F600}-\u{FFFD}';", SourceType::Script, true, false);
}

fn protocol_error(input: Vec<u8>) -> Vec<Value> {
    let (code, res, _) = session(&[], input);
    assert_eq!(code, 2, "{res:?}");
    let last = res.last().unwrap();
    assert!(last.get("id").is_none(), "{last}");
    assert_eq!(err_code(last), "Transform");
    res
}

/// Invalid JSON: an error frame without id, exit 2, nothing after it is
/// read; what came before is answered.
#[test] fn invalid_json_exits_2() {
    let mut input = frames(&[req(1, "a.b")]);
    input.extend(frame(b"{\"id\":2,"));
    input.extend(frames(&[req(3, "a.b")]));
    let res = protocol_error(input);
    assert_eq!(res.len(), 3);
    same_as_lib(&res[1], 1, "a.b", SourceType::Script, true, false);
    assert!(res[2]["error"]["message"].as_str().unwrap().contains("JSON"));
}

#[test] fn bad_frames_exit_2() {
    // Not an object, no id, a non-integer id, invalid UTF-8.
    for body in [&b"[1]"[..], b"{\"source\":\"a\"}", b"{\"id\":\"1\"}", b"{\"id\":1.5}", b"{\"id\":1,\"source\":\"\xff\"}"] {
        assert_eq!(protocol_error(frame(body)).len(), 2);
    }
    // Truncated header and truncated body.
    assert_eq!(protocol_error(vec![1, 0]).len(), 2);
    let mut f = frame(req(1, "a.b").to_string().as_bytes());
    f.truncate(f.len() - 3);
    assert_eq!(protocol_error(f).len(), 2);
}

#[test] fn bad_arguments_exit_1() {
    for args in [&["--max-output-ratio", "-1"][..], &["--max-output-bytes", "x"], &["--max-memory", "0"], &["--nope"]] {
        let (code, res, err) = session(args, vec![]);
        assert_eq!(code, 1, "{args:?}");
        assert!(res.is_empty());
        assert!(err.starts_with("taintflow-rs serve: "), "{err}");
    }
}

/// A heap cap: serving works under it; an input that needs more aborts
/// the process (the client restarts it).
#[test] fn max_memory() {
    let (code, res, _) = session(&["--max-memory", "1G"], frames(&[req(1, "a.b")]));
    assert_eq!(code, 0);
    same_as_lib(&res[1], 1, "a.b", SourceType::Script, true, false);
    let big = "var x = a.b + c[d] * e(f);\n".repeat(20_000);
    let (code, res, err) = session(&["--max-memory", "8M"], frames(&[req(1, "a.b"), req(2, &big), req(3, "a.b")]));
    assert_eq!(code, -6, "{err}"); // SIGABRT
    assert_eq!(res.len(), 2, "{err}");
    same_as_lib(&res[1], 1, "a.b", SourceType::Script, true, false);
    assert!(err.contains("memory allocation"), "{err}");
}

/// A frame length over `--max-frame-bytes` (default 1 GiB) is refused at
/// once, with stdin still open: an error frame without id and exit 2.
#[test] fn oversized_frame_length_exits_2_at_once() {
    for (args, len) in [(&[][..], u32::MAX), (&["--max-frame-bytes", "100"][..], 101)] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_taintflow-rs"))
            .arg("serve")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = c.stdin.take().unwrap();
        let mut input = len.to_le_bytes().to_vec();
        input.extend(frames(&[req(1, "a.b")]));
        stdin.write_all(&input).unwrap();
        stdin.flush().unwrap();
        // stdin stays open: the server must not wait for the body.
        let mut out = vec![];
        c.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert_eq!(c.wait().unwrap().code(), Some(2));
        drop(stdin);
        let n = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        let last: Value = serde_json::from_slice(&out[8 + n..]).unwrap();
        assert!(last.get("id").is_none(), "{last}");
        assert!(last["error"]["message"].as_str().unwrap().contains("exceeds the limit"), "{last}");
    }
    // At the limit it is read.
    let body = req(1, "a.b").to_string();
    let lim = body.len().to_string();
    let (code, res, _) = session(&["--max-frame-bytes", &lim], frame(body.as_bytes()));
    assert_eq!(code, 0);
    same_as_lib(&res[1], 1, "a.b", SourceType::Script, true, false);
}

/// The handshake version is the build's: the same as `--version`.
#[test] fn version_identifies_the_build() {
    let o = Command::new(env!("CARGO_BIN_EXE_taintflow-rs")).arg("--version").output().unwrap();
    let cli = String::from_utf8(o.stdout).unwrap();
    let (_, res, _) = session(&[], vec![]);
    assert_eq!(cli.trim_end(), format!("taintflow-rs {}", res[0]["version"].as_str().unwrap()));
    assert!(!version_ok("0.0.0+gabc"));
    assert!(version_ok(&format!("{}+g0123456789ab-dirty.0123abcd", env!("CARGO_PKG_VERSION"))));
}

/// stdout carries only frames on every path: normal batch, a caught panic,
/// Limit, an oversized frame (exit 2), bad arguments, --help, --version.
#[test] fn stdout_is_only_frames() {
    let panic = json!({"id": 2, "source": "f(...a)", "sourceType": "script", "filename": "u.js", "options": {"_lowering": "none"}});
    let big = "var x = a.b + c[d] * e(f);\n".repeat(100);
    let mut input = frames(&[req(1, "a.b"), panic, req(3, &big), req(4, "a.b")]);
    input.extend(u32::MAX.to_le_bytes());
    let (code, res, err) = session(&["--max-output-bytes", "2000"], input);
    assert_eq!(code, 2, "{err}");
    assert_eq!(res.len(), 6);
    hello_ok(&res[0]);
    assert!(res[1]["code"].is_string());
    assert_eq!(err_code(&res[2]), "Internal");
    assert_eq!(err_code(&res[3]), "Limit");
    assert!(res[4]["code"].is_string());
    assert!(res[5].get("id").is_none());
    // No frames at all, and nothing else either.
    for args in [&["--nope"][..], &["--max-memory", "x"], &["--help"], &["-h"], &["--version"], &["-V"]] {
        let (code, res, err) = session(args, vec![]);
        assert!(res.is_empty(), "{args:?}: {res:?}");
        assert!(!err.is_empty(), "{args:?}");
        assert_eq!(code, if args[0].starts_with("--max") || args[0] == "--nope" { 1 } else { 0 }, "{args:?}");
    }
}
