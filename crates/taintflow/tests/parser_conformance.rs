//! Accept/reject of the parser on the cases of
//! `fixtures/parser_conformance.json`. Each case records whether V8 and
//! Babel 7.29 (which agree on all of them) accept it as a script and as a
//! module; `harness/reference/conformance.test.js` checks the fixture
//! against both engines.

use taintflow::{transform, Error, Options, SourceType};

struct Case {
    group: String,
    src: String,
    script: bool,
    module: bool,
}

fn cases() -> Vec<Case> {
    let json: serde_json::Value = serde_json::from_str(include_str!("fixtures/parser_conformance.json")).unwrap();
    json.as_array()
        .unwrap()
        .iter()
        .map(|c| Case {
            group: c["group"].as_str().unwrap().into(),
            src: c["src"].as_str().unwrap().into(),
            script: c["script"].as_bool().unwrap(),
            module: c["module"].as_bool().unwrap(),
        })
        .collect()
}

/// `Some(true)` accepted, `Some(false)` a parse error, `None` another error.
fn accepts(src: &str, source_type: SourceType) -> Option<bool> {
    match transform(src, &Options::new(source_type, "c.js")) {
        Ok(_) => Some(true),
        Err(Error::Parse { .. }) => Some(false),
        Err(_) => None,
    }
}

#[test]
fn accepts_what_v8_and_babel_accept() {
    let mut wrong = vec![];
    for c in cases() {
        for (source_type, want) in [(SourceType::Script, c.script), (SourceType::Module, c.module)] {
            let got = accepts(&c.src, source_type);
            if got != Some(want) {
                wrong.push(format!("[{}] {source_type:?} {:?}: want {want}, got {got:?}", c.group, c.src));
            }
        }
    }
    assert!(wrong.is_empty(), "{} mismatches:\n{}", wrong.len(), wrong.join("\n"));
}

/// A tagged template with `\8` or `\9` has an undefined cooked string (as for
/// any other invalid escape) and keeps its raw string.
#[test]
fn tagged_template_with_8_or_9_is_cooked_undefined() {
    for (src, raw) in [("f`\\8`;", r#"["\\8"]"#), ("f`a${x}\\9`;", r#"["a","\\9"]"#)] {
        let code = transform(src, &Options::new(SourceType::Script, "c.js")).unwrap().code;
        let cooked_undefined = r#"operator:"void",argument:()=>new taintflow.RValue(0)}).value"#;
        assert!(code.contains(cooked_undefined), "{src}: {code}");
        assert!(code.contains(&format!("new taintflow.RValue({raw})")), "{src}: {code}");
    }
}

/// Duplicate parameters are reported by name, wherever they are refused.
#[test]
fn duplicate_parameter_message() {
    for src in ["(a, a) => 1;", "({ m(a, a) {} });", "function f(a, [a]) {}", "'use strict'; function f(a, a) {}"] {
        match transform(src, &Options::new(SourceType::Script, "c.js")) {
            Err(Error::Parse { message, .. }) => assert_eq!(message, "Duplicate parameter name `a` not allowed in this context", "{src}"),
            other => panic!("{src}: {other:?}"),
        }
    }
}
