//! `a op= b` → `a = a op b` (reference: `harness/reference/plugin-transform-assignments.js`).
//! Expected strings checked against Babel 7.29.7 with only the assignments plugin
//! (temp names and `var` placement differ: Babel derives names from the node and
//! may declare in a block scope; we declare at the top of the function/program).

use taintflow_transform::test_util::{assign_module_str, assign_str, taint_str};

/// Renames generated temporaries (`_t<digits>`) to `_t1…` in order of appearance.
fn norm(s: impl AsRef<str>) -> String {
    let s = s.as_ref();
    let mut map: Vec<String> = vec![];
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, map: &mut Vec<String>| {
        let is_temp = word.len() > 2 && word.starts_with("_t") && word[2..].bytes().all(|b| b.is_ascii_digit());
        if is_temp {
            let i = map.iter().position(|w| w == word).unwrap_or_else(|| {
                map.push(word.clone());
                map.len() - 1
            });
            out.push_str(&format!("_t{}", i + 1));
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            word.push(c);
        } else {
            flush(&mut word, &mut out, &mut map);
            out.push(c);
        }
    }
    flush(&mut word, &mut out, &mut map);
    out
}

/// `norm(assign_str(src))` with SWC's cosmetic `;` before `}` dropped (Babel omits it).
fn a(src: &str) -> String {
    norm(assign_str(src).replace(";}", "}"))
}

// ---- cases ----
#[test] fn ident()            { assert_eq!(assign_str("x+=1"), "x=x+1"); }
#[test] fn static_member()    { assert_eq!(assign_str("var o;o.p+=1"), "var o;o.p=o.p+1"); }       // o — константный биндинг
#[test] fn memo_object()      { assert_eq!(norm(assign_str("f().p+=1")), "var _t1;(_t1=f()).p=_t1.p+1"); }
#[test] fn memo_computed()    { assert_eq!(norm(assign_str("var o;o[k()]*=2")), "var o,_t1;o[_t1=k()]=o[_t1]*2"); }
#[test] fn reassigned_is_not_static() { assert!(assign_str("var o;o=1;o.p+=1").contains("=o)")); }
#[test] fn builtin_global_static() { assert_eq!(assign_str("Math.x+=1"), "Math.x=Math.x+1"); }
#[test] fn logical_ops_untouched() { assert_eq!(assign_str("a||=b"), "a||=b"); } // в v1 до них дойдёт уже понижённый код

// ---- operators ----
#[test] fn all_operators() {
    for op in ["+", "-", "*", "/", "%", "<<", ">>", ">>>", "|", "^", "&"] {
        assert_eq!(assign_str(&format!("x{op}=1")), format!("x=x{op}1"), "op {op}");
    }
}
// Babel's _ASSIGNMENT_OPERATORS has no `**=`: left as is.
#[test] fn exp_untouched()    { assert_eq!(assign_str("x**=2"), "x**=2"); }
#[test] fn and_or_nullish_untouched() {
    assert_eq!(assign_str("a&&=b"), "a&&=b");
    assert_eq!(assign_str("a??=b"), "a??=b");
}
#[test] fn plain_assign_untouched() { assert_eq!(assign_str("var o;f().p=1"), "var o;f().p=1"); }
#[test] fn rhs_precedence()   { assert_eq!(assign_str("x*=a+b"), "x=x*(a+b)"); }
#[test] fn rhs_sequence()     { assert_eq!(assign_str("x+=(a,b)"), "x=x+(a,b)"); }

