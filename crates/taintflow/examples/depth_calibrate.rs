//! Calibration of the parser nesting limit (`stack::MAX_NESTING`).
//!
//! `cargo run --release -p taintflow --features calibrate --example depth_calibrate -- calibrate [MAX_NESTING] [JOBS] [SHAPE…]`
//!
//! For every input shape below (each nests one construct `n` times), with the
//! parser limited to MAX_NESTING levels (default: the built-in limit):
//! - `n_max`: the deepest `n` that is still accepted;
//! - `stack`: the smallest stack (MiB) on which the whole pipeline handles
//!   `n_max` without overflowing, i.e. what the limit costs for that shape;
//! - `refused`: `2·n_max` must fail with the nesting error, not crash, on the
//!   stack `transform` really uses.
//!
//! Each run is a child process (`run SHAPE N STACK_MIB MAX_NESTING`), so a
//! stack overflow is observed as a signal. A shape that is never refused is
//! reported as UNBOUNDED: a recursion the limit does not cover.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use taintflow::{transform_on_stack, Error, Options, SourceType};

fn rep(s: &str, n: usize) -> String {
    s.repeat(n)
}

fn labels(n: usize) -> String {
    (0..n).map(|i| format!("l{i}:")).collect()
}

/// (name, source type, generator)
type Shape = (&'static str, SourceType, fn(usize) -> String);

const S: SourceType = SourceType::Script;
const M: SourceType = SourceType::Module;

const SHAPES: &[Shape] = &[
    ("bin_add", S, |n| format!("x={}1;", rep("a+", n))),
    ("bin_mixed", S, |n| format!("x={}1;", rep("a*b+", n))),
    ("bin_cmp", S, |n| format!("x={}1;", rep("a<", n))),
    ("bin_in", S, |n| format!("x={}b;", rep("a in ", n))),
    ("logical", S, |n| format!("x={}c;", rep("a||b&&", n))),
    ("exponent", S, |n| format!("x={}1;", rep("a**", n))),
    ("nullish", S, |n| format!("x={}1;", rep("a??", n))),
    ("opt_nullish", S, |n| format!("x={}1;", rep("a?.b??", n))),
    ("assign", S, |n| format!("{}1;", rep("a=", n))),
    ("assign_add", S, |n| format!("{}1;", rep("a+=", n))),
    ("assign_exp", S, |n| format!("{}2;", rep("a**=", n))),
    ("assign_logical", S, |n| format!("{}1;", rep("a||=", n))),
    ("assign_nullish", S, |n| format!("{}1;", rep("a??=", n))),
    ("parens", S, |n| format!("{}1{};", rep("(", n), rep(")", n))),
    ("seq_parens", S, |n| format!("x={}1{};", rep("(a,", n), rep(")", n))),
    ("arrays", S, |n| format!("x={}{};", rep("[", n), rep("]", n))),
    ("spread_arrays", S, |n| format!("x={}a{};", rep("[...", n), rep("]", n))),
    ("objects", S, |n| format!("x={}1{};", rep("{a:", n), rep("}", n))),
    ("object_spread", S, |n| format!("x={}a{};", rep("{...", n), rep("}", n))),
    ("computed_keys", S, |n| format!("x={}a{};", rep("{[", n), rep("]:1}", n))),
    ("object_methods", S, |n| format!("x={}1{};", rep("{m(){return ", n), rep("}}", n))),
    ("getters", S, |n| format!("x={}1{};", rep("{get m(){return ", n), rep("}}", n))),
    ("not", S, |n| format!("x={}a;", rep("!", n))),
    ("neg", S, |n| format!("x={}a;", rep("- ", n))),
    ("typeof", S, |n| format!("x={}a;", rep("typeof ", n))),
    ("void", S, |n| format!("x={}a;", rep("void ", n))),
    ("delete", S, |n| format!("x={}a.b;", rep("delete ", n))),
    ("new", S, |n| format!("x={}X;", rep("new ", n))),
    ("new_args", S, |n| format!("x={}{};", rep("new X(", n), rep(")", n))),
    ("call_args", S, |n| format!("x={}1{};", rep("f(", n), rep(")", n))),
    ("member", S, |n| format!("x=a{};", rep(".b", n))),
    ("computed", S, |n| format!("x=a{};", rep("[0]", n))),
    ("calls", S, |n| format!("x=f{};", rep("()", n))),
    ("call_member", S, |n| format!("x=f{};", rep("().a", n))),
    ("opt_member", S, |n| format!("x=a{};", rep("?.b", n))),
    ("opt_call", S, |n| format!("x=a{};", rep("?.()", n))),
    ("opt_method", S, |n| format!("x=a{};", rep("?.b()", n))),
    ("tagged", S, |n| format!("x=f{};", rep("``", n))),
    ("template_nest", S, |n| format!("x={}1{};", rep("`${", n), rep("}`", n))),
    ("template_flat", S, |n| format!("x=`{}`;", rep("${a}b", n))),
    ("ternary_alt", S, |n| format!("x={}c;", rep("a?b:", n))),
    ("ternary_cons", S, |n| format!("x={}b{};", rep("a?", n), rep(":c", n))),
    ("arrows", S, |n| format!("x={}1;", rep("a=>", n))),
    ("arrows_paren", S, |n| format!("x={}1;", rep("()=>", n))),
    ("arrow_iife", S, |n| format!("{}1{};", rep("(()=>", n), rep(")()", n))),
    ("async_arrows", S, |n| format!("x={}1;", rep("async()=>", n))),
    ("async_arrows_await", S, |n| format!("x={}1{};", rep("async()=>await(", n), rep(")", n))),
    ("fn_expr", S, |n| format!("x={}1{};", rep("function(){return ", n), rep("}", n))),
    ("fn_decl", S, |n| format!("{}{}", rep("function f(){", n), rep("}", n))),
    ("iife", S, |n| format!("{}{}", rep("(function(){", n), rep("})();", n))),
    ("async_fn", S, |n| format!("{}{}", rep("async function f(){await 1;", n), rep("}", n))),
    ("generator", S, |n| format!("{}{}", rep("function*g(){yield 1;", n), rep("}", n))),
    ("async_generator", S, |n| format!("{}{}", rep("async function*g(){yield await 1;", n), rep("}", n))),
    ("async_arrow_block", S, |n| format!("x={}1{};", rep("async()=>{await 1;return ", n), rep("}", n))),
    ("async_method", S, |n| format!("x={}1{};", rep("{async m(){await 1;return ", n), rep("}}", n))),
    ("class_async", S, |n| format!("x={}1{};", rep("class{async m(){await 1;return ", n), rep("}}", n))),
    ("for_await", S, |n| format!("{}{}", rep("async function f(){for await(const x of y){", n), rep("}}", n))),
    ("async_for_of_let", S, |n| {
        format!("{}{}", rep("async function f(){for(let x of await y){g(()=>x);", n), rep("}}", n))
    }),
    ("yield_chain", S, |n| format!("function*g(){{x={}1}}", rep("yield ", n))),
    ("await_chain", S, |n| format!("async function f(){{x={}1}}", rep("await ", n))),
    ("tla_chain", M, |n| format!("x={}1;", rep("await ", n))),
    ("bin_add_module", M, |n| format!("x={}1;", rep("a+", n))),
    ("blocks", S, |n| format!("{}{}", rep("{", n), rep("}", n))),
    ("let_blocks", S, |n| format!("{}f(a){}", rep("{let a=1;", n), rep("}", n))),
    ("if", S, |n| format!("{}x;", rep("if(a)", n))),
    ("if_blocks", S, |n| format!("{}{}", rep("if(a){", n), rep("}", n))),
    ("else_if", S, |n| format!("if(a)x;{}", rep("else if(a)x;", n))),
    ("else_if_blocks", S, |n| format!("if(a){{}}{}", rep("else if(a){}", n))),
    ("else_nest", S, |n| format!("{}x;{}", rep("if(a)", n), rep("else x;", n))),
    ("for", S, |n| format!("{}x;", rep("for(;;)", n))),
    ("for_in", S, |n| format!("{}x;", rep("for(a in b)", n))),
    ("for_of", S, |n| format!("{}x;", rep("for(a of b)", n))),
    ("for_let_closure", S, |n| format!("{}f(()=>i);{}", rep("for(let i=0;;){", n), rep("}", n))),
    ("while", S, |n| format!("{}x;", rep("while(a)", n))),
    ("do_while", S, |n| format!("{}x;{}", rep("do ", n), rep("while(a);", n))),
    ("labels", S, |n| format!("{}x;", labels(n))),
    ("with", S, |n| format!("{}x;", rep("with(a)", n))),
    ("try", S, |n| format!("{}{}", rep("try{", n), rep("}catch(e){}", n))),
    ("switch", S, |n| format!("{}{}", rep("switch(a){case 1:", n), rep("}", n))),
    ("class_methods", S, |n| format!("x={}1{};", rep("class{m(){return ", n), rep("}}", n))),
    ("class_extends", S, |n| format!("x={}B{};", rep("class extends ", n), rep("{}", n))),
    ("class_fields", S, |n| format!("x={}1{};", rep("class{x=", n), rep("}", n))),
    ("class_super", S, |n| {
        format!("x={}1{};", rep("class extends B{constructor(){super();this.x=", n), rep("}}", n))
    }),
    ("var_array_pat", S, |n| format!("var {}a{}=x;", rep("[", n), rep("]", n))),
    ("var_object_pat", S, |n| format!("var {}b{}=x;", rep("{a:", n), rep("}", n))),
    ("var_default_pat", S, |n| format!("var {}1{}=x;", rep("[a=", n), rep("]", n))),
    ("assign_array_pat", S, |n| format!("{}a{}=x;", rep("[", n), rep("]", n))),
    ("assign_object_pat", S, |n| format!("({}b{}=x);", rep("{a:", n), rep("}", n))),
    ("param_pat", S, |n| format!("function f({}a{}){{}}", rep("[", n), rep("]", n))),
    ("arrow_param_pat", S, |n| format!("x=({}a{})=>1;", rep("[", n), rep("]", n))),
];

const NCAP: usize = 4_000_000;

fn opts(source_type: SourceType) -> Options {
    Options::new(source_type, "u.js")
}

/// Child: one transform; prints the outcome.
fn run(shape: &str, n: usize, stack_mib: usize, max_nesting: u32) {
    let (_, st, gen) = SHAPES.iter().find(|s| s.0 == shape).expect("shape");
    let src = gen(n);
    let r = transform_on_stack(&src, &opts(*st), stack_mib << 20, max_nesting);
    match r {
        Ok(_) => println!("ok"),
        Err(Error::Transform(m)) if m.contains("nesting too deep") => println!("deep"),
        Err(e) => println!("error {e}"),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Ok,
    Deep,
    Error(String),
    Crash(String),
    Timeout,
}

/// Runs longer than this count as a failure (some shapes are superlinear in
/// SWC's passes: calibrate those with a smaller MAX_NESTING, see below).
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

fn child(shape: &str, n: usize, stack_mib: usize, max_nesting: u32) -> Outcome {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["run", shape, &n.to_string(), &stack_mib.to_string(), &max_nesting.to_string()])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let t0 = std::time::Instant::now();
    let status = loop {
        if let Some(s) = c.try_wait().unwrap() {
            break s;
        }
        if t0.elapsed() > TIMEOUT {
            let _ = c.kill();
            let _ = c.wait();
            return Outcome::Timeout;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let mut stdout = String::new();
    std::io::Read::read_to_string(&mut c.stdout.take().unwrap(), &mut stdout).unwrap();
    let line = stdout.trim();
    if !status.success() || line.is_empty() {
        return Outcome::Crash(format!("{status:?}"));
    }
    match line {
        "ok" => Outcome::Ok,
        "deep" => Outcome::Deep,
        l => Outcome::Error(l.chars().take(120).collect()),
    }
}

const BIG: usize = 8 << 10; // MiB

fn calibrate_shape(shape: &str, max_nesting: u32, real_stack_mib: usize) -> String {
    match child(shape, 3, 64, max_nesting) {
        Outcome::Ok => {}
        o => return format!("{shape}\tBAD SHAPE {o:?}"),
    }
    // n_max: exponential search, then bisection.
    let (mut lo, mut hi) = (3usize, 0usize);
    let mut n = 16;
    while n <= NCAP {
        match child(shape, n, BIG, max_nesting) {
            Outcome::Ok => lo = n,
            Outcome::Deep => {
                hi = n;
                break;
            }
            o => return format!("{shape}\tn={n}: {o:?}"),
        }
        n *= 2;
    }
    if hi == 0 {
        return format!("{shape}\tUNBOUNDED (accepted n={lo})");
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        match child(shape, mid, BIG, max_nesting) {
            Outcome::Ok => lo = mid,
            Outcome::Deep => hi = mid,
            o => return format!("{shape}\tn={mid}: {o:?}"),
        }
    }
    let n_max = lo;
    // Smallest stack (MiB) for n_max.
    let (mut s_lo, mut s_hi) = (0usize, BIG);
    while s_hi - s_lo > 1 {
        let mid = (s_lo + s_hi) / 2;
        match child(shape, n_max, mid, max_nesting) {
            Outcome::Ok => s_hi = mid,
            Outcome::Crash(_) => s_lo = mid,
            o => return format!("{shape}\tstack {mid}: {o:?}"),
        }
    }
    let refused = child(shape, 2 * n_max, real_stack_mib, max_nesting);
    let at_limit = child(shape, n_max, real_stack_mib, max_nesting);
    let units = max_nesting as f64 / n_max as f64;
    let bytes_per_unit = (s_hi << 20) as f64 / max_nesting as f64;
    format!(
        "{shape}\tmax_nesting={max_nesting}\tn_max={n_max}\tunits/level={units:.2}\tstack={s_hi}MiB\tbytes/unit={bytes_per_unit:.0}\tat_limit@{real_stack_mib}={at_limit:?}\trefused@{real_stack_mib}={refused:?}"
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("run") => run(&args[1], args[2].parse().unwrap(), args[3].parse().unwrap(), args[4].parse().unwrap()),
        Some("calibrate") => {
            let max_nesting: u32 = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(taintflow::MAX_NESTING);
            let jobs: usize = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(16);
            let only: Vec<&str> = args.iter().skip(3).map(|s| s.as_str()).collect();
            let real_stack_mib = if cfg!(debug_assertions) { 4 << 10 } else { 512 };
            // `SHAPE` or `SHAPE:MAX_NESTING` (a smaller limit for shapes that
            // SWC handles in superlinear time; bytes/unit does not depend on it).
            let only: Vec<(&str, u32)> = only
                .iter()
                .map(|a| match a.split_once(':') {
                    Some((s, m)) => (s, m.parse().unwrap()),
                    None => (*a, max_nesting),
                })
                .collect();
            let shapes: Vec<(&str, u32)> = if only.is_empty() {
                SHAPES.iter().map(|s| (s.0, max_nesting)).collect()
            } else {
                only
            };
            let next = AtomicUsize::new(0);
            let lines = Mutex::new(vec![]);
            std::thread::scope(|sc| {
                for _ in 0..jobs {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some(&(shape, m)) = shapes.get(i) else { break };
                        let line = calibrate_shape(shape, m, real_stack_mib);
                        eprintln!("{line}");
                        lines.lock().unwrap().push((i, line));
                    });
                }
            });
            let mut lines = lines.into_inner().unwrap();
            lines.sort();
            println!("# max_nesting={max_nesting}");
            for (_, l) in lines {
                println!("{l}");
            }
        }
        _ => eprintln!("usage: depth_calibrate calibrate [MAX_NESTING] [JOBS] [SHAPE…] | run SHAPE N STACK_MIB MAX_NESTING"),
    }
}
