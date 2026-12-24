use taintflow::{
    transform, Error, Lowering, Options, SourceType, MAX_GENERATOR_STATEMENT_NESTING, MAX_NESTING, MAX_STATEMENT_NESTING,
};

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
fn deepest_accepted(make: impl Fn(usize) -> String, limit: u32, o: &Options) -> usize {
    let (mut ok, mut bad) = (0, limit as usize + 64);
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

/// The limit is 10 000 levels: more than Babel handles (300–2 500). Just
/// under it is accepted, just over it refused.
#[test] fn limit_boundaries() {
    assert_eq!(MAX_NESTING, 10_000);
    let o = opts(Lowering::Es5);
    type Make = fn(usize) -> String;
    let shapes: [(&str, Make, usize); 4] = [
        ("a+", |n| format!("x={}1;", rep("a+", n)), 1),
        ("else if", |n| format!("if(a)x;{}", rep("else if(a)x;", n)), 1),
        ("unary", |n| format!("x={}a;", rep("!", n)), 1),
        ("parentheses", |n| format!("x={}1{};", rep("(", n), rep(")", n)), 4),
    ];
    for (name, make, cost) in shapes {
        let n = deepest_accepted(make, MAX_NESTING, &o);
        eprintln!("{name}: deepest accepted {n}");
        let levels = n * cost;
        assert!(levels <= MAX_NESTING as usize && levels + 8 * cost > MAX_NESTING as usize, "{name}: {n}");
    }
}

/// Statements (and functions, whose bodies are statements) have a lower
/// limit of their own, 2 500 levels (Babel's own ceiling is about there):
/// nested statements take quadratic time in some SWC passes. Just under it is accepted, just over it refused.
#[test] fn statement_limit_boundaries() {
    assert_eq!(MAX_STATEMENT_NESTING, 2_500);
    let o = opts(Lowering::Es5);
    type Make = fn(usize) -> String;
    let shapes: [(&str, Make, usize); 7] = [
        ("blocks", |n| format!("{}x;{}", rep("{", n), rep("}", n)), 1),
        ("if", |n| format!("{}x;", rep("if(a)", n)), 1),
        ("for in", |n| format!("{}x;", rep("for (a in b) ", n)), 1),
        ("for of", |n| format!("{}x;", rep("for (const a of b) ", n)), 1),
        ("for of {}", |n| format!("{}x;{}", rep("for (const a of b) {", n), rep("}", n)), 2),
        ("try", |n| format!("{}x;{}", rep("try{", n), rep("}catch(e){}", n)), 1),
        ("functions", |n| format!("{}x;{}", rep("function f(){", n), rep("}", n)), 1),
    ];
    for (name, make, cost) in shapes {
        // Lowered `for…of` is slow in debug builds, whose debug assertions
        // re-run the upstream (quadratic) searches.
        if cfg!(debug_assertions) && name.starts_with("for of") {
            continue;
        }
        let n = deepest_accepted(make, MAX_STATEMENT_NESTING, &o);
        eprintln!("{name}: deepest accepted {n}");
        let levels = n * cost;
        let max = MAX_STATEMENT_NESTING as usize;
        assert!(levels <= max && levels + 4 * cost > max, "{name}: {n}");
    }
    // Statement nesting inside an expression counts too.
    let s = format!("x=function(){{{}}}", rep("{", MAX_STATEMENT_NESTING as usize));
    assert!(too_deep(transform(&s, &o)));
}

