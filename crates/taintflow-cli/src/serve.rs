//! `taintflow-rs serve`: one transform at a time over stdin/stdout.
//!
//! Frames in both directions: a 4-byte little-endian length, then that many
//! bytes of UTF-8 JSON. The server first sends a `hello` frame, then answers
//! each request frame with one response frame, in order. Protocol in
//! README.md ("Server mode").

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, Read, Write};

use serde_json::value::RawValue;
use serde_json::{json, Value};
use taintflow::{transform, Error, Lowering, Options, SourceType};

pub const USAGE: &str = "usage: taintflow-rs serve [--max-output-bytes BYTES] [--max-output-ratio R] [--max-memory BYTES[K|M|G]] [--max-frame-bytes BYTES[K|M|G]]";

/// Default `--max-frame-bytes`: 1 GiB (or `--max-memory` if smaller).
const DEFAULT_MAX_FRAME: usize = 1 << 30;

/// Protocol version announced in the handshake.
const PROTOCOL: u32 = 1;

/// Exit code after a protocol error (bad frame or invalid JSON).
pub const EXIT_PROTOCOL: u8 = 2;

/// Process options.
#[derive(Default)]
pub struct Config {
    pub max_output_bytes: Option<usize>,
    pub max_output_ratio: Option<f64>,
    pub max_memory: Option<usize>,
    pub max_frame_bytes: Option<usize>,
}

impl Config {
    /// The largest request frame accepted.
    fn max_frame(&self) -> usize {
        self.max_frame_bytes.unwrap_or_else(|| self.max_memory.map_or(DEFAULT_MAX_FRAME, |m| m.min(DEFAULT_MAX_FRAME)))
    }
}

pub fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Config>, String> {
    let mut c = Config::default();
    let mut args = args;
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--max-output-bytes" => c.max_output_bytes = Some(crate::parse_bytes(&a, &value()?)?),
            "--max-output-ratio" => c.max_output_ratio = Some(crate::parse_ratio(&a, &value()?)?),
            "--max-memory" => match crate::parse_bytes(&a, &value()?)? {
                0 => return Err(format!("--max-memory must be positive\n{USAGE}")),
                n => c.max_memory = Some(n),
            },
            "--max-frame-bytes" => c.max_frame_bytes = Some(crate::parse_bytes(&a, &value()?)?),
            // On stderr: stdout carries nothing but frames in this mode.
            "-h" | "--help" => {
                eprintln!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                eprintln!("taintflow-rs {}", crate::BUILD_VERSION);
                return Ok(None);
            }
            _ => return Err(format!("unexpected argument {a}\n{USAGE}")),
        }
    }
    Ok(Some(c))
}

/// Why serving stopped.
pub enum Stop {
    /// End of input at a frame boundary.
    Eof,
    /// A bad frame; an error frame (without id) has been sent.
    Protocol,
    /// stdin/stdout failed (e.g. the client went away).
    Io(io::Error),
}

pub fn run(cfg: &Config) -> Stop {
    if let Some(n) = cfg.max_memory {
        crate::alloc::set_cap(n);
    }
    quiet_worker_panics();
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = match frame_output() {
        Ok(o) => o,
        Err(e) => return Stop::Io(e),
    };
    let hello = json!({"type": "hello", "version": crate::BUILD_VERSION, "protocol": PROTOCOL, "features": taintflow::FEATURES});
    let mut frame = vec![0; 4];
    serde_json::to_writer(&mut frame, &hello).expect("writing to a Vec");
    if let Err(e) = send(&mut output, &mut frame) {
        return Stop::Io(e);
    }
    loop {
        let body = match read_frame(&mut input, cfg.max_frame()) {
            Ok(Some(b)) => b,
            Ok(None) => return Stop::Eof,
            Err(FrameError::Io(e)) => return Stop::Io(e),
            Err(FrameError::Bad(m)) => return protocol_error(&mut output, &m),
        };
        let req = match parse_request(&body) {
            Ok(r) => r,
            Err(m) => return protocol_error(&mut output, &m),
        };
        drop(body);
        let mut frame = match req.job {
            Ok((source, opts)) => respond(&req.id, transform(&source, &with_limits(opts, cfg))),
            Err(m) => error_frame(Some(&req.id), "Transform", &m, None),
        };
        if let Err(e) = send(&mut output, &mut frame) {
            return Stop::Io(e);
        }
    }
}

fn with_limits(mut opts: Options, cfg: &Config) -> Options {
    opts.max_output_bytes = cfg.max_output_bytes;
    opts.max_output_ratio = cfg.max_output_ratio;
    opts
}

fn protocol_error(out: &mut impl Write, message: &str) -> Stop {
    match send(out, &mut error_frame(None, "Transform", message, None)) {
        Ok(()) => Stop::Protocol,
        Err(e) => Stop::Io(e),
    }
}

