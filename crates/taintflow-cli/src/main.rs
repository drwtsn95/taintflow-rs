//! `taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch]
//! [--max-output-bytes N] [--max-output-ratio R] [--options JSON] [INPUT|-]`, or
//! `taintflow-rs serve [...]` (`serve`).

use std::io::{Read, Write};
use std::process::ExitCode;

use taintflow::options::Decoder;
use taintflow::transform;

mod serve;

/// This build: crate version, git commit and dirty state (`build.rs`).
pub const BUILD_VERSION: &str = env!("TAINTFLOW_BUILD_VERSION");

mod alloc;

#[global_allocator]
static GLOBAL: alloc::Capped = alloc::Capped;

const USAGE: &str = "usage: taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch] \
[--max-output-bytes BYTES] [--max-output-ratio R] [--options JSON] [INPUT|-]
       taintflow-rs serve [--max-output-bytes BYTES] [--max-output-ratio R] [--max-memory BYTES] [--max-frame-bytes BYTES]
       taintflow-rs --version
BYTES: an integer with an optional K, M or G suffix (powers of 1024); R: a decimal number;
JSON: an options object as in serve requests (applied after the other flags)";

/// A byte count, optionally with a binary suffix `K`, `M` or `G`.
fn parse_bytes(opt: &str, v: &str) -> Result<usize, String> {
    let (num, mul) = match v.as_bytes().last() {
        Some(b'K' | b'k') => (&v[..v.len() - 1], 1usize << 10),
        Some(b'M' | b'm') => (&v[..v.len() - 1], 1 << 20),
        Some(b'G' | b'g') => (&v[..v.len() - 1], 1 << 30),
        _ => (v, 1),
    };
    num.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_mul(mul))
        .ok_or_else(|| format!("{opt}: invalid byte count {v:?}"))
}

/// A finite, non-negative ratio.
fn parse_ratio(opt: &str, v: &str) -> Result<f64, String> {
    match v.parse::<f64>() {
        Ok(r) if r.is_finite() && r >= 0.0 => Ok(r),
        _ => Err(format!("{opt}: invalid ratio {v:?}")),
    }
}

fn run() -> Result<(), String> {
    let mut module = false;
    let mut wrap = false;
    let mut filename: Option<String> = None;
    let mut map_file: Option<String> = None;
    let mut input: Option<String> = None;
    let mut max_bytes = None;
    let mut max_ratio = None;
    let mut options: Option<serde_json::Map<String, serde_json::Value>> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--max-output-bytes" => {
                max_bytes = Some(parse_bytes(&a, &args.next().ok_or("--max-output-bytes needs a value")?)?);
            }
            "--max-output-ratio" => {
                max_ratio = Some(parse_ratio(&a, &args.next().ok_or("--max-output-ratio needs a value")?)?);
            }
            "--options" => {
                let v = args.next().ok_or("--options needs a value")?;
                match serde_json::from_str(&v) {
                    Ok(serde_json::Value::Object(o)) => options = Some(o),
                    Ok(_) => return Err("--options must be a JSON object".into()),
                    Err(e) => return Err(format!("--options: invalid JSON: {e}")),
                }
            }
            "--module" => module = true,
            "--wrap-try-catch" => wrap = true,
            "--filename" => filename = Some(args.next().ok_or("--filename needs a value")?),
            "--source-map" => map_file = Some(args.next().ok_or("--source-map needs a file")?),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("taintflow-rs {BUILD_VERSION}");
                return Ok(());
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}\n{USAGE}")),
            _ if input.is_some() => return Err(format!("unexpected argument {a}\n{USAGE}")),
            _ => input = Some(a),
        }
    }
    let input = input.unwrap_or_else(|| "-".into());
    let bytes = if input == "-" {
        let mut b = vec![];
        std::io::stdin().read_to_end(&mut b).map_err(|e| format!("stdin: {e}"))?;
        b
    } else {
        std::fs::read(&input).map_err(|e| format!("{input}: {e}"))?
    };
    // Input that is not valid UTF-8 is decoded like a browser decodes a
    // UTF-8 script: every invalid sequence becomes U+FFFD.
    let source = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    // The flags as a job description, decoded like a serve request (job
    // fields, then the options; `--options` keys override the flags).
    let job = serde_json::json!({
        "sourceType": if module { "module" } else { "script" },
        "filename": filename.unwrap_or_else(|| if input == "-" { "stdin".into() } else { input.clone() }),
    });
    let mut flags = serde_json::json!({"sourceMap": map_file.is_some(), "wrapTryCatch": wrap});
    let flags = flags.as_object_mut().expect("an object");
    flags.extend(options.unwrap_or_default());
    let job = job.as_object().expect("an object");
    let mut opts = taintflow::options::job(&Decoder::new(job, "")).map_err(|e| e.to_string())?;
    taintflow::options::apply(&mut opts, &Decoder::new(&*flags, "options")).map_err(|e| e.to_string())?;
    opts.max_output_bytes = max_bytes;
    opts.max_output_ratio = max_ratio;
    let out = transform(&source, &opts).map_err(|e| e.to_string())?;
    if let (Some(f), Some(m)) = (&map_file, &out.map) {
        std::fs::write(f, m).map_err(|e| format!("{f}: {e}"))?;
    }
    std::io::stdout().write_all(out.code.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("serve") {
        return serve_main();
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("taintflow-rs: {m}");
            ExitCode::FAILURE
        }
    }
}

/// Exit codes: 0 at end of input, 2 after a protocol error (an error frame
/// without id was sent), 1 on an I/O error or bad arguments.
fn serve_main() -> ExitCode {
    let cfg = match serve::parse_args(std::env::args().skip(2)) {
        Ok(Some(c)) => c,
        Ok(None) => return ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("taintflow-rs serve: {m}");
            return ExitCode::FAILURE;
        }
    };
    match serve::run(&cfg) {
        serve::Stop::Eof => ExitCode::SUCCESS,
        serve::Stop::Protocol => ExitCode::from(serve::EXIT_PROTOCOL),
        serve::Stop::Io(e) => {
            eprintln!("taintflow-rs serve: {e}");
            ExitCode::FAILURE
        }
    }
}
