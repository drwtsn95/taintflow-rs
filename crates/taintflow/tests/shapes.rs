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
