//! Output limits (`max_output_bytes`, `max_output_ratio`).

use taintflow::{transform, Error, Lowering, Options, SourceType};

const SRC: &str = "#!/usr/bin/env node\nvar a = b.c(d); let e = () => a[f];\n";

fn opts(wrap: bool) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.wrap_try_catch = wrap;
    o
}

fn with_bytes(src: &str, wrap: bool, n: usize) -> Result<taintflow::Output, Error> {
    let mut o = opts(wrap);
    o.max_output_bytes = Some(n);
    transform(src, &o)
}

fn is_limit(r: Result<taintflow::Output, Error>) -> bool {
    matches!(r, Err(Error::Limit(_)))
}

/// Exactly the output length passes, one byte less fails; the result under
/// a limit is the unlimited result (the map is not counted and unchanged).
#[test] fn bytes_exact_boundary() {
    for wrap in [false, true] {
        let full = transform(SRC, &opts(wrap)).unwrap();
        let n = full.code.len();
        let at = with_bytes(SRC, wrap, n).unwrap();
        assert_eq!(at.code, full.code);
        assert_eq!(at.map, full.map);
        assert!(at.map.as_ref().unwrap().len() > 0);
        assert!(is_limit(with_bytes(SRC, wrap, n - 1)), "wrap={wrap}");
        // Below the fixed parts (hashbang, marker, wrapper) and zero.
        assert!(is_limit(with_bytes(SRC, wrap, 10)));
        assert!(is_limit(with_bytes(SRC, wrap, 0)));
        assert!(with_bytes(SRC, wrap, usize::MAX).is_ok());
    }
}

/// The map does not count: a limit equal to the code length passes even
/// though code + map is longer; without a map the code is the same.
#[test] fn map_is_not_counted() {
    let full = transform(SRC, &opts(false)).unwrap();
    let n = full.code.len();
    assert!(n + full.map.as_ref().unwrap().len() > n);
    let mut o = opts(false);
    o.source_map = false;
    o.max_output_bytes = Some(n);
    let r = transform(SRC, &o).unwrap();
    assert_eq!(r.code, full.code);
    assert_eq!(r.map, None);
    o.max_output_bytes = Some(n - 1);
    assert!(is_limit(transform(SRC, &o)));
}

const MARKER: &str = "/* taintflow:transformed */";
const TRY_OPEN: &str = "try {";
const TRY_CLOSE: &str = "\n} catch(e) {console.log(e.stack);}";

/// The generated program: the code without hashbang, wrapper and marker.
fn body(code: &str, wrap: bool) -> &str {
    let code = match code.strip_prefix("#!") {
        Some(rest) => &rest[rest.find('\n').unwrap() + 1..],
        None => code,
    };
    let code = if wrap { code.strip_prefix(TRY_OPEN).unwrap().strip_suffix(TRY_CLOSE).unwrap() } else { code };
    code.strip_prefix(MARKER).unwrap()
}

fn with_ratio(src: &str, wrap: bool, r: f64) -> Result<taintflow::Output, Error> {
    let mut o = opts(wrap);
    o.max_output_ratio = Some(r);
    transform(src, &o)
}

/// The ratio limits the generated program only: `floor(r × len)` bytes of
/// it pass, one more fails, with and without wrapper and hashbang.
#[test] fn ratio_exact_boundary() {
    for src in [SRC, "var a = b.c(d); let e = () => a[f];\n", "a", "a.b", "1;", "#!x\nf()"] {
        for wrap in [false, true] {
            let full = transform(src, &opts(wrap)).unwrap();
            let n = body(&full.code, wrap).len();
            let len = src.len() as f64;
            // floor(r × len) == n, and == n − 1.
            let at = with_ratio(src, wrap, (n as f64 + 0.5) / len).unwrap();
            assert_eq!((&at.code, &at.map), (&full.code, &full.map), "{src:?}");
            if n > 0 {
                let r = with_ratio(src, wrap, (n as f64 - 0.5) / len);
                match r {
                    Err(Error::Limit(m)) => assert!(m.contains(&format!("{} bytes", n - 1)), "{m}"),
                    other => panic!("{src:?} wrap={wrap}: expected Limit, got {other:?}"),
                }
            }
        }
    }
}

