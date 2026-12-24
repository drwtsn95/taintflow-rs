//! Port of taintflow-babel-plugin-transform/test/nodes/*.spec.ts (Member, Call,
//! New, Binary, Logical, Unary) plus edge cases. Expected strings come from the
//! Babel reference (`harness/reference/babel-ref.js`, `refTaintOnly`, script).

use taintflow_transform::test_util::taint_str;

const M: &str = "/* taintflow:transformed */";

/// `taint_str(s)` without the marker and the trailing `;`.
fn body(src: &str) -> String {
    let out = taint_str(src);
    let rest = out
        .strip_prefix(M)
        .unwrap_or_else(|| panic!("no marker in {out:?}"));
    rest.strip_suffix(';').unwrap_or(rest).to_string()
}

fn id(x: &str) -> String {
    format!("new taintflow.Identifier(()=>{x})")
}
fn rv(x: &str) -> String {
    format!("new taintflow.RValue({x})")
}
fn member(obj: &str, prop: &str) -> String {
    format!(r#"taintflow.intercept({{type:"MemberExpression",object:()=>{obj},property:()=>{prop}}})"#)
}

// ---- MemberExpression.spec.ts ----

#[test]
fn member_dot() {
    assert_eq!(
        body("foo.bar"),
        r#"taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>foo),property:()=>new taintflow.RValue("bar")}).value"#
    );
}

#[test]
fn member_computed_identifier() {
    assert_eq!(body("foo[key]"), format!("{}.value", member(&id("foo"), &id("key"))));
}

#[test]
fn member_computed_literal() {
    assert_eq!(body("a[0]"), format!("{}.value", member(&id("a"), &rv("0"))));
}

#[test]
fn member_chain_nested_not_double_wrapped() {
    assert_eq!(
        body("a.b.c"),
        format!("{}.value", member(&member(&id("a"), &rv(r#""b""#)), &rv(r#""c""#)))
    );
}

#[test]
fn member_parenthesized_object() {
    assert_eq!(body("(a).b"), format!("{}.value", member(&id("a"), &rv(r#""b""#))));
}

// ---- CallExpression.spec.ts ----

#[test]
fn call_no_args() {
    assert_eq!(
        body("foo()"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>foo),arguments:()=>[]}).value"#
    );
}

#[test]
fn call_identifier_and_rvalue_args() {
    assert_eq!(
        body(r#"foo(identifier, "rvalue")"#),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>foo),arguments:()=>[new taintflow.Identifier(()=>identifier),new taintflow.RValue("rvalue")]}).value"#
    );
}

#[test]
fn call_nested_member_not_double_wrapped() {
    assert_eq!(
        body("x.y(1)"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>x),property:()=>new taintflow.RValue("y")}),arguments:()=>[new taintflow.RValue(1)]}).value"#
    );
}

#[test]
fn call_parenthesized_member_callee() {
    assert_eq!(body("(a.b)(1)"), body("a.b(1)"));
}

#[test]
fn call_nested_call_arg_not_double_wrapped() {
    assert_eq!(
        body("f(g(x))"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>f),arguments:()=>[taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>g),arguments:()=>[new taintflow.Identifier(()=>x)]})]}).value"#
    );
}

#[test]
fn call_user_value_property_is_still_intercepted() {
    assert_eq!(
        body("f(x.value)"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>f),arguments:()=>[taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>x),property:()=>new taintflow.RValue("value")})]}).value"#
    );
}

#[test]
fn call_sequence_callee_is_rvalue() {
    assert_eq!(
        body("(0,a.b)()"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.RValue((0,taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>a),property:()=>new taintflow.RValue("b")}).value)),arguments:()=>[]}).value"#
    );
}

#[test]
fn call_sequence_arg_keeps_parens() {
    assert_eq!(
        body("f((a,b))"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>f),arguments:()=>[new taintflow.RValue((a,b))]}).value"#
    );
}

