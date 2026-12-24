//! Stress tests of the kept big-stack worker (inputs of 8 KiB or less).
//! Own test binary: the panic hook is silenced for the whole process.

use std::sync::Mutex;

use taintflow::{transform, Error, Lowering, Options, SourceType};

/// The tests run one at a time (the RSS one measures the whole process).
static SERIAL: Mutex<()> = Mutex::new(());

fn opts(lowering: Lowering) -> Options {
    let mut o = Options::new(SourceType::Script, "u.js");
    o.lowering = lowering;
    o
}

/// A panicking job must not lose the next job queued to the same worker
/// (it used to retire after a panic, racing with the caller's next send).
#[test]
fn panics_alternating_with_jobs_never_lose_a_result() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let es5 = opts(Lowering::Es5);
    let none = opts(Lowering::None);
    let ok = transform("var a = b.c;", &es5).unwrap();
    // A lost reply is a timing race: many iterations where it is cheap.
    let iterations = if cfg!(debug_assertions) { 3000 } else { 20_000 };
    for i in 0..iterations {
        match transform("f(...a)", &none) {
            Err(Error::Internal(m)) => assert!(m.starts_with("panic"), "{i}: {m}"),
            other => panic!("{i}: expected a panic error, got {other:?}"),
        }
        match transform("var = ;", &es5) {
            Err(Error::Parse { .. }) => {}
            other => panic!("{i}: expected a parse error, got {other:?}"),
        }
        assert_eq!(transform("var a = b.c;", &es5).unwrap().code, ok.code, "{i}");
    }
}

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// SWC interns identifiers and strings of 8..512 bytes in a per-thread
/// store; on the kept worker it must not grow with every distinct name seen.
#[test]
fn interned_strings_do_not_accumulate() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = opts(Lowering::Es5);
    // 30 distinct ~60-byte names per script that lowering renames
    // (shadowing `let`s become `name1`: atoms made at run time).
    let script = |n: usize| -> String {
        (0..30)
            .map(|k| {
                let name = format!("identifier_that_is_long_enough_to_be_interned_{n}_{k}");
                format!("let {name}=1;{{let {name}=2;f({name});}}")
            })
            .collect()
    };
    assert!(script(3199).len() <= 8 << 10, "must run on the kept worker");
    for n in 0..200 {
        transform(&script(n), &o).unwrap();
    }
    let before = rss_kib();
    for n in 200..3200 {
        transform(&script(n), &o).unwrap();
    }
    let grown = rss_kib().saturating_sub(before);
    // 90 000 distinct renamed identifiers: ~20 MiB if they were all kept.
    eprintln!("RSS grew by {grown} KiB");
    assert!(grown < 8 << 10, "RSS grew by {grown} KiB");
}
