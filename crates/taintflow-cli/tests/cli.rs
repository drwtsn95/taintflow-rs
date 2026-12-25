use std::io::Write;
use std::process::{Command, Stdio};

fn run(args: &[&str], stdin: &str) -> (i32, String, String) {
    run_bytes(args, stdin.as_bytes())
}

fn run_bytes(args: &[&str], stdin: &[u8]) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_taintflow-rs"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin).unwrap();
    let o = c.wait_with_output().unwrap();
    (o.status.code().unwrap(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

#[test] fn stdin_ok() {
    let (c, out, _) = run(&["-"], "a.b\n");
    assert_eq!(c, 0);
    assert!(out.starts_with("/* taintflow:transformed */"), "{out}");
}
#[test] fn parse_error_nonzero() {
    let (c, out, err) = run(&["-"], "a b");
    assert_ne!(c, 0);
    assert!(out.is_empty());
    assert!(!err.is_empty());
}
#[test] fn module_wrap_and_map() {
    let map = std::env::temp_dir().join(format!("tf-cli-{}.map", std::process::id()));
    let (c, out, _) = run(&["--module", "--wrap-try-catch", "--filename", "u.js", "--source-map", map.to_str().unwrap()], "export const a = 1;");
    assert_eq!(c, 0);
    assert!(out.starts_with("try {/* taintflow:transformed */"), "{out}");
    let m = std::fs::read_to_string(&map).unwrap();
    assert!(m.contains("\"u.js\""), "{m}");
    let _ = std::fs::remove_file(map);
}

/// Not valid UTF-8: decoded with U+FFFD for each invalid sequence, as a
/// browser decodes a UTF-8 script (used to be refused).
#[test] fn non_utf8_input_is_decoded_lossily() {
    let (c, out, err) = run_bytes(&["-"], b"x = '\xff\xfe';\n");
    assert_eq!(c, 0, "{err}");
    assert!(out.contains("x=\"\u{FFFD}\u{FFFD}\""), "{out}");
}

/// Too deeply nested input is an error (exit 1), not a crash.
#[test] fn too_deep_input_is_an_error() {
    let src = format!("x={}1;", "a+".repeat(500_000));
    let (c, out, err) = run(&["-"], &src);
    assert_eq!(c, 1, "{err}");
    assert!(out.is_empty());
    assert!(err.contains("input nesting too deep"), "{err}");
}

/// Output limits: over the limit is an error (exit 1), at the limit not.
#[test] fn output_limit() {
    let (c, full, _) = run(&["-"], "a.b\n");
    assert_eq!(c, 0);
    let n = full.len().to_string();
    let (c, out, _) = run(&["--max-output-bytes", &n, "-"], "a.b\n");
    assert_eq!((c, out), (0, full.clone()));
    let less = (full.len() - 1).to_string();
    let (c, out, err) = run(&["--max-output-bytes", &less, "-"], "a.b\n");
    assert_eq!(c, 1);
    assert!(out.is_empty());
    assert!(err.contains("limit exceeded: output exceeds"), "{err}");
    let (c, _, err) = run(&["--max-output-ratio", "1", "-"], "a.b\n");
    assert_eq!(c, 1);
    assert!(err.contains("limit exceeded"), "{err}");
    let (c, _, err) = run(&["--max-output-ratio", "nan", "-"], "a.b\n");
    assert_eq!(c, 1);
    assert!(err.contains("invalid ratio"), "{err}");
}