#[test]
fn call_iife_callee() {
    assert_eq!(
        body("(function(){})()"),
        r#"taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.RValue(function(){}),arguments:()=>[]}).value"#
    );
}

#[test]
fn call_undefined_is_identifier() {
    assert!(body("f(undefined)").contains("arguments:()=>[new taintflow.Identifier(()=>undefined)]"));
}

#[test]
fn this_is_rvalue() {
    assert!(body("f(this)").contains("new taintflow.RValue(this)"));
}

#[test]
#[should_panic(expected = "is not Expression")]
fn call_spread_argument_is_error() {
    taint_str("f(...a)");
}

// ---- NewExpression.spec.ts ----

#[test]
fn new_with_parens() {
    assert_eq!(
        body("new Foo()"),
        r#"taintflow.intercept({type:"NewExpression",callee:()=>new taintflow.Identifier(()=>Foo),arguments:()=>[]}).value"#
    );
}

#[test]
fn new_without_parens() {
    assert_eq!(body("new Foo"), body("new Foo()"));
}

#[test]
fn new_member_callee() {
    assert_eq!(
        body("new a.B(c)"),
        r#"taintflow.intercept({type:"NewExpression",callee:()=>taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>a),property:()=>new taintflow.RValue("B")}),arguments:()=>[new taintflow.Identifier(()=>c)]}).value"#
    );
}

// ---- BinaryExpression.spec.ts ----

