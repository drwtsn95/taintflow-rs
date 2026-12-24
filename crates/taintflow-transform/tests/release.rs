//! Release of conditions, import(), idempotence.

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

/// Like `body` but keeps the trailing `;` (an empty-statement loop body).
fn full(src: &str) -> String {
    taint_str(src).strip_prefix(M).expect("marker").to_string()
}

#[test] fn if_()      { assert_eq!(body("if(a){}"), "if(taintflow.Flow.of(a).release()){}"); }
#[test] fn cond()     { assert_eq!(body("x=a?b:c"), "x=taintflow.Flow.of(a).release()?b:c"); }
#[test] fn while_()   { assert_eq!(full("while(a);"), "while(taintflow.Flow.of(a).release());"); }
#[test] fn do_while() { assert_eq!(body("do;while(a)"), "do;while(taintflow.Flow.of(a).release())"); }
#[test] fn for_()     { assert_eq!(full("for(;a;);"), "for(;taintflow.Flow.of(a).release(););"); }
#[test] fn for_no_test() { assert_eq!(full("for(;;);"), "for(;;);"); }
#[test] fn switch_()  { assert_eq!(body("switch(d){case v:break;default:}"),
  "switch(taintflow.Flow.of(d).release()){case taintflow.Flow.of(v).release():break;default:}"); }
#[test] fn release_wraps_intercepted() { assert!(body("if(a<b);").starts_with("if(taintflow.Flow.of(taintflow.intercept({type:\"BinaryExpression\"")); }
#[test] fn dynamic_import_not_wrapped() { assert!(body("import(u)").starts_with("import(")); }
#[test] fn dynamic_import_args_visited() { assert!(body("import(a.b)").contains("taintflow.intercept({type:\"MemberExpression\"")); }
#[test] fn already_transformed_is_noop() {
  let once = taint_str("a.b"); assert_eq!(taint_str(&once), once); }
#[test] fn marker_after_directive_is_noop() {
  let src = "/* taintflow:transformed */\"use strict\";a.b;"; assert_eq!(taint_str(src), src); }