enum FrameError {
    Io(io::Error),
    Bad(String),
}

/// The next frame's body; `None` at end of input before a new frame. A
/// length over `max` is refused before its body is read (a garbled length
/// would otherwise swallow the following requests).
fn read_frame(r: &mut impl Read, max: usize) -> Result<Option<Vec<u8>>, FrameError> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(FrameError::Bad("truncated frame header".into())),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(FrameError::Bad(format!("frame of {len} bytes exceeds the limit of {max} bytes")));
    }
    // Exactly `len` bytes, allocated once (`read_to_end` on `take(len)`
    // does not grow a buffer that already holds `len`).
    let mut body = Vec::new();
    body.try_reserve_exact(len)
        .map_err(|_| FrameError::Bad(format!("cannot allocate a frame of {len} bytes")))?;
    r.take(len as u64).read_to_end(&mut body).map_err(FrameError::Io)?;
    if body.len() < len {
        return Err(FrameError::Bad(format!("truncated frame: {} of {len} bytes", body.len())));
    }
    Ok(Some(body))
}

/// Sends `frame` (4 spare bytes for the length, then the JSON body).
fn send(out: &mut impl Write, frame: &mut [u8]) -> io::Result<()> {
    let len = frame.len() - 4;
    let len = u32::try_from(len).map_err(|_| io::Error::other("frame too large"))?;
    frame[..4].copy_from_slice(&len.to_le_bytes());
    out.write_all(frame)?;
    out.flush()
}

struct Request {
    /// The request id, re-serialised (an integer).
    id: String,
    job: Result<(String, Options), String>,
}

/// A request; `Err` is a protocol error (the frame cannot be answered: not
/// JSON, not an object, or without an integer `id`).
fn parse_request(body: &[u8]) -> Result<Request, String> {
    // Fields are kept raw first, so that a field of the wrong type is a
    // per-request error (answered with the id) and `source` is decoded once.
    let fields: HashMap<Cow<str>, &RawValue> =
        serde_json::from_slice(body).map_err(|e| format!("invalid request JSON: {e}"))?;
    let id = match fields.get("id").map(|r| serde_json::from_str::<Value>(r.get())) {
        Some(Ok(Value::Number(n))) if n.is_i64() || n.is_u64() => n.to_string(),
        _ => return Err("request without an integer id".into()),
    };
    Ok(Request { id, job: parse_job(&fields) })
}

fn parse_job(fields: &HashMap<Cow<str>, &RawValue>) -> Result<(String, Options), String> {
    let source = match fields.get("source") {
        Some(raw) => decode_source(raw).ok_or_else(|| format!("source must be a string, got {}", describe(raw)))?,
        None => return Err("source must be a string, got nothing".into()),
    };
    let field = |k: &str| -> Result<Value, String> {
        match fields.get(k) {
            Some(r) => serde_json::from_str(r.get()).map_err(|e| e.to_string()),
            None => Ok(Value::Null),
        }
    };
    let source_type = match field("sourceType")? {
        Value::String(s) if s == "script" => SourceType::Script,
        Value::String(s) if s == "module" => SourceType::Module,
        v => return Err(format!("sourceType must be 'script' or 'module', got {}", describe_value(&v))),
    };
    let filename = match field("filename")? {
        Value::String(s) => s,
        v => return Err(format!("filename must be a string, got {}", describe_value(&v))),
    };
    let mut opts = Options::new(source_type, filename);
    let options = match field("options")? {
        Value::Null => serde_json::Map::new(),
        Value::Object(o) => o,
        v => return Err(format!("options must be an object, got {}", describe_value(&v))),
    };
    // Unknown keys are ignored (forward compatibility); `null` is the default.
    for (k, v) in &options {
        match (k.as_str(), v) {
            (_, Value::Null) => {}
            ("sourceMap", Value::Bool(b)) => opts.source_map = *b,
            ("wrapTryCatch", Value::Bool(b)) => opts.wrap_try_catch = *b,
            ("sourceMap" | "wrapTryCatch", v) => {
                return Err(format!("options.{k} must be a boolean, got {}", describe_value(v)));
            }
            // Internal (contract tests), as `_lowering` of the Node addon.
            ("_lowering", Value::String(s)) if s == "es5" => opts.lowering = Lowering::Es5,
            ("_lowering", Value::String(s)) if s == "none" => opts.lowering = Lowering::None,
            ("_lowering", v) => return Err(format!("options._lowering must be 'es5' or 'none', got {}", describe_value(v))),
            _ => {}
        }
    }
    Ok((source, opts))
}