// ---- is_static ----
#[test] fn unbound_non_global_memoized() { assert_eq!(a("o.p+=1"), "var _t1;(_t1=o).p=_t1.p+1"); }
#[test] fn window_not_builtin() { assert_eq!(a("window.p+=1"), "var _t1;(_t1=window).p=_t1.p+1"); }
#[test] fn context_variables_static() {
    assert_eq!(a("undefined.p+=1"), "undefined.p=undefined.p+1");
    assert_eq!(a("arguments.p+=1"), "arguments.p=arguments.p+1");
    assert_eq!(a("function f(){arguments.p+=1}"), "function f(){arguments.p=arguments.p+1}");
    assert_eq!(a("NaN.p+=1"), "NaN.p=NaN.p+1");
}
#[test] fn this_static()      { assert_eq!(a("this.p+=1"), "this.p=this.p+1"); }
#[test] fn super_static()     { assert_eq!(a("class A extends B{m(){super.p+=1}}"), "class A extends B{m(){super.p=super.p+1}}"); }
#[test] fn super_computed()   { assert_eq!(a("class A extends B{m(){super[k()]+=1}}"), "class A extends B{m(){var _t1;super[_t1=k()]=super[_t1]+1}}"); }
#[test] fn literal_key_memoized() { assert_eq!(a("var o;o[1]+=1"), "var o,_t1;o[_t1=1]=o[_t1]+1"); }
#[test] fn string_key_memoized()  { assert_eq!(a("var o;o['x']+=1"), "var o,_t1;o[_t1=\"x\"]=o[_t1]+1"); }
#[test] fn static_computed()  { assert_eq!(a("var o,k;o[k]+=1"), "var o,k;o[k]=o[k]+1"); }
#[test] fn member_object_memoized() { assert_eq!(a("var a;a.b.c+=1"), "var a,_t1;(_t1=a.b).c=_t1.c+1"); }
#[test] fn both_memoized()    { assert_eq!(a("o.p[q]+=1"), "var _t1,_t2;(_t1=o.p)[_t2=q]=_t1[_t2]+1"); }
#[test] fn paren_lhs()        { assert_eq!(a("(a.b).c+=1"), "var _t1;(_t1=a.b).c=_t1.c+1"); }

