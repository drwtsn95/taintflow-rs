//! `Options::helper_suffix` through the whole pipeline. Behaviour (scripts
//! run in one VM context) is tested by the addon's tests.

use taintflow::{transform, Error, Lowering, Options, SourceType, FEATURES};

const ALL3: &[&str] = &["block-scoping", "function-name", "reserved-words"];

fn opts(exclude: &[&str], suffix: Option<&str>) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.runtime_name = Some("__rt".into());
    o.source_map = false;
    o.lowering_exclude = exclude.iter().map(|s| s.to_string()).collect();
    o.helper_suffix = suffix.map(String::from);
    o
}

fn run(src: &str, exclude: &[&str], suffix: Option<&str>) -> String {
    transform(src, &opts(exclude, suffix)).unwrap().code
}

fn body(code: &str) -> &str {
    code.strip_prefix("/* taintflow:transformed */").unwrap()
}

/// The identifiers of `code` outside string literals (a rough tokenizer,
/// enough for the generated code: no regex literals, no templates).
fn idents(code: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in code.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `name` is declared at the top level of `with` as `renamed`, and the
/// identifiers of `with` are those of `without` with some `name` renamed
/// (local bindings of the same name in helpers stay).
fn renamed_everywhere(without: &str, with: &str, name: &str, renamed: &str) {
    let count = |code: &str, n: &str| idents(code).iter().filter(|i| *i == n).count();
    assert!(count(without, name) > 0, "{name} not in {without}");
    assert!(
        [format!("function {renamed}("), format!("var {renamed}"), format!(",{renamed}"), format!("const {renamed}")].iter().any(|d| with.contains(d)),
        "{renamed} not declared in {with}"
    );
    assert_eq!(count(with, name) + count(with, renamed), count(without, name), "{name}/{renamed} in {with}");
}

#[test]
fn feature_is_listed() {
    assert!(FEATURES.contains(&"isolate-helpers"));
}

/// Helpers get the suffix at their declaration and every reference; the
/// source's top-level names stay.
#[test]
fn spec_vector_helpers_and_user_names() {
    let src = "var {a, ...rest} = o; function q({b, ...c}) { return c } var t = String.raw`x`;";
    for exclude in [&[][..], ALL3] {
        let without = run(src, exclude, None);
        let with = run(src, exclude, Some("$sfx"));
        for h in ["_object_without_properties", "_object_without_properties_loose", "_tagged_template_literal", "_templateObject"] {
            assert!(with.contains(&format!("function {h}$sfx(")), "{h}: {with}");
            renamed_everywhere(&without, &with, h, &format!("{h}$sfx"));
        }
        for u in ["var a=", "rest=", "function q(", "var t="] {
            assert!(with.contains(u), "{u}: {with}");
        }
        // Nothing else changed.
        assert_eq!(with.replace("$sfx", ""), without);
    }
}

/// A user binding named like a helper keeps its name and its `const`; the
/// helpers avoid it.
#[test]
fn spec_vector_user_name_like_a_helper() {
    let src = "const _object_without_properties = 1; function f({k, ...r}) { return r }";
    let with = run(src, ALL3, Some("$sfx"));
    assert!(body(&with).contains("const _object_without_properties=1;"), "{with}");
    assert!(with.contains("function _object_without_properties1$sfx("), "{with}");
    let full = run(src, &[], Some("$sfx"));
    assert!(body(&full).contains("var _object_without_properties=1;"), "{full}");
    // A user name that is a helper name with the suffix: the helper takes the next one.
    let src = "var _class_call_check$h1 = 1; class A {}";
    let with = run(src, &[], Some("$h1"));
    assert!(with.contains("function _class_call_check2$h1(") && with.contains("var _class_call_check$h1=1;"), "{with}");
    renamed_everywhere(&run(src, &[], None), &with, "_class_call_check", "_class_call_check2$h1");
}

/// The answer on `_t<n>`: the memo variables of `a op= b` at the top level
/// are suffixed too, as are lowering temporaries such as `_this`.
#[test]
fn compound_assignment_temporaries() {
    let src = "var f = () => this; a.b += 1;";
    let out = run(src, &[], Some("$sfx"));
    assert!(body(&out).starts_with("var _this$sfx=this,_t1$sfx;var f=function f(){return _this$sfx;};"), "{out}");
    renamed_everywhere(&run(src, &[], None), &out, "_t1", "_t1$sfx");
    // Inside functions they are not top-level: unchanged.
    let src = "function g() { a.b += 1 }";
    assert_eq!(run(src, &[], Some("$sfx")), run(src, &[], None));
    // Without lowering: the only generated bindings.
    let mut o = opts(&[], Some("$sfx"));
    o.lowering = Lowering::None;
    let out = transform("var x = 1; a.b += 1; x += 2;", &o).unwrap().code;
    assert!(body(&out).starts_with("var x=1,_t1$sfx;"), "{out}");
    assert!(!idents(&out).contains(&"_t1".to_string()), "{out}");
    // A user name taken: the next number.
    let out = transform("var _t1$sfx = 0; a.b += 1; function g() { a.b += 1 }", &o).unwrap().code;
    assert!(body(&out).starts_with("var _t1$sfx=0,_t2$sfx;"), "{out}");
    assert!(out.contains("function g(){var _t3;"), "{out}");
}

/// Lowering temporaries of top-level statements, with and without block
/// scoping kept; a declaration that mixes user and generated bindings stays
/// lexical.
#[test]
fn lowering_temporaries() {
    let src = "const [x1, y1] = arr; for (const v of w) f(v); let z = o?.p?.q;";
    let out = run(src, ALL3, Some("$h1"));
    for t in ["_arr", "_iterator", "_step", "_iteratorNormalCompletion", "_didIteratorError", "_iteratorError", "_o_p", "_o", "_sliced_to_array"] {
        renamed_everywhere(&run(src, ALL3, None), &out, t, &format!("{t}$h1"));
    }
    assert!(body(&out).contains("const _arr$h1=__rt.intercept({type:\"CallExpression\",callee:()=>new __rt.Identifier(()=>_sliced_to_array$h1)"), "{out}");
    assert!(body(&out).contains("let z="), "{out}");
    // Block-scoped bindings of the source hoisted to the top level by full
    // lowering are not top-level bindings of the source.
    let src = "{ let i = 1; var w = 2; f(i, w); }";
    assert_eq!(body(&run(src, &[], Some("$h1"))), "{var i$h1=1;var w=2;__rt.intercept({type:\"CallExpression\",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>i$h1),new __rt.Identifier(()=>w)]}).value;}");
    // Kept as a block `let`: not top-level, unchanged.
    assert_eq!(run(src, ALL3, Some("$h1")), run(src, ALL3, None));
}

/// Helpers referenced from nested functions, classes and closures.
#[test]
fn nested_references() {
    let src = "function outer() { class B {} return () => { class C { m() { return [...arguments] } } return [new B(), new C(), function () { var {a, ...r} = o; return r }] } }\n\
               var k = class extends Array {}; label: for (var i in o) { (function () { var t = `${i}` })() }";
    for exclude in [&[][..], ALL3] {
        let without = run(src, exclude, None);
        let with = run(src, exclude, Some("$h"));
        for h in ["_class_call_check", "_object_without_properties", "_inherits", "_call_super", "_create_class", "_wrap_native_super"] {
            renamed_everywhere(&without, &with, h, &format!("{h}$h"));
        }
        assert_eq!(with.replace("$h", ""), without);
        for u in ["function outer(", "label:", "var k="] {
            assert!(with.contains(u), "{u}: {with}");
        }
    }
}

/// A suffixed name that would be a reserved word takes the next number.
#[test]
fn reserved_results_are_skipped() {
    assert_eq!(body(&run("{ let i = 1; i; }", &[], Some("f"))), "{var i2f=1;i2f;}");
    assert_eq!(body(&run("{ let i = 1; i; }", &[], Some("n"))), "{var i2n=1;i2n;}");
    assert_eq!(body(&run("{ let ev = 1; ev; }", &[], Some("al"))), "{var ev2al=1;ev2al;}");
}

/// Modules: ignored (the option is still validated).
#[test]
fn modules_are_unchanged() {
    let src = "class A {} var {a, ...r} = o; export { A };";
    let mut o = opts(ALL3, Some("$h1"));
    o.source_type = SourceType::Module;
    let with = transform(src, &o).unwrap().code;
    o.helper_suffix = None;
    assert_eq!(with, transform(src, &o).unwrap().code);
    o.helper_suffix = Some("-".into());
    assert!(matches!(transform(src, &o), Err(Error::Transform(_))));
}

/// Already transformed input is not instrumented again, but lowering adds
/// helpers: they get the suffix.
#[test]
fn already_transformed_input() {
    let out = run("/* taintflow:transformed */ class A {}", &[], Some("$h"));
    assert!(body(&out).starts_with("function _class_call_check$h(instance,Constructor){if(!(instance instanceof Constructor))"), "{out}");
    assert!(out.ends_with("_class_call_check$h(this,A);};"), "{out}");
}

#[test]
fn invalid_suffixes() {
    for s in ["", " ", "a-b", "$h.1", "\\u0041", "a\u{2028}"] {
        match transform("a", &opts(&[], Some(s))) {
            Err(Error::Transform(m)) => {
                assert_eq!(m, format!("invalid helper suffix {s:?}: not a string of identifier characters"))
            }
            other => panic!("{s:?}: {other:?}"),
        }
    }
    for s in ["$h1", "_", "1", "é", "$", "\u{200c}"] {
        assert!(transform("class A {}", &opts(&[], Some(s))).is_ok(), "{s:?}");
    }
}

/// Without the option nothing changes; with it, a program with no generated
/// top-level binding is unchanged.
#[test]
fn no_generated_bindings() {
    for src in ["var a = b.c; function f() { var {x, ...y} = z; return y }", "let a = 1; const b = () => a;"] {
        assert_eq!(run(src, ALL3, Some("$h1")).contains("$h1"), src.starts_with("var"), "{src}");
    }
    let src = "var a = b.c; f(a);";
    assert_eq!(run(src, &[], Some("$h1")), run(src, &[], None));
}

/// With a possible direct `eval`, bindings of the source hoisted out of a
/// block keep their names (the evaluated code may name them); generated
/// bindings still get the suffix.
#[test]
fn eval_keeps_hoisted_source_bindings() {
    let src = "{ let i = 1; console.log(eval(\"i\")) } class A {} var f = () => this;";
    let out = run(src, &[], Some("$h"));
    assert!(body(&out).contains("{var i=1;"), "{out}");
    for g in ["_class_call_check", "_this"] {
        renamed_everywhere(&run(src, &[], None), &out, g, &format!("{g}$h"));
    }
    // Without `eval` in the text: suffixed.
    let out = run("{ let i = 1; console.log(i) }", &[], Some("$h"));
    assert!(body(&out).starts_with("{var i$h=1;"), "{out}");
}