/// The source string. Lone surrogates (`"\ud800"`, which JSON encoders emit
/// for JS strings) become U+FFFD, as they do through the Node addon.
fn decode_source(raw: &RawValue) -> Option<String> {
    use serde::Deserializer as _;
    struct Bytes;
    impl<'de> serde::de::Visitor<'de> for Bytes {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a string")
        }
        fn visit_bytes<E>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }
        fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(v)
        }
    }
    if !raw.get().starts_with('"') {
        return None;
    }
    // Strings deserialised as bytes accept lone surrogates (as WTF-8).
    let bytes = serde_json::Deserializer::from_str(raw.get()).deserialize_bytes(Bytes).ok()?;
    Some(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => wtf8_lossy(e.into_bytes()),
    })
}

/// WTF-8 (UTF-8 plus encoded surrogates) to UTF-8, a U+FFFD per surrogate.
fn wtf8_lossy(bytes: Vec<u8>) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0xED && bytes.get(i + 1).is_some_and(|b| (0xA0..=0xBF).contains(b)) && i + 2 < bytes.len() {
            out.extend_from_slice("\u{FFFD}".as_bytes());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    // Anything else invalid cannot come from JSON text that parsed as UTF-8.
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn describe(raw: &RawValue) -> String {
    match serde_json::from_str::<Value>(raw.get()) {
        Ok(v) => describe_value(&v),
        Err(_) => "invalid JSON".into(),
    }
}

fn describe_value(v: &Value) -> String {
    match v {
        Value::Null => "nothing".into(),
        Value::Bool(_) => "a boolean".into(),
        Value::Number(_) => "a number".into(),
        Value::String(s) if s.chars().count() > 40 => format!("{:?}", format!("{}…", s.chars().take(40).collect::<String>())),
        Value::String(s) => format!("{s:?}"),
        Value::Array(_) => "an array".into(),
        Value::Object(_) => "an object".into(),
    }
}

/// The response frame (with 4 spare bytes for the length) to a transform.
fn respond(id: &str, r: Result<taintflow::Output, Error>) -> Vec<u8> {
    let out = match r {
        Ok(o) => o,
        Err(Error::Parse { message, line, column }) => return error_frame(Some(id), "Parse", &message, Some((line, column))),
        Err(Error::Transform(m)) => return error_frame(Some(id), "Transform", &m, None),
        Err(Error::Limit(m)) => return error_frame(Some(id), "Limit", &m, None),
        Err(Error::Internal(m)) => return error_frame(Some(id), "Internal", &m, None),
        Err(e) => return error_frame(Some(id), "Internal", &e.to_string(), None),
    };
    // Written by hand: the map is already JSON and is embedded as is.
    let map_len = out.map.as_ref().map_or(4, String::len);
    let mut f = Vec::with_capacity(4 + id.len() + out.code.len() + out.code.len() / 8 + map_len + 32);
    f.extend_from_slice(&[0; 4]);
    f.extend_from_slice(b"{\"id\":");
    f.extend_from_slice(id.as_bytes());
    f.extend_from_slice(b",\"code\":");
    serde_json::to_writer(&mut f, &out.code).expect("writing to a Vec");
    drop(out.code);
    f.extend_from_slice(b",\"map\":");
    f.extend_from_slice(out.map.as_deref().unwrap_or("null").as_bytes());
    f.push(b'}');
    if f.len() - 4 > u32::MAX as usize {
        return error_frame(Some(id), "Limit", "response exceeds the 4 GiB frame limit", None);
    }
    f
}

fn error_frame(id: Option<&str>, code: &str, message: &str, pos: Option<(u32, u32)>) -> Vec<u8> {
    let mut error = json!({"code": code, "message": message});
    if let Some((line, column)) = pos {
        error["line"] = line.into();
        error["column"] = column.into();
    }
    let mut f = vec![0; 4];
    f.extend_from_slice(b"{");
    if let Some(id) = id {
        f.extend_from_slice(b"\"id\":");
        f.extend_from_slice(id.as_bytes());
        f.push(b',');
    }
    f.extend_from_slice(b"\"error\":");
    serde_json::to_writer(&mut f, &error).expect("writing to a Vec");
    f.push(b'}');
    f
}

/// Where frames go: the original stdout. File descriptor 1 is then pointed
/// at stderr, so that nothing else (a panic message, a stray print in a
/// dependency) can ever land between frames.
#[cfg(unix)]
fn frame_output() -> io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    io::stdout().flush()?;
    // SAFETY: plain fd syscalls; the new descriptor is owned by the File.
    unsafe {
        let fd = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3);
        if fd < 0 || libc::dup2(2, 1) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(std::fs::File::from_raw_fd(fd))
    }
}

#[cfg(not(unix))]
fn frame_output() -> io::Result<io::Stdout> {
    Ok(io::stdout())
}

/// A panic in a transform is caught on its worker (named `taintflow`) and
/// answered as an `Internal` error, so the default hook's message is noise.
fn quiet_worker_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some("taintflow") {
            default(info);
        }
    }));
}