/// The marker and wrapper do not count: an empty source passes any ratio,
/// 0 included; a plain expression statement passes a ratio of 1.
#[test] fn ratio_small_sources() {
    for wrap in [false, true] {
        for r in [0.0, 1.0, 100.0] {
            let out = with_ratio("", wrap, r).unwrap();
            assert_eq!(out.code, transform("", &opts(wrap)).unwrap().code);
            assert!(with_ratio("   \n", wrap, r).is_ok());
            assert!(with_ratio("#!/usr/bin/env node\n", wrap, r).is_ok());
        }
        assert!(with_ratio("a", wrap, 2.0).is_ok());
        assert!(with_ratio("x = 1;", wrap, 1.0).is_ok());
        // Instrumentation itself grows member expressions many times over.
        assert!(matches!(with_ratio("a.b", wrap, 3.0), Err(Error::Limit(_))));
        assert!(with_ratio("a.b", wrap, 100.0).is_ok());
    }
}

/// Both limits apply.
#[test] fn bytes_and_ratio_combined() {
    let full = transform(SRC, &opts(false)).unwrap().code;
    let (n, b) = (full.len(), body(&full, false).len());
    let mut o = opts(false);
    o.max_output_ratio = Some(100.0);
    o.max_output_bytes = Some(n - 1);
    assert!(is_limit(transform(SRC, &o)));
    o.max_output_bytes = Some(n);
    assert!(transform(SRC, &o).is_ok());
    o.max_output_ratio = Some((b as f64 - 0.5) / SRC.len() as f64);
    assert!(is_limit(transform(SRC, &o)));
    o.max_output_ratio = Some(0.0);
    o.max_output_bytes = Some(usize::MAX);
    assert!(is_limit(transform(SRC, &o)));
}

#[test] fn invalid_ratio_is_transform_error() {
    for r in [-1.0, f64::NAN, f64::INFINITY] {
        let mut o = opts(false);
        o.max_output_ratio = Some(r);
        assert!(matches!(transform(SRC, &o), Err(Error::Transform(_))), "{r}");
    }
}

/// A large input (bigger than the kept worker's threshold) stops early with
/// a small limit, and the error carries the limit.
#[test] fn large_input_stops_with_limit() {
    let src = "var x = a.b + c[d] * e(f);\n".repeat(20_000);
    let mut o = opts(false);
    o.max_output_bytes = Some(1000);
    match transform(&src, &o) {
        Err(Error::Limit(m)) => assert!(m.contains("1000"), "{m}"),
        other => panic!("expected Limit, got {other:?}"),
    }
    // The limit check comes after parsing: a parse error wins.
    assert!(matches!(with_bytes("var = ;", false, 1), Err(Error::Parse { .. })));
}

/// Limit errors do not disturb later calls (kept worker).
#[test] fn limit_then_ok() {
    let full = transform(SRC, &opts(false)).unwrap();
    for _ in 0..3 {
        assert!(is_limit(with_bytes(SRC, false, 5)));
        assert_eq!(transform(SRC, &opts(false)).unwrap().code, full.code);
    }
    let mut o = opts(false);
    o.lowering = Lowering::None;
    o.max_output_bytes = Some(5);
    assert!(is_limit(transform("a.b", &o)));
}

#[test] fn display_and_features() {
    assert_eq!(Error::Limit("x".into()).to_string(), "limit exceeded: x");
    assert!(taintflow::FEATURES.contains(&"output-limit"));
    assert!(!taintflow::VERSION.is_empty());
}
