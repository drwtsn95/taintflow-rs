//! Functions declared in blocks of sloppy mode code (Annex B.3.3) with full
//! lowering: the block's binding becomes a `var` of its own, and the
//! function is also a `var` of the enclosing function (or script), assigned
//! where the declaration was. Behaviour (the output run in a VM, compared
//! with the source) is tested by the addon's tests.

use taintflow::{transform, Options, SourceType};

fn opts(source_type: SourceType) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.source_map = false;
    o
}

fn run_as(src: &str, source_type: SourceType) -> String {
    let code = transform(src, &opts(source_type)).unwrap().code;
    code.strip_prefix("/* taintflow:transformed */").unwrap().to_string()
}

fn run(src: &str) -> String {
    run_as(src, SourceType::Script)
}

/// `g()` as instrumented.
fn call(g: &str) -> String {
    format!("__rt.intercept({{type:\"CallExpression\",callee:()=>new __rt.Identifier(()=>{g}),arguments:()=>[]}}).value")
}

#[test]
fn script_and_function() {
    assert_eq!(
        run("{function g(){return 1}} g();"),
        format!("var g;{{var _$g=function g(){{return 1;}};g=_$g;}}{};", call("g"))
    );
    // Unreferenced outside the block: the same.
    assert_eq!(run("{function g(){return 1}}"), "var g;{var _$g=function g(){return 1;};g=_$g;}");
    assert_eq!(
        run("function f(){ {function g(){}} return g }"),
        "function f(){var g;{var _$g=function g(){};g=_$g;}return g;}"
    );
    // After the directives.
    assert_eq!(
        run("function f(){ \"a\"; {function g(){}} }"),
        "function f(){\"a\";var g;{var _$g=function g(){};g=_$g;}}"
    );
}

/// The `var` is assigned where the declaration is evaluated, from the block
/// binding (which the block may have assigned before).
#[test]
fn assigned_in_place() {
    assert_eq!(run("{ g = 2; function g(){} }"), "var g;{var _$g=function g(){};_$g=2;g=_$g;}");
    assert_eq!(
        run("{ function g(){ return h } function h(){} }"),
        "var g,h;{var _$g=function g(){return _$h;};var _$h=function h(){};g=_$g;h=_$h;}"
    );
    // Nested blocks: each declaration assigns the `var` (as engines do).
    assert_eq!(
        run("{ function g(){return 1} { function g(){return 2} } }"),
        "var g;{var _$g=function g(){return 1;};g=_$g;{var _$g1=function g(){return 2;};g=_$g1;}}"
    );
    // In a loop: every iteration.
    let out = run("for (var i = 0; i < 2; i++) { function g(){} }");
    assert!(out.starts_with("var g;for(var i=0;"), "{out}");
    assert!(out.ends_with("{var _$g=function g(){};g=_$g;}"), "{out}");
}

/// Where a `var` would clash with a `let`, `const`, `class` or parameter of
/// an enclosing scope, the function is only the block's; references outside
/// the block do not see it.
#[test]
fn excluded_by_lexical_bindings() {
    assert_eq!(run("let g=0; {function g(){}} g;"), "var g=0;{var g1=function g(){};}g;");
    assert_eq!(
        run("function f(g){ {function g(){}} return g }"),
        "function f(g){{var _$g=function g(){};}return g;}"
    );
    assert_eq!(run("{ let g; {function g(){}} g; } g;"), "{var _$g;{var _$g1=function g(){};}_$g;}g;");
    let out = run("for (let g of [1]) { function g(){} } g;");
    assert!(out.ends_with("var _$g1=function g(){};}g;"), "{out}");
    assert!(!out.contains("var g"), "{out}");
    let out = run("function f(){ class g {} {function g(){}} }");
    assert!(out.ends_with("{var g1=function g(){};}}"), "{out}");
}

/// Strict mode code and modules: as before, the function is only the
/// block's.
#[test]
fn strict_and_modules_unchanged() {
    assert_eq!(run("\"use strict\"; {function g(){}} g;"), "\"use strict\";{var _$g=function _$g(){};}g;");
    assert_eq!(
        run("function f(){ \"use strict\"; {function g(){}} return g }"),
        "function f(){\"use strict\";{var _$g=function _$g(){};}return g;}"
    );
    assert!(!run("class A { m(){ {function g(){}} return g } }").contains("var g"));
    assert_eq!(run_as("{function g(){}} g;", SourceType::Module), "{var _$g=function _$g(){};}g;");
}

/// Left to the engine as before: declarations that are not directly in a
/// block, and functions that refer to their own name.
#[test]
fn kept_declarations() {
    assert_eq!(run("switch (x) { case 1: function g(){} }"), "switch(__rt.Flow.of(x).release()){case __rt.Flow.of(1).release():function g(){}}");
    assert_eq!(run("{ l: function g(){} }"), "{l:function g(){}}");
    assert_eq!(run("if (x) function g(){}"), "if(__rt.Flow.of(x).release())function g(){}");
    assert_eq!(run("{ function g(){ return g } }"), "{function g(){return g;}}");
}

