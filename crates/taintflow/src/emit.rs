//! Code generation: compact/minified code, the marker as the only comment
//! (written first, before inlined helpers) besides the source markers,
//! sourcemap v3 to the original source, optional `try {…} catch` wrapper.

use swc_core::common::source_map::SourceMapGenConfig;
use swc_core::common::sync::Lrc;
use swc_core::common::{BytePos, FileName, LineCol, SourceMap, Span, DUMMY_SP};
use swc_core::ecma::ast::{EsVersion, Program};
use swc_core::ecma::codegen::{text_writer::JsWriter, Config, Emitter};
use swc_core::ecma::visit::{VisitMut, VisitMutWith};

use taintflow_transform::MARKER;

use crate::markers::Markers;
use crate::timing::stage;
use crate::{Error, Options};

const TRY_OPEN: &str = "try {";
const TRY_CLOSE: &str = "\n} catch(e) {console.log(e.stack);}";

pub(crate) fn emit(
    cm: &Lrc<SourceMap>,
    program: &mut Program,
    opts: &Options,
    limit: Limit,
    markers: Option<&Markers>,
) -> Result<crate::Output, Error> {
    // The hashbang must stay the very first line, before the marker and
    // `try {`, so it is printed here rather than by the emitter.
    let shebang = match program {
        Program::Script(s) => s.shebang.take(),
        Program::Module(m) => m.shebang.take(),
    };
    // Pure-flagged spans (`PURE_SP`) would print `/*#__PURE__*/` even
    // without a comments store.
    stage("strip_pure", || program.visit_mut_with(&mut StripPure));
    let (open, close) = if opts.wrap_try_catch { (TRY_OPEN, TRY_CLOSE) } else { ("", "") };
    let prefix = format!("{open}/*{MARKER}*/");
    let hashbang = shebang.map(|s| format!("#!{s}\n")).unwrap_or_default();
    // What the emitter may write: the total limit minus the fixed parts,
    // and the body limit.
    let fixed = hashbang.len() + prefix.len() + close.len();
    let by_total = match limit.total {
        Some(l) => l.checked_sub(fixed).ok_or_else(|| limit.exceeded(false))?,
        None => usize::MAX,
    };
    let by_body = limit.body.unwrap_or(usize::MAX);
    let budget = by_total.min(by_body);
    let mut buf = vec![];
    let mut mappings: Vec<(BytePos, LineCol)> = vec![];
    let mut over = false;
    // Without markers no comment store: the codegen prints no comment.
    let marker_comments = markers.map(Markers::comments);
    {
        let srcmap = opts.source_map.then_some(&mut mappings);
        let mut emitter = Emitter {
            cfg: Config::default()
                .with_minify(true)
                // ES5 output: `\u{…}` escapes and binary/octal literals lowered.
                .with_target(EsVersion::Es5)
                .with_ascii_only(false),
            cm: cm.clone(),
            comments: marker_comments.as_ref().map(|c| c as &dyn swc_core::common::comments::Comments),
            wr: JsWriter::new(cm.clone(), "\n", Bounded { buf: &mut buf, budget, over: &mut over }, srcmap),
        };
        let r = stage("codegen", || emitter.emit_program(&*program));
        if over {
            return Err(limit.exceeded(by_body < by_total));
        }
        r.map_err(|e| Error::Internal(format!("codegen: {e}")))?;
    }
    if let Some(m) = markers {
        m.fix_mappings(&mut mappings);
    }
    let code = String::from_utf8(buf).map_err(|e| Error::Internal(format!("codegen: {e}")))?;

    let code = format!("{hashbang}{prefix}{code}{close}");
    // The hashbang line moves every line down by one; the prefix precedes the
    // first line of the program (UTF-16 columns; it is ASCII).
    let shift_lines = u32::from(!hashbang.is_empty());
    for (_, lc) in &mut mappings {
        if lc.line == 0 {
            lc.col += prefix.len() as u32;
        }
        lc.line += shift_lines;
    }

    let map = if opts.source_map {
        let sm = stage("sourcemap_build", || cm.build_source_map(&mappings, None, MapConfig));
        let mut out = vec![];
        stage("sourcemap_write", || sm.to_writer(&mut out)).map_err(|e| Error::Internal(format!("sourcemap: {e}")))?;
        Some(String::from_utf8(out).map_err(|e| Error::Internal(format!("sourcemap: {e}")))?)
    } else {
        None
    };
    Ok(crate::Output { code, map })
}

/// Output limits: of the whole code, and of the generated program alone
/// (the code without hashbang, marker and wrapper).
pub(crate) struct Limit {
    pub(crate) total: Option<usize>,
    pub(crate) body: Option<usize>,
}

impl Limit {
    fn exceeded(&self, body: bool) -> Error {
        Error::Limit(match (body, self.total, self.body) {
            (true, _, Some(b)) => format!("generated code exceeds {b} bytes (output ratio limit)"),
            (_, Some(t), _) => format!("output exceeds {t} bytes"),
            _ => "output limit".into(),
        })
    }
}

/// The emitter's output buffer: a write that would take it past `budget`
/// bytes fails (and sets `over`), which aborts code generation.
struct Bounded<'a> {
    buf: &'a mut Vec<u8>,
    budget: usize,
    over: &'a mut bool,
}

impl std::io::Write for Bounded<'_> {
    #[inline]
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if data.len() > self.budget - self.buf.len() {
            *self.over = true;
            return Err(std::io::Error::other("output limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    #[inline]
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.write(data).map(|_| ())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Replaces pure-flagged spans with `DUMMY_SP` (real spans are untouched,
/// so the sourcemap keeps every original position).
struct StripPure;

impl VisitMut for StripPure {
    fn visit_mut_span(&mut self, span: &mut Span) {
        if span.is_pure() {
            *span = DUMMY_SP;
        }
    }
}

struct MapConfig;

impl SourceMapGenConfig for MapConfig {
    fn file_name_to_source(&self, f: &FileName) -> String {
        match f {
            FileName::Custom(name) => name.clone(),
            other => other.to_string(),
        }
    }

    fn inline_sources_content(&self, _: &FileName) -> bool {
        false
    }

    fn ignore_list(&self, _: &FileName) -> bool {
        false
    }
}