/// Inside generator and async functions, with ES5 lowering, statements have
/// a lower limit still, 800 levels (Babel's regenerator overflows at
/// 900–1 200): their lowering is quadratic in that depth. The function body
/// is the first level.
#[test] fn generator_statement_limit_boundaries() {
    assert_eq!(MAX_GENERATOR_STATEMENT_NESTING, 800);
    let o = opts(Lowering::Es5);
    type Make = fn(usize) -> String;
    let shapes: [(&str, Make); 6] = [
        ("function*", |n| format!("function* f(){{{}yield;{}}}", rep("{", n), rep("}", n))),
        ("async function", |n| format!("async function f(){{{}await a;}}", rep("if(a)", n))),
        ("async function*", |n| format!("async function* f(){{{}yield;{}}}", rep("{", n), rep("}", n))),
        ("async arrow", |n| format!("f(async () => {{{}await a;{}}});", rep("{", n), rep("}", n))),
        ("generator method", |n| format!("class A {{ *m(){{{}yield;{}}} }}", rep("{", n), rep("}", n))),
        ("async method", |n| format!("o = {{ async m(){{{}x;{}}} }};", rep("while(a)", n), "")),
    ];
    for (name, make) in shapes {
        let n = deepest_accepted(make, MAX_GENERATOR_STATEMENT_NESTING, &o);
        eprintln!("{name}: deepest accepted {n}");
        assert_eq!(n + 1, MAX_GENERATOR_STATEMENT_NESTING as usize, "{name}");
    }
    // A plain function or arrow inside one is not lowered with it: only the
    // plain limit applies to its body.
    let n = MAX_GENERATOR_STATEMENT_NESTING as usize * 2;
    for s in [
        format!("function* g(){{ function f(){{{}x;{}}} }}", rep("{", n), rep("}", n)),
        format!("async function g(){{ f(() => {{{}x;{}}}); }}", rep("{", n), rep("}", n)),
    ] {
        assert!(transform(&s, &o).is_ok());
    }
    // Each function body counts from 0: a generator inside a plain function
    // inside a generator nests up to the limit within its own body, not
    // within the outer one.
    let half = MAX_GENERATOR_STATEMENT_NESTING as usize / 2;
    let inner = MAX_GENERATOR_STATEMENT_NESTING as usize - 1;
    let s = format!(
        "function* a(){{{}function b(){{{}function* c(){{{}yield;{}}}{}}}{}}}",
        rep("{", half), rep("{", half), rep("{", inner - 1), rep("}", inner - 1), rep("}", half), rep("}", half)
    );
    assert!(transform(&s, &o).is_ok());
    // Without lowering it does not apply either.
    let s = format!("function* f(){{{}yield;{}}}", rep("{", n), rep("}", n));
    assert!(transform(&s, &opts(Lowering::None)).is_ok());
    assert!(too_deep(transform(&s, &o)));
}

/// Block scoping's copies of block `var`s and destructuring's walks are
/// quadratic in the nesting depth and have a work budget (a fixed part and
/// a part per byte of source): input that needs more is refused like input
/// nested too deep, wherever it is within the nesting limits.
#[test] fn lowering_work_budget() {
    let o = opts(Lowering::Es5);
    let vars = |i: usize| (0..40).map(|j| format!("var v{i}_{j}=1;")).collect::<String>();
    let blocks = |n: usize| (0..n).map(|i| format!("{{{}", vars(i))).collect::<String>() + "f();" + &rep("}", n);
    // Debug builds are slow: the refused input is the deepest allowed.
    assert!(transform(&blocks(200), &o).is_ok());
    assert!(too_deep(transform(&blocks(MAX_STATEMENT_NESTING as usize - 10), &o)));
    let destructuring = |n: usize| (0..n).map(|i| format!("for (const x{i} of a{i}) ")).collect::<String>() + "[a]=b;";
    assert!(transform(&destructuring(200), &o).is_ok());
    // Without lowering neither pass runs.
    assert!(transform(&blocks(MAX_STATEMENT_NESTING as usize - 10), &opts(Lowering::None)).is_ok());
    // A flat input is far from the budget, whatever its size (a part of it
    // is per byte; the big bundles of the benchmark corpus need at most 5
    // units per byte).
    let flat = rep("var [a, {b}] = c; [a, b] = [b, a]; function f({x} = {}, ...[y]) { let [z] = y; }\n", 2_000);
    assert!(transform(&flat, &o).is_ok());
}