#[test]
fn binary_has_operator_before_operands() {
    assert!(body("a+b").starts_with(r#"taintflow.intercept({type:"BinaryExpression",operator:"+",left:"#));
}

#[test]
fn binary_literals() {
    assert_eq!(
        body("2 + 2"),
        r#"taintflow.intercept({type:"BinaryExpression",operator:"+",left:()=>new taintflow.RValue(2),right:()=>new taintflow.RValue(2)}).value"#
    );
}

#[test]
fn binary_instanceof() {
    assert_eq!(
        body("eval instanceof Function"),
        r#"taintflow.intercept({type:"BinaryExpression",operator:"instanceof",left:()=>new taintflow.Identifier(()=>eval),right:()=>new taintflow.Identifier(()=>Function)}).value"#
    );
}

#[test]
fn binary_in() {
    assert_eq!(
        body("a in b"),
        r#"taintflow.intercept({type:"BinaryExpression",operator:"in",left:()=>new taintflow.Identifier(()=>a),right:()=>new taintflow.Identifier(()=>b)}).value"#
    );
}

#[test]
fn binary_in_assignment_rhs() {
    assert_eq!(
        body("a=b+c"),
        r#"a=taintflow.intercept({type:"BinaryExpression",operator:"+",left:()=>new taintflow.Identifier(()=>b),right:()=>new taintflow.Identifier(()=>c)}).value"#
    );
}

// ---- LogicalExpression.spec.ts ----

#[test]
fn logical_and() {
    assert_eq!(
        body("true && false"),
        r#"taintflow.intercept({type:"LogicalExpression",operator:"&&",left:()=>new taintflow.RValue(true),right:()=>new taintflow.RValue(false)}).value"#
    );
}

#[test]
fn logical_or_and_nullish() {
    assert!(body("a||b").starts_with(r#"taintflow.intercept({type:"LogicalExpression",operator:"||","#));
    assert!(body("a??b").starts_with(r#"taintflow.intercept({type:"LogicalExpression",operator:"??","#));
}

// ---- UnaryExpression.spec.ts ----

#[test]
fn unary_typeof() {
    assert_eq!(
        body("typeof Function"),
        r#"taintflow.intercept({type:"UnaryExpression",operator:"typeof",argument:()=>new taintflow.Identifier(()=>Function)}).value"#
    );
}

#[test]
fn unary_minus_literal() {
    assert_eq!(
        body("-1"),
        r#"taintflow.intercept({type:"UnaryExpression",operator:"-",argument:()=>new taintflow.RValue(1)}).value"#
    );
}

#[test]
fn unary_void_and_bang() {
    assert!(body("void 0").starts_with(r#"taintflow.intercept({type:"UnaryExpression",operator:"void",argument:()=>new taintflow.RValue(0)}"#));
    assert!(body("!a").starts_with(r#"taintflow.intercept({type:"UnaryExpression",operator:"!",argument:()=>new taintflow.Identifier(()=>a)}"#));
}

#[test]
fn unary_delete_member() {
    assert_eq!(
        body("delete a.b"),
        format!(
            r#"taintflow.intercept({{type:"UnaryExpression",operator:"delete",argument:()=>{}}}).value"#,
            member(&id("a"), &rv(r#""b""#))
        )
    );
}

// ---- assignment / update / for-in targets ----

#[test]
fn assignment_target_member() {
    assert!(body("a.b=c").ends_with(").value=c"));
    assert_eq!(body("a.b=c"), format!("{}.value=c", member(&id("a"), &rv(r#""b""#))));
}

#[test]
fn assignment_target_parenthesized_member() {
    assert_eq!(body("(a.b)=c"), body("a.b=c"));
}

#[test]
fn update_target_member() {
    assert_eq!(body("a.b++"), format!("{}.value++", member(&id("a"), &rv(r#""b""#))));
}

#[test]
fn for_in_target_member() {
    assert_eq!(
        taint_str("for (a.b in o);"),
        format!("{M}for({}.value in o);", member(&id("a"), &rv(r#""b""#)))
    );
}

// ---- untouched ----

#[test]
fn identifier_untouched() {
    assert_eq!(body("x"), "x");
}

#[test]
fn optional_chain_untouched() {
    assert_eq!(body("a?.b"), "a?.b");
}

// ---- marker ----

#[test]
fn marker_first() {
    assert!(taint_str("x").starts_with("/* taintflow:transformed */"));
    assert_eq!(taint_str("x"), "/* taintflow:transformed */x;");
}

#[test]
fn marker_on_empty_program() {
    assert_eq!(taint_str(""), "/* taintflow:transformed */");
}

#[test]
fn marker_before_user_comment() {
    assert_eq!(taint_str("// hi\nx"), "/* taintflow:transformed */// hi\nx;");
}

#[test]
fn already_transformed_is_left_alone() {
    assert_eq!(taint_str("/* taintflow:transformed */x.y"), "/* taintflow:transformed */x.y;");
    assert_eq!(
        taint_str("a=1;/* taintflow:transformed */x.y"),
        "a=1;/* taintflow:transformed */x.y;"
    );
    // A marker after the last statement is not a leading comment in Babel.
    assert!(taint_str("x.y/* taintflow:transformed */").contains("intercept"));
}

#[test]
fn optional_chain_inner_parts_intercepted() {
    assert_eq!(body("a.b?.c"), format!("{}.value?.c", member(&id("a"), &rv(r#""b""#))));
    assert_eq!(body("a?.b(x.y)"), format!("a?.b({}.value)", member(&id("x"), &rv(r#""y""#))));
}

#[test]
fn parenthesized_identifier_assignment_target() {
    assert_eq!(body("(a)=1"), "a=1");
}

#[test]
fn intercept_call_carries_original_span() {
    use swc_core::common::{Spanned, BytePos};
    use swc_core::ecma::ast::{Expr, Program, Stmt};
    // Checked through the library directly: the outer `.value` member and the
    // `intercept(...)` call both carry the span of `foo.bar` (bytes 1..8).
    let (program, _) = taintflow_transform::test_util::taint_program("foo.bar");
    let Program::Script(s) = program else { panic!() };
    let Stmt::Expr(es) = &s.body[0] else { panic!() };
    let Expr::Member(m) = &*es.expr else { panic!() };
    assert_eq!((m.span.lo, m.span.hi), (BytePos(1), BytePos(8)));
    assert_eq!(m.obj.span(), m.span);
}
