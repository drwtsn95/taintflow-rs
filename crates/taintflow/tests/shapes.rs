//! Nested shapes that used to take superlinear time.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use taintflow::{transform, Options, SourceType};

/// Time budget for one transform: release numbers, with room for the slower
/// unoptimised test build. The release numbers are about twice what an idle
/// machine needs (docs/perf.md): a loaded one can need that much.
fn budget(release: Duration) -> Duration {
    if cfg!(debug_assertions) { release * 20 } else { release }
}

/// The timed tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn timed(src: &str) -> Duration {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    transform(src, &Options::new(SourceType::Script, "u.js")).expect("transform");
    t.elapsed()
}

/// Like [`timed`], but the input may also be refused as too deep (it then
/// still has to be refused within the time).
fn timed_or_too_deep(src: &str) -> Duration {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    match transform(src, &Options::new(SourceType::Script, "u.js")) {
        Ok(_) => {}
        Err(taintflow::Error::Transform(m)) if m == "input nesting too deep" => {}
        Err(e) => panic!("{e:?}"),
    }
    t.elapsed()
}

/// The resolver visited the super class of a class expression twice, so
/// `class extends class extends …` took time exponential in the depth
/// (24 levels: 1.5 s).
#[test] fn nested_class_extends_is_linear() {
    let n = 200;
    let src = format!("x={}class {{}}{};", "class extends ".repeat(n), " {}".repeat(n));
    let t = timed(&src);
    assert!(t < budget(Duration::from_secs(1)), "{n} levels: {t:?}");
}

fn nested(open: &str, inner: &str, close: &str, n: usize) -> String {
    format!("{}{inner}{}", open.repeat(n), close.repeat(n))
}

fn levels(n: usize, level: impl Fn(usize) -> String) -> String {
    (0..n).map(level).collect()
}

/// Block scoping's conflict analysis was cubic in the nesting depth (1 000
/// nested `for…of`: 98 s), and with a binding of its own per level (`x0`,
/// `x1`, …) block scoping's renaming was quadratic (2 400 levels: 30 s), as
/// were the renamer's per-scope id sets. What is left is quadratic (block
/// scoping copies the `var`s of each block into the enclosing ones,
/// destructuring walks each statement with a pattern once per enclosing
/// list), bounded by the statement nesting limit (2 500) and by a work
/// budget: the deepest of these inputs are refused, within the time (the
/// pass that runs out of budget stops at once).
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn nested_for_of() {
    let n = taintflow::MAX_STATEMENT_NESTING as usize - 10;
    let vars = |i: usize| (0..40).map(|j| format!("var v{i}_{j}=1;")).collect::<String>();
    let cases = [
        ("same names", nested("for (const a of b) ", "x;", "", n)),
        ("block body", nested("for (const a of b) {", "x;", "}", n / 2)),
        ("own names", levels(n, |i| format!("for (const x{i} of a{i}) ")) + "f();"),
        ("var", levels(n, |i| format!("for (var x{i} of a{i}) ")) + "f();"),
        ("using", levels(n, |i| format!("for (using x{i} of a{i}) ")) + "f();"),
        ("40 vars a block", levels(n, |i| format!("{{{}", vars(i))) + "f();" + &"}".repeat(n)),
        ("destructuring", levels(n, |i| format!("for (const [x{i}, {{y{i}}}] of a{i}) ")) + "f();"),
        ("pattern at the bottom", levels(n, |i| format!("for (const x{i} of a{i}) ")) + "[a]=b;"),
        ("let pair", levels(1400, |i| format!("for (let [a{i},b{i}] of x{i}) ")) + "f();"),
        ("object pattern", levels(1400, |i| format!("for (const {{a{i},b{i}}} of x{i}) ")) + "f();"),
        ("defaults", levels(1200, |i| format!("for (const [a{i} = g(), {{b{i}}} = {{}}] of x{i}) ")) + "f();"),
        ("defaults, deepest", levels(n, |i| format!("for (const [a{i} = g(), {{b{i}}} = {{}}] of x{i}) ")) + "f();"),
        ("nested patterns", levels(1700, |i| format!("for (const [a{i}, [b{i}, {{c{i} = 1, ...d{i}}}]] of x{i}) ")) + "f();"),
    ];
    for (name, src) in cases {
        let t = timed_or_too_deep(&src);
        assert!(t < budget(Duration::from_secs(4)), "{name}: {t:?}");
    }
}

