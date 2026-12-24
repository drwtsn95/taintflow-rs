//! Node addon: `transformRaw` returns a result object; `index.js` turns error
//! results into thrown `Error`s with `.code` (and `.line`/`.column`).
//! napi-rs v3 modules are context-aware, so the addon loads in worker_threads.

use napi_derive::napi;
use taintflow::{transform, Error, Lowering, Options, SourceType};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[napi(object)]
pub struct RawOptions {
    /// "script" | "module"
    pub source_type: String,
    pub filename: String,
    pub source_map: Option<bool>,
    pub wrap_try_catch: Option<bool>,
    /// Hidden (contract tests): "es5" (default) | "none".
    pub lowering: Option<String>,
}

#[napi(object)]
pub struct RawResult {
    pub code: Option<String>,
    pub map: Option<String>,
    /// "Parse" | "Transform" | "Internal" | "Limit" on failure.
    pub error_code: Option<String>,
    pub message: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

fn failure(code: &str, message: String) -> RawResult {
    RawResult { code: None, map: None, error_code: Some(code.into()), message: Some(message), line: None, column: None }
}

/// A panic in a transform is caught on its worker thread (named
/// `taintflow`) and returned as an `Internal` error carrying its message, so
/// the default hook printing it to stderr is only noise. Panics on other
/// threads still go to the default hook. Installed once, on the first call;
/// the hook belongs to this addon's copy of the Rust runtime only.
fn quiet_worker_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() != Some("taintflow") {
                default(info);
            }
        }));
    });
}

#[napi]
pub fn transform_raw(source: String, options: RawOptions) -> RawResult {
    quiet_worker_panics();
    let source_type = match options.source_type.as_str() {
        "script" => SourceType::Script,
        "module" => SourceType::Module,
        other => return failure("Transform", format!("invalid sourceType {other:?}")),
    };
    let lowering = match options.lowering.as_deref() {
        None | Some("es5") => Lowering::Es5,
        Some("none") => Lowering::None,
        Some(other) => return failure("Transform", format!("invalid _lowering {other:?}")),
    };
    let mut opts = Options::new(source_type, options.filename);
    opts.lowering = lowering;
    opts.source_map = options.source_map.unwrap_or(true);
    opts.wrap_try_catch = options.wrap_try_catch.unwrap_or(false);
    match transform(&source, &opts) {
        Ok(o) => RawResult { code: Some(o.code), map: o.map, error_code: None, message: None, line: None, column: None },
        Err(Error::Parse { message, line, column }) => RawResult {
            line: Some(line),
            column: Some(column),
            ..failure("Parse", message)
        },
        Err(Error::Transform(m)) => failure("Transform", m),
        Err(Error::Internal(m)) => failure("Internal", m),
        Err(Error::Limit(m)) => failure("Limit", m),
        Err(e) => failure("Internal", e.to_string()),
    }
}
