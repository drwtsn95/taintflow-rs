use taintflow::{transform, Options, Output, SourceType};

fn run(src: &str, st: SourceType) -> Output {
    let o = Options::new(st, "u.js");
    let out = transform(src, &o).expect("transform");
    assert_reparses(&out.code, st);
    out
}
fn es5(src: &str) -> Output { run(src, SourceType::Script) }
fn es5m(src: &str) -> Output { run(src, SourceType::Module) }

/// The output must stay valid JS.
fn assert_reparses(code: &str, st: SourceType) {
    use swc_core::common::{sync::Lrc, FileName, SourceMap};
    use swc_core::ecma::ast::EsVersion;
    use swc_core::ecma::parser::{parse_file_as_module, parse_file_as_script, EsSyntax, Syntax};
    let cm: Lrc<SourceMap> = Default::default();
    let fm = cm.new_source_file(Lrc::new(FileName::Anon), code.to_string());
    let syn = Syntax::Es(EsSyntax::default());
    let r = match st {
        SourceType::Script => parse_file_as_script(&fm, syn, EsVersion::latest(), None, &mut vec![]).map(|_| ()),
        SourceType::Module => parse_file_as_module(&fm, syn, EsVersion::latest(), None, &mut vec![]).map(|_| ()),
    };
    assert!(r.is_ok(), "output does not parse: {code}");
}

#[test] fn bigint_kept()        { assert!(es5("f(1n)").code.contains("1n")); }
#[test] fn regex_v_flag_kept()  { assert!(es5(r"/[\p{L}--[a-z]]/v.test(s)").code.contains("/v")); }
#[test] fn tla_in_module()      { assert!(es5m("await f()").code.contains("await")); }
#[test] fn empty()              { assert_eq!(es5("").code, "/* taintflow:transformed */"); }
#[test] fn comments_only()      { assert_eq!(es5("// x\n/* y */").code, "/* taintflow:transformed */"); }
#[test] fn directive_first()    { assert!(es5("'use strict';a.b").code.starts_with("/* taintflow:transformed */\"use strict\";")); }
#[test] fn bom_and_hashbang()   {
    let o = es5("\u{feff}#!/x\nf()");
    assert!(!o.code.contains('\u{feff}'));
    assert!(o.code.starts_with("#!/x\n/* taintflow:transformed */"), "{}", o.code);
}
#[test] fn bom_only()           { assert!(!es5("\u{feff}f()").code.contains('\u{feff}')); }
#[test] fn bigint_ops()         { let c = es5("a = 2n ** 3n; b = 0x1fn").code; assert!(c.contains("2n") && c.contains("3n"), "{c}"); }
#[test] fn regex_modifiers_kept() { let _ = es5(r"/(?i:a)b/.test(s)"); }
#[test] fn regex_named_group()  { let _ = es5(r"/(?<y>\d{4})/.exec(s)"); }
#[test] fn regex_sticky_dotall() { let c = es5(r"/a.b/sy.test(s)").code; assert!(c.contains("RegExp") || c.contains("/sy") || c.contains("/ys"), "{c}"); }
#[test] fn tla_for_await_module() { let _ = es5m("for await (const x of y) f(x); await g();"); }
#[test] fn module_import_export() { let _ = es5m("import a from 'b'; export const c = a.d; export default function(){}"); }
#[test] fn only_directive()     { let c = es5("'use strict'").code; assert!(c.starts_with("/* taintflow:transformed */"), "{c}"); }
#[test] fn crlf_and_ls()        { let _ = es5("a.b\r\nc.d\u{2028}e.f"); }
#[test] fn invalid_is_err()     {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.source_map = false;
    assert!(transform("var = ;", &o).is_err());
}
#[test] fn deep_nesting()       { let s = format!("{}1{}", "(".repeat(300), ")".repeat(300)); let _ = es5(&s); }
#[test] fn class_features_kept_valid() { let _ = es5("class A{static #p=1; #q; static{ this.x=1 } get #g(){return 1} m(){return #q in this}}"); }
#[test] fn using_decl()         { let _ = es5("{ using x = f(); g(x) }"); }
#[test] fn import_meta_module() { let c = es5m("f(import.meta.url)").code; assert!(c.contains("import.meta"), "{c}"); }
#[test] fn dynamic_import()     { let _ = es5("import('x').then(f)"); }
#[test] fn new_target_and_labels() { let _ = es5("function F(){ a: for(;;){ break a } return new.target }"); }
#[test] fn html_comment_script() { let _ = es5("a.b\n<!-- c\nd.e"); }
#[test] fn unicode_escapes()    { let _ = es5("var \\u{61}b = '\\u{1F600}'; x = \"😀\""); }
#[test] fn with_stmt_sloppy()   { let _ = es5("with(a){b.c}"); }
#[test] fn octal_sloppy()       { let _ = es5("x = 010 + '\\07'"); }
#[test] fn regex_v_flag_exact() {
    let c = es5(r"/[\p{L}--[a-z]]/v.test(s)").code;
    assert!(c.contains(r"/[\p{L}--[a-z]]/v"), "{c}");
}
#[test] fn regex_v_flag_rest_instrumented() {
    let c = es5(r"let r=/[\p{L}--[a-z]]/v; r.test(s)").code;
    assert!(c.contains("/v") && c.contains("taintflow.intercept") && !c.contains("let "), "{c}");
}
// Annex B.3.3: a function declaration as an `if` clause in sloppy code (Babel accepts it).
#[test] fn annex_b_if_function() {
    let c = es5("if (a) function f() { return 1; } else function g() {}\nf()").code;
    assert!(c.contains("function f(){return 1;}") && c.contains("function g(){}"), "{c}");
}
#[test] fn annex_b_if_function_strict_is_err() {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.source_map = false;
    assert!(transform("'use strict'; if (a) function f() {}", &o).is_err());
    assert!(transform("function s(){'use strict'; if (a) function f() {}}", &o).is_err());
    assert!(transform("while (a) function f() {}", &o).is_err());
    let mut m = o.clone();
    m.source_type = SourceType::Module;
    assert!(transform("if (a) function f() {}", &m).is_err());
}
// A class expression named after a keyword key must not become `function class(…)`.
#[test] fn class_named_by_keyword_key() {
    for src in ["var b = {class: class extends d { constructor(t) { super(t) } }}; b.class.name",
                "x = {new: class {}, delete: class { m() {} }}", "var _class = 1; o = {class: class {}}; f(_class)"] {
        let c = es5(src).code;
        for kw in ["class", "new", "delete"] {
            assert!(!c.contains(&format!("function {kw}(")), "{c}");
        }
    }
}
// Import/export names spelled like keywords are module API: never renamed.
#[test] fn keyword_module_export_names_kept() {
    let c = es5m("var x = 1; export { x as default }").code;
    assert!(c.contains("export{x as default}"), "{c}");
    let c = es5m("import { default as y, class as c } from 'm'; f(y, c)").code;
    assert!(c.contains("import{default as y,class as c}from\"m\""), "{c}");
    let c = es5m("export { default } from 'm'").code;
    assert!(c.contains("export{default}from\"m\""), "{c}");
    // Lowered by export-namespace-from to `import*as _class from"m";export{_class as class}`.
    let c = es5m("export * as class from 'm'").code;
    assert!(c.contains("export*as class from\"m\"") || c.contains("export{_class as class}"), "{c}");
}

