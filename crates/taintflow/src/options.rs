//! The client's job description (cargo feature `json`): the camelCase keys
//! that the Node addon, the `serve` mode and the CLI take, mapped onto
//! [`Options`]. One decoder for all of them, so that every front end accepts
//! the same keys with the same types, defaults and error messages.
//!
//! - [`job`] reads the fields that describe the job (`sourceType`,
//!   `filename`); [`apply`] reads the options. The addon has both in one
//!   object, `serve` has the options in a nested `options` object.
//! - A front end provides its values through [`Source`]: own keys only, a
//!   missing key, `null` and `undefined` are all "absent".
//! - Absent means the default; unknown keys are ignored (a client may send
//!   options of a newer version); a known key of the wrong type is an
//!   [`Error::Transform`] naming the key by its path
//!   (`options.sourceMap must be a boolean, got a number`). Values are only
//!   type-checked here; their meaning is checked by [`crate::transform`]
//!   (e.g. the runtime name).
//! - [`JOB_KEYS`] and [`OPTION_KEYS`] list every key read, with the feature
//!   of [`crate::FEATURES`] that announces it.

use serde_json::{Map, Value};

use crate::{DynamicImport, Error, Lowering, Options, SourceMarkers, SourceType};

/// Fields of the job read by [`job`]: key and announcing feature (`None`:
/// always accepted).
pub const JOB_KEYS: &[(&str, Option<&str>)] = &[
    // The values `script`/`module` are announced by the features of the same name.
    ("sourceType", Some("script")),
    // Required; no feature.
    ("filename", None),
    // Source options.
];

/// Options read by [`apply`]: key and announcing feature (`None`: always
/// accepted). The keys of a nested object belong to its key's feature.
pub const OPTION_KEYS: &[(&str, Option<&str>)] = &[
    // Output.
    ("sourceMap", Some("source-map")),
    ("wrapTryCatch", Some("wrap-try-catch")),
    // Internal (contract tests); not announced.
    ("_lowering", None),
    // Instrumentation options.
    ("runtimeName", Some("runtime-name")),
    ("strictDescriptions", Some("strict-descriptions")),
    ("directEval", Some("direct-eval")),
    ("strictContext", Some("direct-eval-strict")),
    ("assignLocation", Some("assign-location")),
    ("classicScript", Some("assign-location-classic")),
    ("forIn", Some("for-in")),
    // Lowering options.
    // `{exclude: [names]}`; each name has its own feature `lowering-exclude:<name>`.
    ("lowering", Some("lowering-exclude:block-scoping")),
    // Pre-pass options.
    ("sourceMarkers", Some("source-markers")),
    ("coercionMethods", Some("coercion-methods")),
    ("dynamicImport", Some("dynamic-import")),
    // Post-pass options.
    ("helperSuffix", Some("isolate-helpers")),
    // Source options.
];

/// The job: [`Options::new`] for the `sourceType` and `filename` read
/// through `d`, plus the other job fields.
pub fn job(d: &Decoder) -> Result<Options, Error> {
    let source_type = match d.value("sourceType")? {
        Some(Raw::String(s)) if s == "script" => SourceType::Script,
        Some(Raw::String(s)) if s == "module" => SourceType::Module,
        v => return Err(d.type_error("sourceType", "'script' or 'module'", v.as_ref())),
    };
    let filename = match d.value("filename")? {
        Some(Raw::String(s)) => s,
        v => return Err(d.type_error("filename", "a string", v.as_ref())),
    };
    let opts = Options::new(source_type, filename);
    // Source options.
    Ok(opts)
}

