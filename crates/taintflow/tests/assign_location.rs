//! `Options::assign_location` through the whole pipeline (ES5 lowering).

use taintflow::{transform, Lowering, Options, SourceType, FEATURES};

fn opts(source_type: SourceType, assign_location: bool) -> Options {
    let mut o = Options::new(source_type, "u.js");
    o.runtime_name = Some("__rt".into());
    o.assign_location = assign_location;
    o
}

fn run_with(src: &str, o: &Options) -> String {
    transform(src, o).unwrap_or_else(|e| panic!("{src}: {e}")).code
}

fn run(src: &str) -> String {
    run_with(src, &opts(SourceType::Script, true))
}

const M: &str = "/* taintflow:transformed */";

/// The spec vector. ES5 lowering renames a parameter that shadows a global
/// the program uses (`location1`, as without the option); without lowering
/// the output is the vector's text.
#[test]
fn spec_vector() {
    let src = "location = u; location += '#x'; function g(location) { location = 1 } window.location = v;";
    let tail = r#"__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>window),property:()=>new __rt.RValue("location")}).value=v;"#;
    let plus = r##"__rt.assignLocation(__rt.intercept({type:"BinaryExpression",operator:"+",left:()=>new __rt.Identifier(()=>location),right:()=>new __rt.RValue("#x")}).value);"##;
    assert_eq!(run(src), format!("{M}__rt.assignLocation(u);{plus}function g(location1){{location1=1;}}{tail}"));
    let mut o = opts(SourceType::Script, true);
    o.lowering = Lowering::None;
    assert_eq!(run_with(src, &o), format!("{M}__rt.assignLocation(u);{plus}function g(location){{location=1;}}{tail}"));
}

#[test]
fn off_is_v1() {
    let src = "location = u; location += '#x'; [location] = a; for (location of o);";
    let out = run_with(src, &opts(SourceType::Script, false));
    assert!(!out.contains("assignLocation"), "{out}");
    let mut v1 = Options::new(SourceType::Script, "u.js");
    v1.runtime_name = Some("__rt".into());
    assert_eq!(transform(src, &v1).unwrap().code, out);
    assert!(!Options::default().assign_location);
}

/// Lowering turns these forms into plain assignments to `location`, which
/// are then rewritten.
#[test]
fn lowered_forms() {
    for (src, n) in [
        ("[location] = a;", 1),
        ("({location} = o);", 1),
        ("({a: location, b: [location]} = o);", 2),
        ("for (location of o);", 1),
        ("location **= 2;", 1),
        ("location ||= x; location &&= y; location ??= z;", 3),
        ("var f = () => { location = u };", 1),
        ("class A { m() { location = this.u } static s = location = 1 }", 2),
        ("function* g() { location = yield x }", 1),
        ("async function f() { location = await x }", 1),
        ("label: { location = u; break label }", 1),
        ("`${location = u}`;", 1),
    ] {
        let out = run(src);
        assert_eq!(out.matches("__rt.assignLocation(").count(), n, "{src}: {out}");
    }
    assert!(run("[location] = a;").contains("__rt.assignLocation(__rt.intercept({type:\"MemberExpression\",object:()=>new __rt.Identifier(()=>ref),property:()=>new __rt.RValue(0)}).value)"));
}

/// Forms that are not an assignment expression to the global stay as they
/// are: `for…in` heads, updates, bound names, members.
#[test]
fn unchanged_forms() {
    for src in [
        "for (location in o);",
        "location++; --location;",
        "function f() { var location; location = 1 }",
        "function f(location) { location = 1 }",
        "location.href = x; window.location = x; self.location.hash = x;",
        "x = location;",
    ] {
        let out = run(src);
        assert!(!out.contains("assignLocation"), "{src}: {out}");
    }
    // ES5 block scoping makes a top-level block's `let location` a top-level
    // `var location`: in a classic script the global in a browser, so the
    // lowered code navigates and, with classicScript, the assignment is
    // rewritten. When an outer `location` is used it is renamed instead
    // (`_$location`).
    assert!(run("{ let location; location = 1 }").find("assignLocation").is_none());
    let mut classic = opts(SourceType::Script, true);
    classic.classic_script = true;
    assert_eq!(run_with("{ let location; location = 1 }", &classic), format!("{M}{{__rt.assignLocation(1);}}"));
    let out = run("{ let location; location = 1 } location = 2;");
    assert_eq!(out.matches("assignLocation").count(), 1, "{out}");
    assert!(run_with("import location from 'x'; location = 1;", &opts(SourceType::Module, true)).find("assignLocation").is_none());
    assert_eq!(run_with("location = 1; export {};", &opts(SourceType::Module, true)), format!("{M}__rt.assignLocation(1);export{{}};"));
}