/// `(o?.m)()` calls `o.m` with `this` = `o`: the lowered callee binds it
/// (as Babel does), and `(a?.b)?.()` calls it with `.call(_a)`.
#[test] fn parenthesized_optional_member_callee_keeps_this() {
    for src in ["(o?.m)(1)", "((o?.m))(1)", "(o?.[k])(1)", "(a?.b.c)()", "(a?.b?.c)()", "(o?.m)`t`"] {
        let code = es5(src).code;
        assert!(code.contains(r#"property:()=>new taintflow.RValue("bind")"#), "{src}: {code}");
    }
    let code = es5m("(o?.m)(await x)").code;
    assert!(code.contains(r#"RValue("bind")"#), "{code}");
    let code = es5("(a?.b)?.()").code;
    assert!(code.contains(r#"property:()=>new taintflow.RValue("call")"#), "{code}");
    // Not a method call: no `this` to keep.
    for src in ["(o?.m())()", "new (o?.m)()", "(o?.m).call(o)", "(c ? void 0 : o.m)()"] {
        let code = es5(src).code;
        assert!(!code.contains("\"bind\""), "{src}: {code}");
    }
}

/// A lowered class method is a named function expression: when the method
/// is named like an outer binding it uses, the function gets another name,
/// so that the body still sees the outer binding (behaviour: the addon's
/// `npm test`).
#[test] fn class_method_named_like_outer_binding() {
    let cases = [
        ("var k = 1; class A { k() { return k; } }", SourceType::Script),
        ("var k = 1; class A { k() { return k; } }", SourceType::Module),
        ("var k = 1; var A = class { static k() { return k; } }", SourceType::Script),
        ("var k = 1; class A { get k() { return k; } }", SourceType::Script),
        ("let k = 1; class A { ['k']() { return k; } }", SourceType::Script),
    ];
    for (src, st) in cases {
        let code = run(src, st).code;
        assert!(!code.contains("function k(){"), "{src}: {code}");
        assert!(code.contains("return k;"), "{src}: {code}");
    }
}

/// `delete (o?.p)` is lowered like `delete o?.p`.
#[test] fn delete_parenthesized_optional_chain() {
    for (src, same) in [("delete (o?.p)", "delete o?.p"), ("delete ((o?.p.v))", "delete o?.p.v"), ("delete (o?.[k])", "delete o?.[k]")] {
        assert_eq!(es5(src).code, es5(same).code, "{src}");
    }
}
