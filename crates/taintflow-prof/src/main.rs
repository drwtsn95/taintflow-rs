//! `taintflow-prof [--module] [--runs N] [--hz HZ] [--flamegraph OUT.svg] [--top N] INPUT`
//!
//! Transforms INPUT (ES5 lowering, sourcemap on, as the addon does) once to
//! warm up, then `--runs` times while sampling with pprof (SIGPROF, works
//! without perf or root). Prints the median per-stage timings, the top
//! functions by self and by inclusive samples, and optionally writes an
//! inferno flamegraph.

use std::collections::HashMap;
use std::time::Duration;

use taintflow::{take_stage_timings, transform, Options, SourceType};

// mimalloc v3 here: the addon is on v2 only because v3 crashes a Node worker
// that loads it after another worker exited; a plain process is unaffected.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let mut module = false;
    let mut runs = 3usize;
    let mut hz = 997;
    let mut top = 25usize;
    let mut svg: Option<String> = None;
    let mut input: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--module" => module = true,
            "--runs" => runs = args.next().and_then(|v| v.parse().ok()).expect("--runs N"),
            "--hz" => hz = args.next().and_then(|v| v.parse().ok()).expect("--hz HZ"),
            "--top" => top = args.next().and_then(|v| v.parse().ok()).expect("--top N"),
            "--flamegraph" => svg = Some(args.next().expect("--flamegraph OUT.svg")),
            _ => input = Some(a),
        }
    }
    let input = input.expect("usage: taintflow-prof [--module] [--runs N] [--hz HZ] [--flamegraph OUT.svg] INPUT");
    let source = std::fs::read_to_string(&input).expect("read input");
    let opts = Options::new(if module { SourceType::Module } else { SourceType::Script }, input.clone());

    let out = transform(&source, &opts).expect("transform");
    eprintln!("input {} B, output {} B, map {} B", source.len(), out.code.len(), out.map.map_or(0, |m| m.len()));
    take_stage_timings();

    let guard = pprof::ProfilerGuardBuilder::default()
        .frequency(hz)
        .blocklist(&["libc", "libgcc", "pthread", "vdso"])
        .build()
        .expect("pprof");
    let mut per_stage: Vec<(&'static str, Vec<Duration>)> = vec![];
    let mut totals = vec![];
    for _ in 0..runs {
        let t = std::time::Instant::now();
        transform(&source, &opts).expect("transform");
        totals.push(t.elapsed());
        // Same stage name may repeat within one run (summed).
        let mut run: Vec<(&'static str, Duration)> = vec![];
        for (n, d) in take_stage_timings() {
            match run.iter_mut().find(|(m, _)| *m == n) {
                Some((_, x)) => *x += d,
                None => run.push((n, d)),
            }
        }
        for (n, d) in run {
            match per_stage.iter_mut().find(|(m, _)| *m == n) {
                Some((_, v)) => v.push(d),
                None => per_stage.push((n, vec![d])),
            }
        }
    }
    let report = guard.report().build().expect("report");

    let median = |v: &mut Vec<Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let total = median(&mut totals);
    println!("total (median of {runs}): {:.1} ms", total.as_secs_f64() * 1e3);
    println!("{:<30} {:>10} {:>7}", "stage", "ms", "%");
    for (n, v) in &mut per_stage {
        let m = median(v);
        println!("{:<30} {:>10.1} {:>6.1}%", n, m.as_secs_f64() * 1e3, 100.0 * m.as_secs_f64() / total.as_secs_f64());
    }

    // Self and inclusive sample counts per function.
    let mut self_n: HashMap<String, isize> = HashMap::new();
    let mut incl_n: HashMap<String, isize> = HashMap::new();
    let mut all = 0isize;
    for (frames, n) in &report.data {
        all += *n;
        let names: Vec<String> = frames
            .frames
            .iter()
            .flat_map(|f| f.iter().map(|s| s.name()))
            .collect();
        if let Some(first) = names.first() {
            *self_n.entry(short(first)).or_default() += n;
        }
        let mut seen = std::collections::HashSet::new();
        for name in &names {
            let s = short(name);
            if seen.insert(s.clone()) {
                *incl_n.entry(s).or_default() += n;
            }
        }
    }
    for (title, map) in [("self", &self_n), ("inclusive", &incl_n)] {
        let mut v: Vec<_> = map.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        println!("\ntop {top} by {title} samples ({all} samples):");
        for (name, n) in v.into_iter().take(top) {
            println!("{:>6.1}%  {}", 100.0 * *n as f64 / all as f64, name);
        }
    }
    if let Some(svg) = svg {
        let f = std::fs::File::create(&svg).expect("create svg");
        report.flamegraph(f).expect("flamegraph");
        eprintln!("flamegraph: {svg}");
    }
}

/// Function name without the trailing hash and generic noise.
fn short(name: &str) -> String {
    let s = name.rsplit_once("::h").filter(|(_, h)| h.len() == 16).map_or(name, |(a, _)| a);
    s.to_string()
}
