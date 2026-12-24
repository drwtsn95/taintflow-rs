//! `taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch] [INPUT|-]`

use std::io::{Read, Write};
use std::process::ExitCode;

use taintflow::{transform, Options, SourceType};

// mimalloc v3 here: the addon is on v2 only because v3 crashes a Node worker
// that loads it after another worker exited; a plain process is unaffected.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const USAGE: &str = "usage: taintflow-rs [--module] [--filename URL] [--source-map FILE] [--wrap-try-catch] [INPUT|-]";

fn run() -> Result<(), String> {
    let mut module = false;
    let mut wrap = false;
    let mut filename: Option<String> = None;
    let mut map_file: Option<String> = None;
    let mut input: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--module" => module = true,
            "--wrap-try-catch" => wrap = true,
            "--filename" => filename = Some(args.next().ok_or("--filename needs a value")?),
            "--source-map" => map_file = Some(args.next().ok_or("--source-map needs a file")?),
            "-h" | "--help" => {
                println!("{USAGE}");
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
    let mut opts = Options::new(
        if module { SourceType::Module } else { SourceType::Script },
        filename.unwrap_or_else(|| if input == "-" { "stdin".into() } else { input.clone() }),
    );
    opts.source_map = map_file.is_some();
    opts.wrap_try_catch = wrap;
    let out = transform(&source, &opts).map_err(|e| e.to_string())?;
    if let (Some(f), Some(m)) = (&map_file, &out.map) {
        std::fs::write(f, m).map_err(|e| format!("{f}: {e}"))?;
    }
    std::io::stdout().write_all(out.code.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("taintflow-rs: {m}");
            ExitCode::FAILURE
        }
    }
}