/// Applies the options read through `d` to `opts`.
pub fn apply(opts: &mut Options, d: &Decoder) -> Result<(), Error> {
    // Output.
    if let Some(b) = d.bool("sourceMap")? {
        opts.source_map = b;
    }
    if let Some(b) = d.bool("wrapTryCatch")? {
        opts.wrap_try_catch = b;
    }
    // Internal (contract tests): no lowering.
    if let Some(s) = d.one_of("_lowering", &["es5", "none"])? {
        opts.lowering = if s == "none" { Lowering::None } else { Lowering::Es5 };
    }

    // Instrumentation options.
    if let Some(s) = d.string("runtimeName")? {
        opts.runtime_name = Some(s);
    }
    if let Some(b) = d.bool("strictDescriptions")? {
        opts.strict_descriptions = b;
    }
    if let Some(b) = d.bool("directEval")? {
        opts.direct_eval = b;
    }
    if let Some(b) = d.bool("strictContext")? {
        opts.strict_context = b;
    }
    if let Some(b) = d.bool("assignLocation")? {
        opts.assign_location = b;
    }
    if let Some(b) = d.bool("classicScript")? {
        opts.classic_script = b;
    }
    if let Some(b) = d.bool("forIn")? {
        opts.for_in = b;
    }

    // Lowering options.
    if let Some(l) = d.object("lowering")? {
        if let Some(names) = l.string_array("exclude")? {
            opts.lowering_exclude = names.into_iter().collect();
        }
    }

    // Pre-pass options.
    if let Some(m) = d.object("sourceMarkers")? {
        let script_id = match m.value("scriptId")? {
            Some(Raw::String(s)) => s,
            v => return Err(m.type_error("scriptId", "a string", v.as_ref())),
        };
        opts.source_markers = Some(SourceMarkers::new(script_id));
    }
    if let Some(b) = d.bool("coercionMethods")? {
        opts.coercion_methods = b;
    }
    if let Some(m) = d.object("dynamicImport")? {
        let helper = match m.value("helper")? {
            Some(Raw::String(s)) => s,
            v => return Err(m.type_error("helper", "a string", v.as_ref())),
        };
        let script_url = match m.value("scriptUrl")? {
            Some(Raw::String(s)) => s,
            v => return Err(m.type_error("scriptUrl", "a string", v.as_ref())),
        };
        opts.dynamic_import = Some(DynamicImport::new(helper, script_url));
    }

    // Post-pass options.
    if let Some(s) = d.string("helperSuffix")? {
        opts.helper_suffix = Some(s);
    }

    // Source options.

    Ok(())
}

/// A value read from a [`Source`].
pub enum Raw<'a> {
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Raw<'a>>),
    Object(Box<dyn Source + 'a>),
    /// A value of another type, by its description (`"nothing"` for a
    /// `null` array element, `"a function"`, `"a symbol"`, …).
    Other(&'static str),
}

/// An object whose keys the decoder reads.
pub trait Source {
    /// The value of the own property `key`; `None` when there is none or it
    /// is `null`/`undefined`. `Err` when it cannot be read.
    fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String>;
}

impl<T: Source + ?Sized> Source for &T {
    fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String> {
        (**self).get(key)
    }
}

impl Source for Map<String, Value> {
    fn get(&self, key: &str) -> Result<Option<Raw<'_>>, String> {
        Ok(match Map::get(self, key) {
            None | Some(Value::Null) => None,
            Some(v) => Some(raw_json(v)),
        })
    }
}

/// A JSON value as a [`Raw`] (`null` only occurs inside arrays).
pub fn raw_json(v: &Value) -> Raw<'_> {
    match v {
        Value::Null => Raw::Other("nothing"),
        Value::Bool(b) => Raw::Bool(*b),
        Value::Number(n) => Raw::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => Raw::String(s.clone()),
        Value::Array(a) => Raw::Array(a.iter().map(raw_json).collect()),
        Value::Object(o) => Raw::Object(Box::new(o)),
    }
}

/// [`raw_json`] for an owned value.
pub fn raw_json_owned(v: Value) -> Raw<'static> {
    match v {
        Value::Null => Raw::Other("nothing"),
        Value::Bool(b) => Raw::Bool(b),
        Value::Number(n) => Raw::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => Raw::String(s),
        Value::Array(a) => Raw::Array(a.into_iter().map(raw_json_owned).collect()),
        Value::Object(o) => Raw::Object(Box::new(o)),
    }
}

/// Reads typed values from a [`Source`]; errors name the key by its path.
pub struct Decoder<'a> {
    src: Box<dyn Source + 'a>,
    /// Prefix of the keys in messages (`options`, `options.sourceMarkers`;
    /// empty for top-level fields).
    path: String,
}