/// The work budget grows with the size of the source, but not with its
/// comments or blank space: padding a refused nesting with them does not
/// get it accepted (2 MB of padding was worth 100 M units).
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn padding_buys_no_budget() {
    let nest = levels(1300, |i| format!("for (let [a{i},b{i}] of x{i}) ")) + "f();";
    let pad = 2 << 20;
    let cases = [
        ("bare", nest.clone()),
        ("block comment", format!("/*{}*/\n{nest}", "x".repeat(pad))),
        ("line comments", "// padding padding padding padding padding padding\n".repeat(pad / 52) + &nest),
        ("blank space", " \n\t".repeat(pad / 3) + &nest),
    ];
    for (name, src) in cases {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let t = Instant::now();
        let r = transform(&src, &Options::new(SourceType::Script, "u.js"));
        let t = t.elapsed();
        assert!(matches!(&r, Err(taintflow::Error::Transform(m)) if m == "input nesting too deep"), "{name}: {:?}", r.map(|o| o.code.len()));
        assert!(t < budget(Duration::from_secs(4)), "{name}: {t:?}");
    }
}

/// Generator lowering (also used for async functions) looks for `yield` in
/// every statement it compiles, quadratic in the statement nesting inside
/// a generator or async function: bounded by the work budget, so the
/// deepest of these are refused, within the time. Nested blocks with no
/// loop are cheap and nest to the statement nesting limit.
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn nested_in_generators() {
    let n = taintflow::MAX_STATEMENT_NESTING as usize - 10;
    let cases = [
        ("function*", format!("function* f(){{{}yield 1;}}", levels(n, |i| format!("for (const x{i} of a{i}) ")))),
        ("function* {}", format!("function* f(){{{}yield 1;{}}}", levels(n / 2, |i| format!("for (const x{i} of a{i}) {{ yield x{i}; ")), "}".repeat(n / 2))),
        (
            "async function*",
            format!(
                "async function* f(){{{}yield await 1;}}",
                levels(n, |i| format!("for await (const [x{i}, {{y{i}}}] of a{i}) "))
            ),
        ),
        ("async function", format!("async function f(){{{}g();}}", levels(n, |i| format!("for await (const x{i} of a{i}) ")))),
        ("async blocks", format!("async function f(){{{}}}", levels(n, |i| format!("{{ let v{i} = {i}; await v{i}; ")) + &"}".repeat(n))),
        ("labels", format!("function* f(){{{}break l0;{}}}", levels(n / 3, |i| format!("l{i}: for (const x{i} of a{i}) {{ if (x{i}) continue l{i}; yield x{i}; ")), "}".repeat(n / 3))),
    ];
    for (name, src) in cases {
        let t = timed_or_too_deep(&src);
        assert!(t < budget(Duration::from_secs(4)), "{name}: {t:?}");
    }
}

/// Generator lowering searched all labels for every operation it wrote, and
/// all label references for every jump: quadratic in the number of loops,
/// `try`s and jumps of one generator or async function, nested or not
/// (4 000 sibling `for…of`: 5 s, 8 000: 17 s).
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn flat_generators() {
    let cases = [
        ("function*", format!("function* f(){{{}}}", "for (const a of x) yield a;".repeat(4000))),
        ("async function", format!("async function f(){{{}}}", "for (const [a, b] of x) await a;".repeat(4000))),
        ("labels", format!("function* f(){{{}}}", levels(4000, |i| format!("l{i}: for (const a of x) {{ if (a) continue l{i}; yield a; }}")))),
    ];
    for (name, src) in cases {
        let t = timed(&src);
        assert!(t < budget(Duration::from_secs(4)), "{name}: {t:?}");
    }
}

/// The resolver's hoisting walked nested blocks once per enclosing
/// statement list (quadratic), and the parser appended each `else if` by
/// walking the chain (quadratic).
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn nested_statements() {
    // Within the statement nesting limit (2 500; `switch`/`case` and
    // `try`/block are 2 levels each).
    let cases = [
        ("blocks", nested("{", "x;", "}", 2400)),
        ("switch", nested("switch(a){case 1:", "x;", "}", 1200)),
        ("try", nested("try{", "x;", "}catch(e){}", 1200)),
        ("let blocks", nested("{let a=1;", "x;", "}", 2400)),
        ("else if", format!("if(a)x;{}", "else if(a)x;".repeat(9000))),
    ];
    for (name, src) in cases {
        let t = timed(&src);
        assert!(t < budget(Duration::from_secs(2)), "{name}: {t:?}");
    }
}
