use taintflow::{transform, Error, Lowering, Options, SourceType, MAX_NESTING};

fn opts(lowering: Lowering) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.lowering = lowering;
    o
}

fn too_deep(r: Result<taintflow::Output, Error>) -> bool {
    matches!(r, Err(Error::Transform(m)) if m == "input nesting too deep")
}

fn rep(s: &str, n: usize) -> String {
    s.repeat(n)
}

/// Deep but within the limit: still instrumented (Babel gives up at a few
/// hundred to a few thousand levels).
#[test] fn deep_concat_within_limit() {
    let s = format!("x={}1;", rep("a+", MAX_NESTING as usize / 2));
    assert!(transform(&s, &opts(Lowering::Es5)).is_ok());
}
#[test] fn deep_nesting_within_limit() {
    // Parentheses cost 4 levels each.
    let n = MAX_NESTING as usize / 8;
    let s = format!("{}1{}", rep("(", n), rep(")", n));
    assert!(transform(&s, &opts(Lowering::Es5)).is_ok());
}

/// The deepest accepted input of the shape that needs the most stack per
/// level (`a **= a **= …`, see `examples/depth_calibrate.rs`) runs.
#[test] fn deepest_accepted_input_fits_the_stack() {
    // One level per `a**=`, plus a few for the statement.
    for n in (MAX_NESTING as usize - 32..=MAX_NESTING as usize).rev() {
        match transform(&format!("{}2;", rep("a**=", n)), &opts(Lowering::Es5)) {
            Ok(_) => return,
            r => assert!(too_deep(r), "{n}"),
        }
    }
    panic!("no accepted input near the limit");
}

/// Input nested deeper than the limit is an error, never a stack overflow
/// (which kills the whole process: in Node, every worker). It used to
/// crash from ~300 000 levels (`a+` × 400 000, 800 KB).
#[test] fn too_deep_is_an_error() {
    let n = MAX_NESTING as usize * 2;
    let cases = [
        ("1 MB of a+", format!("x={}1;", rep("a+", 500_000))),
        ("parentheses", format!("{}1{}", rep("(", n), rep(")", n))),
        ("brackets", format!("x={}{};", rep("[", n), rep("]", n))),
        ("objects", format!("x={}1{};", rep("{a:", n), rep("}", n))),
        ("functions", format!("x={}1{};", rep("function(){return ", n), rep("}", n))),
        ("arrows", format!("x={}1;", rep("a=>", n))),
        ("ternaries", format!("x={}c;", rep("a?b:", n))),
        ("members", format!("x=a{};", rep(".b", n))),
        ("calls", format!("x=f{};", rep("()", n))),
        ("new", format!("x={}X;", rep("new ", n))),
        ("unary", format!("x={}a;", rep("!", n))),
        ("assignments", format!("{}1;", rep("a=", n))),
        ("templates", format!("x={}1{};", rep("`${", n), rep("}`", n))),
        ("blocks", format!("{}{}", rep("{", n), rep("}", n))),
        ("if", format!("{}x;", rep("if(a)", n))),
        ("else if", format!("if(a)x;{}", rep("else if(a)x;", n))),
        ("patterns", format!("var {}a{}=x;", rep("[", n), rep("]", n))),
        // Unbalanced: refused before the syntax error is reached.
        ("unclosed", rep("(", n)),
    ];
    for (name, s) in cases {
        assert!(too_deep(transform(&s, &opts(Lowering::Es5))), "{name}");
    }
    // Same with lowering off, and as a module.
    assert!(too_deep(transform(&format!("x={}1;", rep("a+", n)), &opts(Lowering::None))));
    let mut m = opts(Lowering::Es5);
    m.source_type = SourceType::Module;
    assert!(too_deep(transform(&format!("x={}1;", rep("await ", n)), &m)));
}

#[test] fn panic_becomes_internal() {
    // the taint pass does not support spread arguments without lowering
    match transform("f(...a)", &opts(Lowering::None)) {
        Err(Error::Internal(m)) => assert!(m.contains("panic"), "{m}"),
        other => panic!("expected Internal, got {other:?}"),
    }
}

/// Small inputs share a kept worker thread: a panic must not poison it, and
/// results must not depend on what ran before on it.
#[test] fn kept_worker_survives_panic_and_is_stateless() {
    let o = opts(Lowering::Es5);
    let first = transform("var a = b.c; let d = () => a;", &o).unwrap();
    for _ in 0..3 {
        assert!(matches!(transform("f(...a)", &opts(Lowering::None)), Err(Error::Internal(_))));
        assert!(matches!(transform("var = ;", &o), Err(Error::Parse { .. })));
        let again = transform("var a = b.c; let d = () => a;", &o).unwrap();
        assert_eq!(again.code, first.code);
        assert_eq!(again.map, first.map);
    }
}

/// The deepest input the kept worker takes (8 KiB of nesting) fits its stack.
#[test] fn kept_worker_deepest_input() {
    // Parentheses cost 4 levels each: the limit comes before 8 KiB.
    let n = MAX_NESTING as usize / 4 - 2;
    let s = format!("{}1{}", rep("(", n), rep(")", n));
    assert!(s.len() <= 8 << 10);
    assert!(transform(&s, &opts(Lowering::Es5)).is_ok());
    let s = format!("x={}1;", rep("a+", (8 << 10) / 2 - 3));
    assert!(s.len() <= 8 << 10);
    assert!(transform(&s, &opts(Lowering::Es5)).is_ok());
    let s = format!("{}2;", rep("a**=", (8 << 10) / 4 - 1));
    assert!(s.len() <= 8 << 10);
    assert!(transform(&s, &opts(Lowering::Es5)).is_ok());
}

/// The deepest accepted `n` of `make(n)`, by bisection (acceptance is
/// monotonic in `n`), checking that `n + 1` is refused.
fn deepest_accepted(make: impl Fn(usize) -> String, o: &Options) -> usize {
    let (mut ok, mut bad) = (0, MAX_NESTING as usize + 64);
    assert!(too_deep(transform(&make(bad), o)));
    while bad - ok > 1 {
        let mid = (ok + bad) / 2;
        match transform(&make(mid), o) {
            Ok(_) => ok = mid,
            r => {
                assert!(too_deep(r), "{mid}");
                bad = mid;
            }
        }
    }
    ok
}

/// The limit is 10 000 levels: more than Babel handles (300–2 500), few
/// enough to bound the time of shapes SWC handles in quadratic time. Just
/// under it is accepted, just over it refused.
#[test] fn limit_boundaries() {
    assert_eq!(MAX_NESTING, 10_000);
    let o = opts(Lowering::Es5);
    type Make = fn(usize) -> String;
    let shapes: [(&str, Make, usize); 6] = [
        ("a+", |n| format!("x={}1;", rep("a+", n)), 1),
        ("blocks", |n| format!("{}x;{}", rep("{", n), rep("}", n)), 1),
        ("if", |n| format!("{}x;", rep("if(a)", n)), 1),
        ("else if", |n| format!("if(a)x;{}", rep("else if(a)x;", n)), 1),
        ("for in", |n| format!("{}x;", rep("for (a in b) ", n)), 1),
        ("parentheses", |n| format!("x={}1{};", rep("(", n), rep(")", n)), 4),
    ];
    for (name, make, cost) in shapes {
        let n = deepest_accepted(make, &o);
        eprintln!("{name}: deepest accepted {n}");
        let levels = n * cost;
        assert!(levels <= MAX_NESTING as usize && levels + 8 * cost > MAX_NESTING as usize, "{name}: {n}");
    }
}
