//! `TaintConfig::assign_location` on code that is not lowered (the
//! assignments pass runs first, as in the pipeline). Expected strings are
//! those of the reference pipeline with the same options (`refTaintOnly`),
//! up to the printer (`;` before `}`).

use taintflow_transform::test_util::{taint_module_str_with, taint_str, taint_str_with};
use taintflow_transform::TaintConfig;

fn assign_location(name: Option<&str>) -> TaintConfig {
    let mut c = match name {
        Some(n) => TaintConfig::with_runtime_name(n).expect("valid name"),
        None => TaintConfig::default(),
    };
    c.assign_location = true;
    c
}

const M: &str = "/* taintflow:transformed */";

fn run(src: &str) -> String {
    let out = taint_str_with(src, &assign_location(Some("__rt")));
    out.strip_prefix(M).unwrap_or_else(|| panic!("no marker: {out}")).to_string()
}

const LOC_PLUS_X: &str = r##"__rt.intercept({type:"BinaryExpression",operator:"+",left:()=>new __rt.Identifier(()=>location),right:()=>new __rt.RValue("#x")}).value"##;

#[test]
fn spec_vector() {
    assert_eq!(
        run("location = u; location += '#x'; function g(location) { location = 1 } window.location = v;"),
        format!(
            r#"__rt.assignLocation(u);__rt.assignLocation({LOC_PLUS_X});function g(location){{location=1;}}__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>window),property:()=>new __rt.RValue("location")}}).value=v;"#
        )
    );
}

#[test]
fn off_by_default() {
    assert!(!TaintConfig::default().assign_location);
    let src = "location = u; location += '#x';";
    assert_eq!(taint_str_with(src, &TaintConfig::default()), taint_str(src));
    let named = TaintConfig::with_runtime_name("__rt").unwrap();
    assert!(!named.assign_location);
    assert_eq!(
        taint_str_with(src, &named),
        format!("{M}location=u;location={LOC_PLUS_X};")
    );
}

#[test]
fn default_runtime_name() {
    assert_eq!(taint_str_with("location = u", &assign_location(None)), format!("{M}taintflow.assignLocation(u);"));
}

/// The value is instrumented as everywhere else; the call is the value of
/// the assignment expression wherever it is used.
#[test]
fn in_expressions() {
    assert_eq!(run("a = location = x;"), "a=__rt.assignLocation(x);");
    assert_eq!(run("location = a = x;"), "__rt.assignLocation(a=x);");
    assert_eq!(run("(location) = x; ((location)) = y;"), "__rt.assignLocation(x);__rt.assignLocation(y);");
    assert_eq!(run("x = (location = u, 1);"), "x=(__rt.assignLocation(u),1);");
    assert_eq!(run("if (c) location = u; else location = v;"),
        r#"if(__rt.Flow.of(c).release())__rt.assignLocation(u);else __rt.assignLocation(v);"#);
    assert_eq!(
        run("f(location = u);"),
        r#"__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.RValue(__rt.assignLocation(u))]}).value;"#
    );
    assert_eq!(
        run("location = o.href;"),
        r#"__rt.assignLocation(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("href")}).value);"#
    );
    assert_eq!(run("location = location = u;"), "__rt.assignLocation(__rt.assignLocation(u));");
    assert_eq!(run("var f = () => location = u;"), "var f=()=>__rt.assignLocation(u);");
}

/// Every compound operator the assignments pass lowers arrives as
/// `location = location op x`. `**=` and the logical forms are not lowered
/// there (as in the reference; ES5 lowering rewrites them before).
#[test]
fn compound_forms() {
    for op in ["+", "-", "*", "/", "%", "<<", ">>", ">>>", "|", "^", "&"] {
        let out = run(&format!("location {op}= x;"));
        assert_eq!(
            out,
            format!(r#"__rt.assignLocation(__rt.intercept({{type:"BinaryExpression",operator:"{op}",left:()=>new __rt.Identifier(()=>location),right:()=>new __rt.Identifier(()=>x)}}).value);"#),
            "{op}"
        );
    }
    assert_eq!(run("location **= x;"), "location**=x;");
}

/// A bound `location` is an ordinary variable.
#[test]
fn bound_location_is_unchanged() {
    for src in [
        "var location; location = 1;",
        "function f(location) { location = 1 }",
        "function f() { var location; location = 1 }",
        "function location() {} location = 1;",
        "try {} catch (location) { location = 1 }",
        "{ let location; location = 1 }",
        "const f = function location() { location = 1 };",
        "class location {} location = 1;",
    ] {
        assert!(!run(src).contains("assignLocation"), "{src}: {}", run(src));
    }
    assert_eq!(
        run("module.exports = function () { var location; location = 1 }; location = 2;").matches("assignLocation").count(),
        1
    );
    assert!(!taint_module_str_with("import location from 'x'; location = 1;", &assign_location(Some("__rt"))).contains("assignLocation"));
}

/// Member targets are intercepted as usual; other targets are left alone
/// (lowering turns destructuring and `for…of` into plain assignments).
#[test]
fn other_targets_are_unchanged() {
    assert_eq!(
        run("window.location = v; location.href = v; o.location = v;"),
        r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>window),property:()=>new __rt.RValue("location")}).value=v;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>location),property:()=>new __rt.RValue("href")}).value=v;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("location")}).value=v;"#
    );
    for src in ["[location] = a;", "({location} = o);", "location++;", "--location;", "for (location in o);", "for (location of o);", "location ||= x;", "location ??= x;"] {
        assert!(!run(src).contains("assignLocation"), "{src}: {}", run(src));
    }
    assert!(!run("x = location;").contains("assignLocation"));
    assert!(!run("loc = x; Location = x;").contains("assignLocation"));
}

/// No arrow is generated, so the rewrite also applies when the value
/// suspends.
#[test]
fn suspending_value() {
    assert_eq!(run("async function f() { location = await x }"), "async function f(){__rt.assignLocation(await x);}");
    assert_eq!(run("function* g() { location = yield }"), "function*g(){__rt.assignLocation((yield));}");
    assert_eq!(taint_module_str_with("location = await x;", &assign_location(Some("__rt"))), format!("{M}__rt.assignLocation(await x);"));
}

/// With the other options of the profile.
#[test]
fn with_other_options() {
    let mut c = assign_location(Some("__rt"));
    c.strict_descriptions = true;
    c.direct_eval = true;
    let facts_src = "'use strict'; location = eval(s); location = o.p;";
    let out = taintflow_transform::test_util::taint_str_with(facts_src, &c);
    assert_eq!(
        out,
        format!(r#"{M}"use strict";__rt.assignLocation(eval(__rt.prepareEvalStrict(s)));__rt.assignLocation(__rt.intercept({{type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("p"),strict:true}}).value);"#)
    );
}