// ---- constant bindings ----
#[test] fn var_init_const()   { assert_eq!(a("var o=1;o.p+=1"), "var o=1;o.p=o.p+1"); }
#[test] fn let_const()        { assert_eq!(a("let o;o.p+=1"), "let o;o.p=o.p+1"); }
#[test] fn param_const()      { assert_eq!(a("function h(o){o.p+=1}"), "function h(o){o.p=o.p+1}"); }
#[test] fn param_reassigned() { assert_eq!(a("function h(o){o=2;o.p+=1}"), "function h(o){var _t1;o=2;(_t1=o).p=_t1.p+1}"); }
#[test] fn param_redeclared() { assert_eq!(a("function h(o){var o;o.p+=1}"), "function h(o){var o,_t1;(_t1=o).p=_t1.p+1}"); }
#[test] fn duplicate_params() { assert_eq!(a("function f(o,o){o.p+=1}"), "function f(o,o){var _t1;(_t1=o).p=_t1.p+1}"); }
#[test] fn var_redeclared()   { assert_eq!(a("var o;var o;o.p+=1"), "var o,_t1;var o;(_t1=o).p=_t1.p+1"); }
#[test] fn fn_and_var()       { assert_eq!(a("function o(){}var o;o.p+=1"), "var _t1;function o(){}var o;(_t1=o).p=_t1.p+1"); }
#[test] fn catch_param_const(){ assert_eq!(a("try{}catch(o){o.p+=1}"), "try{}catch(o){o.p=o.p+1}"); }
#[test] fn fn_expr_name_const(){ assert_eq!(a("(function g(){g.p+=1})"), "(function g(){g.p=g.p+1})"); }
#[test] fn class_decl_const() { assert_eq!(a("class C{}C.p+=1"), "class C{}C.p=C.p+1"); }
#[test] fn shadowed_inner_reassign() { assert_eq!(a("let o=1;{let o=2;o=3}o.p+=1"), "let o=1;{let o=2;o=3}o.p=o.p+1"); }
#[test] fn violations() {
    for src in [
        "var o;[o]=x;o.p+=1",
        "var o;({a:o=1}=x);o.p+=1",
        "var o;({o}=x);o.p+=1",
        "var o;[...o]=x;o.p+=1",
        "var o;o++;o.p+=1",
        "var o;--o;o.p+=1",
        "var o;delete o;o.p+=1",
        "var o;for(o of x);o.p+=1",
        "let o;for(o in x);o.p+=1",
        "var o;function f(){o=1}o.p+=1",
        "var o;o||=1;o.p+=1",
        "var o;o+=1;o.p+=1",
        "var o;o**=1;o.p+=1",
        "var o;(o)=1;o.p+=1",
        "var o;o.p+=1;var o",
    ] {
        assert!(a(src).contains("(_t1=o).p=_t1.p+1"), "{src} → {}", a(src));
    }
}
// Babel `isInitInLoop`: var in for-in/of head, or var-with-init / function
// declaration in a loop body, is not constant.
#[test] fn for_var_of_not_const()   { assert_eq!(a("for(var o of x){o.p+=1}"), "var _t1;for(var o of x){(_t1=o).p=_t1.p+1}"); }
#[test] fn for_let_of_const()       { assert_eq!(a("for(let o of x){o.p+=1}"), "for(let o of x){o.p=o.p+1}"); }
#[test] fn var_init_in_loop_body()  { assert_eq!(a("for(;;){var o=1;o.p+=1}"), "var _t1;for(;;){var o=1;(_t1=o).p=_t1.p+1}"); }
#[test] fn var_no_init_in_loop_body(){ assert_eq!(a("while(1){var o;o.p+=1}"), "while(1){var o;o.p=o.p+1}"); }
#[test] fn var_in_for_init_const()  { assert_eq!(a("for(var o=0;;)o.p+=1"), "for(var o=0;;)o.p=o.p+1"); }
#[test] fn fn_decl_in_loop_body()   { assert_eq!(a("while(1){function o(){}o.p+=1}"), "var _t1;while(1){function o(){}(_t1=o).p=_t1.p+1}"); }
#[test] fn loop_reset_by_function() { assert_eq!(a("for(;;){(function(){var o=1;o.p+=1})}"), "for(;;){(function(){var o=1;o.p=o.p+1})}"); }

// ---- placement ----
#[test] fn after_directive()  { assert_eq!(a("function g(){'use strict';f().p+=1}"), "function g(){\"use strict\";var _t1;(_t1=f()).p=_t1.p+1}"); }
#[test] fn program_directive(){ assert_eq!(a("'use strict';f().p+=1"), "\"use strict\";var _t1;(_t1=f()).p=_t1.p+1"); }
#[test] fn in_block_goes_to_function() { assert_eq!(a("function g(){if(1){f().p+=1}}"), "function g(){var _t1;if(1){(_t1=f()).p=_t1.p+1}}"); }
#[test] fn arrow_expr_body()  { assert_eq!(a("x=()=>f().p+=1"), "x=()=>{var _t1;return(_t1=f()).p=_t1.p+1}"); }
#[test] fn arrow_block_body() { assert_eq!(a("x=()=>{f().p+=1}"), "x=()=>{var _t1;(_t1=f()).p=_t1.p+1}"); }
#[test] fn method()           { assert_eq!(a("class A{m(){f().p+=1}}"), "class A{m(){var _t1;(_t1=f()).p=_t1.p+1}}"); }
#[test] fn class_field_to_outer(){ assert_eq!(a("class A{x=f().p+=1}"), "var _t1;class A{x=(_t1=f()).p=_t1.p+1}"); }
#[test] fn getter_setter()    {
    assert_eq!(a("o={get a(){f().p+=1},set a(v){g().q+=v}}"),
        "o={get a(){var _t1;(_t1=f()).p=_t1.p+1},set a(v){var _t2;(_t2=g()).q=_t2.q+v}}");
}
#[test] fn ctor()             { assert_eq!(a("class A{constructor(){f().p+=1}}"), "class A{constructor(){var _t1;(_t1=f()).p=_t1.p+1}}"); }
#[test] fn param_default_to_outer() { assert_eq!(a("function h(a=f().p+=1){}"), "var _t1;function h(a=(_t1=f()).p=_t1.p+1){}"); }
#[test] fn nested_in_rhs()    { assert_eq!(a("f().p+=g().q+=1"), "var _t1,_t2;(_t1=f()).p=_t1.p+((_t2=g()).q=_t2.q+1)"); }
#[test] fn nested_in_object() { assert_eq!(a("(a+=1).p+=2"), "var _t1;(_t1=a=a+1).p=_t1.p+2"); }
#[test] fn in_expression()    { assert_eq!(a("x=(o.p+=1)"), "var _t1;x=(_t1=o).p=_t1.p+1"); }