/// Generator and async bodies: the `var` is one of the function's.
#[test]
fn generator_and_async() {
    let out = run("function* q(){ {function g(){}} yield g }");
    assert!(out.contains("var g,_$g;") || out.contains("var _$g,g;"), "{out}");
    assert!(out.contains("_$g=function g(){};g=_$g;"), "{out}");
    let out = run("async function q(){ {function g(){}} await 0; return g }");
    assert!(out.contains("_$g=function g(){};g=_$g;"), "{out}");
}

/// With `helperSuffix`, the source's name keeps its name; the block
/// binding, made by lowering, gets the suffix.
#[test]
fn helper_suffix() {
    let mut o = opts(SourceType::Script);
    o.helper_suffix = Some("$h1".into());
    let code = transform("{function g(){return 1}} g();", &o).unwrap().code;
    assert_eq!(
        code,
        format!("/* taintflow:transformed */var g;{{var _$g$h1=function g(){{return 1;}};g=_$g$h1;}}{};", call("g"))
    );
}

/// Generators and async functions (async lowering made them plain functions
/// before this pass): Annex B does not apply, the function is the block's.
#[test]
fn generators_and_async_functions_are_the_blocks() {
    for src in ["{ function* g(){} } g;", "{ async function g(){} } g;", "{ async function* g(){} } g;"] {
        for exclude in [&[][..], &["block-scoping"]] {
            let mut o = opts(SourceType::Script);
            o.lowering_exclude = exclude.iter().map(|s| s.to_string()).collect();
            let out = transform(src, &o).unwrap().code;
            assert!(!out.contains("var g;") && !out.contains("g=_$g") && !out.contains("{function g("), "{src} {exclude:?}: {out}");
            assert!(out.ends_with("}g;"), "{src}: {out}");
        }
    }
}

/// Where a `let` around the block has the name, references inside the block
/// are to the block's function, also where the resolver bound them to the
/// `let`; with block scoping kept the declaration becomes a `let` (a kept
/// declaration would be hoisted by the engine past the renamed `let`).
#[test]
fn clash_references_inside_the_block() {
    assert_eq!(
        run("function f(){ { let g = 5; { function g(){ return g } } } return g }"),
        "function f(){{var _$g=5;{var _$g1=function g(){return _$g1;};}}return g;}"
    );
    let mut o = opts(SourceType::Script);
    o.lowering_exclude = ["block-scoping".to_string()].into_iter().collect();
    let run_bs = |src: &str| transform(src, &o).unwrap().code;
    assert_eq!(
        run_bs("function f(){ { let g = 5; { function g(){ return g } } } return g }"),
        "/* taintflow:transformed */function f(){{let g1=5;{let _$g=function g(){return _$g;};}}return g;}"
    );
    assert_eq!(run_bs("{ let g = 5; { function g(){} } } g;"), "/* taintflow:transformed */{let g1=5;{let _$g=function g(){};}}g;");
    // Applies: left to the engine.
    assert_eq!(run_bs("{ function g(){} } g;"), "/* taintflow:transformed */{function g(){}}g;");
}

/// A generator or async function declared in a `case` clause: hoisted to a
/// block around the switch as a `let` (kept, it would be a plain function
/// once lowered, which the engine makes a `var` too).
#[test]
fn case_clause_generators() {
    for (exclude, kind) in [(&[][..], "var"), (&["block-scoping"][..], "let")] {
        let mut o = opts(SourceType::Script);
        o.lowering_exclude = exclude.iter().map(|s| s.to_string()).collect();
        let out = transform("switch (x) { case 1: function* g(){} } g;", &o).unwrap().code;
        assert!(out.contains(&format!("}}{{{kind} _$g=function g(){{")), "{out}");
        assert!(out.ends_with("){case __rt.Flow.of(1).release():}}g;"), "{out}");
    }
    // Plain functions stay (Annex B applies), as in strict mode code.
    assert_eq!(run("switch (x) { case 1: function g(){} }"), "switch(__rt.Flow.of(x).release()){case __rt.Flow.of(1).release():function g(){}}");
    assert!(run("\"use strict\"; switch (x) { case 1: function* g(){} }").contains("case __rt.Flow.of(1).release():function g(){"));
}

/// A script in a strict context (`strict_context`, no directive) is strict
/// code: Annex B never applies, and references outside the block do not
/// name the block's function (the resolver, which does not know the
/// context, hoisted it).
#[test]
fn strict_context() {
    for exclude in [&[][..], &["block-scoping"][..]] {
        let mut o = opts(SourceType::Script);
        o.strict_context = true;
        o.lowering_exclude = exclude.iter().map(|s| s.to_string()).collect();
        let kind = if exclude.is_empty() { "var" } else { "let" };
        let out = transform("{function f(){}} f;", &o).unwrap().code;
        assert_eq!(out, format!("/* taintflow:transformed */{{{kind} _$f=function f(){{}};}}f;"), "{exclude:?}");
        let out = transform("function h(){ {function f(){}} return f }", &o).unwrap().code;
        assert_eq!(out, format!("/* taintflow:transformed */function h(){{{{{kind} _$f=function f(){{}};}}return f;}}"), "{exclude:?}");
    }
}