/// With `classic_script`, a classic script's top-level `var location` is the
/// global (a browser declares nothing new); in a function and in a module it
/// is a binding, and so it is everywhere without the option.
#[test]
fn script_top_level_var_location() {
    assert!(!Options::default().classic_script);
    assert!(run("var location = u; location = v;").find("assignLocation").is_none());
    let mut classic = opts(SourceType::Script, true);
    classic.classic_script = true;
    let run = |src: &str| run_with(src, &classic);
    assert_eq!(run("var location = u; location = v;"), format!("{M}__rt.assignLocation(u);__rt.assignLocation(v);"));
    assert_eq!(run("var a = 1, location = u, b = 2;"), format!("{M}var a=1;__rt.assignLocation(u);var b=2;"));
    assert_eq!(run("var location; function f() { location = 1 }"), format!("{M}function f(){{__rt.assignLocation(1);}}"));
    // Lowered forms of the declaration's own code.
    assert_eq!(run("var location; location += '#x';").matches("__rt.assignLocation(").count(), 1);
    let mut module = opts(SourceType::Module, true);
    module.classic_script = true;
    assert!(run_with("var location = u; location = v;", &module).find("assignLocation").is_none());
    assert!(run("function f() { var location = u; location = v }").find("assignLocation").is_none());
    assert!(run("function location() {} location = v;").find("assignLocation").is_none());
}

/// The call maps to the original assignment.
#[test]
fn source_map_points_to_the_assignment() {
    let o = transform("var u;\n  x = location = u;\n", &opts(SourceType::Script, true)).unwrap();
    let map: serde_json::Value = serde_json::from_str(o.map.as_deref().unwrap()).unwrap();
    let segs = decode(map["mappings"].as_str().unwrap());
    let col = o.code.find("__rt.assignLocation(").unwrap() as u32;
    let seg = segs.iter().find(|s| s.0 == 0 && s.1 == col).unwrap_or_else(|| panic!("no mapping at {col}: {} {map}", o.code));
    assert_eq!((seg.2 + 1, seg.3), (2, 6), "{}", o.code);
}

#[test]
fn feature() {
    assert!(FEATURES.contains(&"assign-location"));
}

/// Decoded mapping: (gen_line, gen_col, src_line, src_col), all 0-based.
fn decode(mappings: &str) -> Vec<(u32, u32, u32, u32)> {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = vec![];
    let (mut sl, mut sc, mut src) = (0i64, 0i64, 0i64);
    for (gl, line) in mappings.split(';').enumerate() {
        let mut gc = 0i64;
        for seg in line.split(',').filter(|s| !s.is_empty()) {
            let mut vals = vec![];
            let (mut v, mut shift) = (0i64, 0);
            for ch in seg.bytes() {
                let d = B64.iter().position(|&b| b == ch).unwrap() as i64;
                v += (d & 31) << shift;
                if d & 32 != 0 {
                    shift += 5;
                } else {
                    vals.push(if v & 1 == 1 { -(v >> 1) } else { v >> 1 });
                    v = 0;
                    shift = 0;
                }
            }
            gc += vals[0];
            if vals.len() >= 4 {
                src += vals[1];
                sl += vals[2];
                sc += vals[3];
                let _ = src;
                out.push((gl as u32, gc as u32, sl as u32, sc as u32));
            }
        }
    }
    out
}

