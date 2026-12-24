//! Node addon: `transformRaw` returns a result object; `index.js` turns error
//! results into thrown `Error`s with `.code` (and `.line`/`.column`).
//! napi-rs v3 modules are context-aware, so the addon loads in worker_threads.

use napi::bindgen_prelude::{Array, JsObjectValue, JsValue, Object, Unknown, ValueType};
use napi_derive::napi;
use taintflow::options::{Decoder, Raw, Source};
use taintflow::{transform, Error};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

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

/// `options` is the options object of `transform` as the caller passed it:
/// job fields and options in one object, both read through the decoder
/// shared with `serve` (`taintflow::options`), which reads only the keys it
/// knows, and only own properties.
#[napi(ts_args_type = "source: string, options: object")]
pub fn transform_raw(source: String, options: Object) -> RawResult {
    quiet_worker_panics();
    let d = Decoder::new(Js(options), "options");
    let opts = match taintflow::options::job(&d).and_then(|mut o| taintflow::options::apply(&mut o, &d).map(|()| o)) {
        Ok(o) => o,
        Err(e) => return error_result(e),
    };
    match transform(&source, &opts) {
        Ok(o) => RawResult { code: Some(o.code), map: o.map, error_code: None, message: None, line: None, column: None },
        Err(e) => error_result(e),
    }
}

/// A JS object as an options source: own properties only (a property on a
/// prototype, e.g. `Object.prototype`, is never read).
struct Js<'env>(Object<'env>);

impl Source for Js<'_> {
    fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String> {
        let err = |e: napi::Error| e.reason.clone();
        if !self.0.has_own_property(key).map_err(err)? {
            return Ok(None);
        }
        let v: Unknown = self.0.get_named_property_unchecked(key).map_err(err)?;
        raw(v).map_err(err)
    }
}

/// A JS value as seen by the decoder; nested objects stay JS objects (read
/// lazily, own properties only).
fn raw(v: Unknown<'_>) -> napi::Result<Option<Raw<'_>>> {
    // SAFETY: each `cast` matches the type just checked.
    Ok(Some(match v.get_type()? {
        ValueType::Undefined | ValueType::Null => return Ok(None),
        ValueType::Boolean => Raw::Bool(unsafe { v.cast::<bool>()? }),
        ValueType::Number => Raw::Number(unsafe { v.cast::<f64>()? }),
        ValueType::String => Raw::String(unsafe { v.cast::<String>()? }),
        ValueType::Object if v.is_array()? => {
            let a = unsafe { v.cast::<Array>()? };
            let mut items = Vec::with_capacity(a.len() as usize);
            for i in 0..a.len() {
                items.push(match a.get::<Unknown>(i)? {
                    Some(e) => raw(e)?.unwrap_or(Raw::Other("nothing")),
                    None => Raw::Other("nothing"),
                });
            }
            Raw::Array(items)
        }
        ValueType::Object => Raw::Object(Box::new(Js(unsafe { v.cast::<Object>()? }))),
        ValueType::Function => Raw::Other("a function"),
        ValueType::Symbol => Raw::Other("a symbol"),
        ValueType::BigInt => Raw::Other("a bigint"),
        _ => Raw::Other("an unsupported value"),
    }))
}

fn error_result(e: Error) -> RawResult {
    match e {
        Error::Parse { message, line, column } => RawResult {
            line: Some(line),
            column: Some(column),
            ..failure("Parse", message)
        },
        Error::Transform(m) => failure("Transform", m),
        Error::Internal(m) => failure("Internal", m),
        Error::Limit(m) => failure("Limit", m),
        e => failure("Internal", e.to_string()),
    }
}