impl<'a> Decoder<'a> {
    /// Keys of `src` are named `<path>.<key>` in messages (just `<key>` if
    /// `path` is empty).
    pub fn new(src: impl Source + 'a, path: &str) -> Self {
        Decoder { src: Box::new(src), path: path.to_string() }
    }

    fn name(&self, key: &str) -> String {
        if self.path.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.path)
        }
    }

    fn type_error(&self, key: &str, want: &str, got: Option<&Raw>) -> Error {
        Error::Transform(format!("{} must be {want}, got {}", self.name(key), got.map_or("nothing".into(), describe)))
    }

    /// The value of `key`; `None` when absent.
    pub fn value(&self, key: &str) -> Result<Option<Raw<'_>>, Error> {
        self.src.get(key).map_err(|m| Error::Transform(format!("{}: {m}", self.name(key))))
    }

    pub fn bool(&self, key: &str) -> Result<Option<bool>, Error> {
        match self.value(key)? {
            None => Ok(None),
            Some(Raw::Bool(b)) => Ok(Some(b)),
            Some(v) => Err(self.type_error(key, "a boolean", Some(&v))),
        }
    }

    pub fn string(&self, key: &str) -> Result<Option<String>, Error> {
        match self.value(key)? {
            None => Ok(None),
            Some(Raw::String(s)) => Ok(Some(s)),
            Some(v) => Err(self.type_error(key, "a string", Some(&v))),
        }
    }

    /// A string that is one of `allowed`.
    pub fn one_of(&self, key: &str, allowed: &[&str]) -> Result<Option<String>, Error> {
        match self.value(key)? {
            None => Ok(None),
            Some(Raw::String(s)) if allowed.contains(&s.as_str()) => Ok(Some(s)),
            Some(v) => {
                let want = allowed.iter().map(|a| format!("'{a}'")).collect::<Vec<_>>();
                let want = match want.split_last() {
                    Some((last, [])) => last.clone(),
                    Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
                    None => "nothing".into(),
                };
                Err(self.type_error(key, &want, Some(&v)))
            }
        }
    }

    /// An array of strings; an element of another type is named by its
    /// index (`options.k[1] must be a string, got a number`).
    pub fn string_array(&self, key: &str) -> Result<Option<Vec<String>>, Error> {
        match self.value(key)? {
            None => Ok(None),
            Some(Raw::Array(items)) => items
                .into_iter()
                .enumerate()
                .map(|(i, v)| match v {
                    Raw::String(s) => Ok(s),
                    v => Err(self.type_error(&format!("{key}[{i}]"), "a string", Some(&v))),
                })
                .collect::<Result<_, _>>()
                .map(Some),
            Some(v) => Err(self.type_error(key, "an array of strings", Some(&v))),
        }
    }

    /// A nested object, read by a decoder whose messages carry its path
    /// (`options.sourceMarkers.scriptId must be …`).
    pub fn object(&self, key: &str) -> Result<Option<Decoder<'_>>, Error> {
        match self.value(key)? {
            None => Ok(None),
            Some(Raw::Object(src)) => Ok(Some(Decoder { src, path: self.name(key) })),
            Some(v) => Err(self.type_error(key, "an object", Some(&v))),
        }
    }
}

/// A short description of a value for error messages: its type, or a string
/// itself (cut at 40 characters).
pub fn describe(v: &Raw) -> String {
    match v {
        Raw::Bool(_) => "a boolean".into(),
        Raw::Number(_) => "a number".into(),
        Raw::String(s) if s.chars().count() > 40 => format!("{:?}", format!("{}…", s.chars().take(40).collect::<String>())),
        Raw::String(s) => format!("{s:?}"),
        Raw::Array(_) => "an array".into(),
        Raw::Object(_) => "an object".into(),
        Raw::Other(d) => (*d).into(),
    }
}

/// [`describe`] for a JSON value (`null` is "nothing").
pub fn describe_json(v: &Value) -> String {
    describe(&raw_json(v))
}
