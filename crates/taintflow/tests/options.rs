//! The job/options decoder (`taintflow::options`, cargo feature `json`).
#![cfg(feature = "json")]

use std::cell::RefCell;

use serde_json::{json, Value};
use taintflow::options::{self, Decoder, Raw, Source, JOB_KEYS, OPTION_KEYS};
use taintflow::{Error, Lowering, Options, SourceType, FEATURES};

fn decode(v: Value) -> Result<Options, Error> {
    let mut o = Options::new(SourceType::Script, "u.js");
    options::apply(&mut o, &Decoder::new(v.as_object().expect("an object"), "options"))?;
    Ok(o)
}

fn transform_error(r: Result<impl std::fmt::Debug, Error>) -> String {
    match r {
        Err(Error::Transform(m)) => m,
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_is_the_default() {
    let o = decode(json!({})).unwrap();
    let d = Options::new(SourceType::Script, "u.js");
    assert_eq!((o.source_map, o.wrap_try_catch, o.lowering, o.runtime_name), (d.source_map, d.wrap_try_catch, d.lowering, d.runtime_name));
    assert!(!o.strict_descriptions && !d.strict_descriptions);
    assert!(!o.direct_eval && !d.direct_eval);
    assert!(!o.strict_context && !d.strict_context);
    assert!(!o.assign_location && !d.assign_location);
    assert!(!o.for_in && !d.for_in);
    assert!(!o.classic_script && !d.classic_script);
}

#[test]
fn known_keys() {
    let o = decode(json!({"sourceMap": false, "wrapTryCatch": true, "_lowering": "none", "runtimeName": "__rt", "strictDescriptions": true, "directEval": true, "strictContext": true, "assignLocation": true, "forIn": true, "classicScript": true})).unwrap();
    assert!(o.classic_script);
    assert!(o.strict_context);
    assert!(o.for_in);
    assert!(o.assign_location);
    assert!(o.strict_descriptions);
    assert!(o.direct_eval);
    assert!(!o.source_map);
    assert!(o.wrap_try_catch);
    assert_eq!(o.lowering, Lowering::None);
    assert_eq!(o.runtime_name.as_deref(), Some("__rt"));
    assert_eq!(decode(json!({"_lowering": "es5"})).unwrap().lowering, Lowering::Es5);
}

#[test]
fn null_is_the_default_and_unknown_keys_are_ignored() {
    let o = decode(json!({"sourceMap": null, "runtimeName": null, "strictDescriptions": null, "directEval": null, "strictContext": null, "assignLocation": null, "forIn": null, "someFutureOption": {"x": [1]}, "sourceType": 3})).unwrap();
    assert!(!o.strict_descriptions);
    assert!(!o.direct_eval);
    assert!(!o.strict_context);
    assert!(!o.assign_location);
    assert!(!o.for_in);
    assert!(o.source_map);
    assert_eq!(o.runtime_name, None);
}

#[test]
fn lowering_exclude() {
    let o = decode(json!({"lowering": {"exclude": ["block-scoping", "block-scoping"], "future": 1}})).unwrap();
    assert_eq!(o.lowering_exclude.iter().collect::<Vec<_>>(), ["block-scoping"]);
    // Names are checked by `transform`, not by the decoder.
    assert_eq!(decode(json!({"lowering": {"exclude": ["x"]}})).unwrap().lowering_exclude.len(), 1);
    assert!(decode(json!({"lowering": {}})).unwrap().lowering_exclude.is_empty());
    assert!(decode(json!({"lowering": {"exclude": null}})).unwrap().lowering_exclude.is_empty());
    let e = |v| transform_error(decode(v));
    assert_eq!(e(json!({"lowering": 1})), "options.lowering must be an object, got a number");
    assert_eq!(e(json!({"lowering": ["block-scoping"]})), "options.lowering must be an object, got an array");
    assert_eq!(e(json!({"lowering": {"exclude": "block-scoping"}})), r#"options.lowering.exclude must be an array of strings, got "block-scoping""#);
    assert_eq!(e(json!({"lowering": {"exclude": ["block-scoping", 1]}})), "options.lowering.exclude[1] must be a string, got a number");
    let err = taintflow::transform("a", &decode(json!({"lowering": {"exclude": ["transform-function-name"]}})).unwrap()).unwrap_err();
    assert!(matches!(&err, Error::Transform(m) if m.starts_with(r#"unknown lowering.exclude name "transform-function-name""#)), "{err:?}");
}

#[test]
fn wrong_types() {
    let e = |v| transform_error(decode(v));
    assert_eq!(e(json!({"sourceMap": "yes"})), r#"options.sourceMap must be a boolean, got "yes""#);
    assert_eq!(e(json!({"wrapTryCatch": 1})), "options.wrapTryCatch must be a boolean, got a number");
    assert_eq!(e(json!({"_lowering": "es6"})), r#"options._lowering must be 'es5' or 'none', got "es6""#);
    assert_eq!(e(json!({"runtimeName": 1})), "options.runtimeName must be a string, got a number");
    assert_eq!(e(json!({"runtimeName": ["a"]})), "options.runtimeName must be a string, got an array");
    assert_eq!(e(json!({"runtimeName": {}})), "options.runtimeName must be a string, got an object");
    assert_eq!(e(json!({"strictDescriptions": 1})), "options.strictDescriptions must be a boolean, got a number");
    assert_eq!(e(json!({"strictDescriptions": "true"})), "options.strictDescriptions must be a boolean, got \"true\"");
    assert_eq!(e(json!({"directEval": 0})), "options.directEval must be a boolean, got a number");
    assert_eq!(e(json!({"directEval": "yes"})), "options.directEval must be a boolean, got \"yes\"");
    assert_eq!(e(json!({"strictContext": 1})), "options.strictContext must be a boolean, got a number");
    assert_eq!(e(json!({"assignLocation": 1})), "options.assignLocation must be a boolean, got a number");
    assert_eq!(e(json!({"assignLocation": "true"})), "options.assignLocation must be a boolean, got \"true\"");
    assert_eq!(e(json!({"forIn": 1})), "options.forIn must be a boolean, got a number");
    assert_eq!(e(json!({"classicScript": "yes"})), "options.classicScript must be a boolean, got \"yes\"");
    assert_eq!(e(json!({"forIn": [true]})), "options.forIn must be a boolean, got an array");
    assert_eq!(e(json!({"helperSuffix": 1})), "options.helperSuffix must be a string, got a number");
    assert_eq!(e(json!({"helperSuffix": true})), "options.helperSuffix must be a string, got a boolean");
}

#[test]
fn helper_suffix() {
    assert_eq!(decode(json!({})).unwrap().helper_suffix, None);
    assert_eq!(decode(json!({"helperSuffix": null})).unwrap().helper_suffix, None);
    assert_eq!(decode(json!({"helperSuffix": "$h1"})).unwrap().helper_suffix.as_deref(), Some("$h1"));
    // The value is checked by `transform`.
    let o = decode(json!({"helperSuffix": "a-b"})).unwrap();
    assert!(matches!(taintflow::transform("a", &o), Err(Error::Transform(m)) if m == r#"invalid helper suffix "a-b": not a string of identifier characters"#));
}

/// The value is checked by `transform`, not by the decoder.
#[test]
fn runtime_name_value_is_checked_by_transform() {
    let o = decode(json!({"runtimeName": "1x"})).unwrap();
    assert!(matches!(taintflow::transform("a", &o), Err(Error::Transform(m)) if m.contains("not an identifier")));
}

#[test]
fn job_fields() {
    let job = |v: Value| options::job(&Decoder::new(v.as_object().unwrap(), ""));
    let o = job(json!({"sourceType": "module", "filename": "m.js", "other": 1})).unwrap();
    assert_eq!((o.source_type, o.filename.as_str()), (SourceType::Module, "m.js"));
    assert_eq!(transform_error(job(json!({"filename": "m.js"}))), "sourceType must be 'script' or 'module', got nothing");
    assert_eq!(transform_error(job(json!({"sourceType": "jsx", "filename": "m.js"}))), r#"sourceType must be 'script' or 'module', got "jsx""#);
    assert_eq!(transform_error(job(json!({"sourceType": "script", "filename": 1}))), "filename must be a string, got a number");
    // The path prefix of the addon, whose job fields sit in `options`.
    let e = options::job(&Decoder::new(json!({"sourceType": "script"}).as_object().unwrap(), "options"));
    assert_eq!(transform_error(e), "options.filename must be a string, got nothing");
}

#[test]
fn nested_objects_carry_their_path() {
    let v = json!({"outer": {"inner": {"id": 7, "ok": "x"}}, "flat": 1});
    let d = Decoder::new(v.as_object().unwrap(), "options");
    let outer = d.object("outer").unwrap().expect("present");
    let inner = outer.object("inner").unwrap().expect("present");
    assert_eq!(inner.string("ok").unwrap().as_deref(), Some("x"));
    assert_eq!(transform_error(inner.string("id")), "options.outer.inner.id must be a string, got a number");
    assert!(outer.object("missing").unwrap().is_none());
    assert_eq!(transform_error(d.object("flat").map(|o| o.is_some())), "options.flat must be an object, got a number");
}

#[test]
fn string_arrays() {
    let v = json!({"names": ["a", "b"], "empty": [], "mixed": ["a", 1], "holes": ["a", null], "str": "a"});
    let d = Decoder::new(v.as_object().unwrap(), "options");
    assert_eq!(d.string_array("names").unwrap(), Some(vec!["a".to_string(), "b".to_string()]));
    assert_eq!(d.string_array("empty").unwrap(), Some(vec![]));
    assert_eq!(d.string_array("absent").unwrap(), None);
    assert_eq!(transform_error(d.string_array("mixed")), "options.mixed[1] must be a string, got a number");
    assert_eq!(transform_error(d.string_array("holes")), "options.holes[1] must be a string, got nothing");
    assert_eq!(transform_error(d.string_array("str")), r#"options.str must be an array of strings, got "a""#);
}

#[test]
fn read_errors_name_the_key() {
    struct Broken;
    impl Source for Broken {
        fn get(&self, _: &str) -> Result<Option<Raw<'_>>, String> {
            Err("cannot be read".into())
        }
    }
    let mut o = Options::default();
    let r = options::apply(&mut o, &Decoder::new(Broken, "options"));
    assert_eq!(r.unwrap_err(), Error::Transform("options.sourceMap: cannot be read".into()));
}

/// Records the keys the decoder reads (every key absent).
struct Recorder(RefCell<Vec<String>>);
impl Source for Recorder {
    fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String> {
        self.0.borrow_mut().push(key.to_string());
        Ok(None)
    }
}

/// Every key read is listed in `JOB_KEYS`/`OPTION_KEYS` with a feature of
/// `FEATURES` (or `None`: always accepted), and every listed key is read.
#[test]
fn every_key_has_a_feature() {
    let rec = Recorder(RefCell::new(vec![]));
    let mut o = Options::default();
    options::apply(&mut o, &Decoder::new(&rec, "options")).unwrap();
    let read = rec.0.take();
    let listed: Vec<&str> = OPTION_KEYS.iter().map(|(k, _)| *k).collect();
    assert_eq!(read, listed, "keys read by apply vs OPTION_KEYS");

    // `job` stops at the first missing required field: feed it valid ones.
    struct Job(RefCell<Vec<String>>);
    impl Source for Job {
        fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String> {
            self.0.borrow_mut().push(key.to_string());
            Ok(match key {
                "sourceType" => Some(Raw::String("script".into())),
                "filename" => Some(Raw::String("u.js".into())),
                _ => None,
            })
        }
    }
    let job = Job(RefCell::new(vec![]));
    options::job(&Decoder::new(&job, "")).unwrap();
    let read = job.0.take();
    let listed: Vec<&str> = JOB_KEYS.iter().map(|(k, _)| *k).collect();
    assert_eq!(read, listed, "keys read by job vs JOB_KEYS");

    for (k, f) in JOB_KEYS.iter().chain(OPTION_KEYS) {
        if let Some(f) = f {
            assert!(FEATURES.contains(f), "{k}: feature {f} not in FEATURES");
        }
    }
    // Always accepted: only the required filename and the internal `_lowering`.
    let always: Vec<&str> = JOB_KEYS.iter().chain(OPTION_KEYS).filter(|(_, f)| f.is_none()).map(|(k, _)| *k).collect();
    assert_eq!(always, ["filename", "_lowering"]);
}

#[test]
fn coercion_methods() {
    assert!(decode(json!({"coercionMethods": true})).unwrap().coercion_methods);
    assert!(!decode(json!({"coercionMethods": false})).unwrap().coercion_methods);
    assert!(!decode(json!({"coercionMethods": null})).unwrap().coercion_methods);
    assert!(!decode(json!({})).unwrap().coercion_methods);
    assert_eq!(transform_error(decode(json!({"coercionMethods": 1}))), "options.coercionMethods must be a boolean, got a number");
}

#[test]
fn dynamic_import() {
    let o = decode(json!({"dynamicImport": {"helper": "__dyn", "scriptUrl": "https://example.test/a.js", "other": 1}})).unwrap();
    assert_eq!(o.dynamic_import, Some(taintflow::DynamicImport::new("__dyn", "https://example.test/a.js")));
    assert!(decode(json!({"dynamicImport": null})).unwrap().dynamic_import.is_none());
    assert!(decode(json!({})).unwrap().dynamic_import.is_none());
    assert_eq!(transform_error(decode(json!({"dynamicImport": true}))), "options.dynamicImport must be an object, got a boolean");
    assert_eq!(
        transform_error(decode(json!({"dynamicImport": {"scriptUrl": "u"}}))),
        "options.dynamicImport.helper must be a string, got nothing"
    );
    assert_eq!(
        transform_error(decode(json!({"dynamicImport": {"helper": "h"}}))),
        "options.dynamicImport.scriptUrl must be a string, got nothing"
    );
    assert_eq!(
        transform_error(decode(json!({"dynamicImport": {"helper": 1, "scriptUrl": "u"}}))),
        "options.dynamicImport.helper must be a string, got a number"
    );
    // The name is checked by `transform`.
    let o = decode(json!({"dynamicImport": {"helper": "class", "scriptUrl": "u"}})).unwrap();
    assert_eq!(
        transform_error(taintflow::transform("a", &o)),
        r#"invalid dynamic import helper "class": a reserved word"#
    );
}
