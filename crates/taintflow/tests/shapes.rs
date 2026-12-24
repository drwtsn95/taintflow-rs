//! Nested shapes that used to take superlinear time.

use std::time::{Duration, Instant};

use taintflow::{transform, Options, SourceType};

/// Time budget for one transform: release numbers, with room for the slower
/// unoptimised test build.
fn budget(release: Duration) -> Duration {
    if cfg!(debug_assertions) { release * 20 } else { release }
}

fn timed(src: &str) -> Duration {
    let t = Instant::now();
    transform(src, &Options::new(SourceType::Script, "u.js")).expect("transform");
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

/// Block scoping's conflict analysis was cubic in the nesting depth (1 000
/// nested `for…of`: 98 s); still quadratic (upstream data structures, the
/// renamer's too), so the statement nesting limit (2 500) bounds it: the
/// deepest accepted nesting takes a few seconds.
#[cfg_attr(debug_assertions, ignore = "release timing")]
#[test] fn nested_for_of() {
    let n = taintflow::MAX_STATEMENT_NESTING as usize - 10;
    for src in [nested("for (const a of b) ", "x;", "", n), nested("for (const a of b) {", "x;", "}", n / 2)] {
        let t = timed(&src);
        assert!(t < budget(Duration::from_secs(20)), "{t:?}");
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