// ---- modules ----
// Babel: imports are not constant (`kind === "module"`), except namespaces.
#[test] fn imports() {
    assert_eq!(norm(assign_module_str("import a from'm';import*as ns from'm';import{b}from'm';a.p+=1;ns.p+=1;b.p+=1")),
        "var _t1,_t2;import a from\"m\";import*as ns from\"m\";import{b}from\"m\";(_t1=a).p=_t1.p+1;ns.p=ns.p+1;(_t2=b).p=_t2.p+1");
}
#[test] fn export_var_const() { assert_eq!(assign_module_str("export var o;o.p+=1"), "export var o;o.p=o.p+1"); }
#[test] fn module_directive() {
    assert_eq!(norm(assign_module_str("'use strict';import x from'm';f().p+=1")),
        "\"use strict\";var _t1;import x from\"m\";(_t1=f()).p=_t1.p+1");
}

// ---- temp names never collide with user names ----
#[test] fn temp_avoids_user_names() {
    let out = assign_str("var _t1,_t2;f().p+=1");
    assert!(!out.contains("_t1=f()") && !out.contains("_t2=f()"), "{out}");
    assert!(out.starts_with("var _t1,_t2,_t3;(_t3=f()).p=_t3.p+1"), "{out}");
}

// ---- taint_str runs assignments first (Babel reference, refTaintOnly) ----
#[test] fn taint_after_assignments() {
    assert_eq!(taint_str("var x;x+=1"),
        "/* taintflow:transformed */var x;x=taintflow.intercept({type:\"BinaryExpression\",operator:\"+\",left:()=>new taintflow.Identifier(()=>x),right:()=>new taintflow.RValue(1)}).value;");
}
#[test] fn taint_after_memo() {
    // Babel reference with `_f` renamed to `_t1`.
    assert_eq!(norm(taint_str("f().p+=1")),
        r#"/* taintflow:transformed */var _t1;taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.RValue(_t1=taintflow.intercept({type:"CallExpression",callee:()=>new taintflow.Identifier(()=>f),arguments:()=>[]}).value),property:()=>new taintflow.RValue("p")}).value=taintflow.intercept({type:"BinaryExpression",operator:"+",left:()=>taintflow.intercept({type:"MemberExpression",object:()=>new taintflow.Identifier(()=>_t1),property:()=>new taintflow.RValue("p")}),right:()=>new taintflow.RValue(1)}).value;"#);
}
// The marker stays first when a `var` is inserted at the program top.
#[test] fn marker_before_inserted_var() {
    let out = taint_str("/* c */f().p+=1");
    assert!(out.starts_with("/* taintflow:transformed *//* c */var _t1;"), "{out}");
    assert_eq!(taint_str(&out), out);
}
#[test] fn nested_parens_lhs() { assert_eq!(a("var o;((o)).p+=1"), "var o;o.p=o.p+1"); assert_eq!(a("((x))+=1"), "x=x+1"); }
