//! Source markers (`Options::source_markers`): every function of the source
//! gets the comment `/*tf:<scriptId>:<start>:<end>*/` as the first thing in
//! its body. `<start>:<end>` is the range of the function's text in the
//! source, in UTF-16 code units (what `Function.prototype.toString` of the
//! original function returns); for a class constructor, the class's range.
//!
//! Two steps around the other passes:
//!
//! - [`pre_pass`], on the program as parsed: writes out the default
//!   constructor of every class that has none, computes the ranges, and
//!   tags each function, its body and its first statement with positions of
//!   their own.
//! - [`Markers::place`], on the final program: finds each tagged function
//!   again (lowering moves bodies into new functions and puts statements in
//!   front of the original ones) and anchors its marker on whatever comes
//!   first in its body: a leading comment of the first statement, the inner
//!   comment of an empty body, or for an arrow with an expression body a
//!   leading comment of the returned expression.
//!
//! Tags and anchors are positions in an internal source file added to the
//! source map before the source's own, so that no other node has them: the
//! codegen prints a leading comment at the first node it meets with that
//! position, and with original positions any node that a pass built from
//! the same span (and that is printed earlier) would take it. Only `lo` is
//! replaced where possible, so that spans that passes build from a tagged
//! node stay ordered and the codegen's comparisons of `hi`s unchanged. The
//! source map never sees them: [`Markers::fix_mappings`] maps every internal
//! position back to the original position of the node it was given to, or
//! drops it.

use rustc_hash::FxHashMap as HashMap;
use swc_core::common::comments::{Comment, CommentKind, Comments, SingleThreadedComments};
use swc_core::common::sync::Lrc;
use swc_core::common::{BytePos, FileName, LineCol, SourceFile, SourceMap, Span, DUMMY_SP};
use swc_core::ecma::ast::*;
use swc_core::ecma::visit::{VisitMut, VisitMutWith};

/// Prefix of the text of a marker comment.
const PREFIX: &str = "tf:";

/// Whether `id` can be the script id of the markers: 1 to 64 of
/// `[A-Za-z0-9_-]` (the runtime splits a marker on `:` and ends it at `*/`).
pub(crate) fn check_script_id(id: &str) -> Result<(), String> {
    let ok = (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!("invalid sourceMarkers.scriptId {id:?}: must be 1 to 64 of A-Z, a-z, 0-9, '_', '-'"))
    }
}

/// Whether `text` is the text of a marker comment: `tf:<id>:<digits>:<digits>`.
fn is_marker_text(text: &str) -> bool {
    let Some(rest) = text.strip_prefix(PREFIX) else { return false };
    let parts: Vec<&str> = rest.split(':').collect();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    parts.len() == 3 && check_script_id(parts[0]).is_ok() && digits(parts[1]) && digits(parts[2])
}

/// Positions per internal span: `p` (its `lo`), `p + 1` (`hi - 1`: where
/// the codegen looks for the inner comment of an empty block), `p + 2`
/// (`hi`), and a gap (a pass that offsets a span, e.g. `lo + 5`, lands on
/// no other node's position).
const SLOT: u32 = 8;

/// Internal spans per marker: the function, its body, its first statement,
/// and one for `place`.
const SPANS_PER_MARKER: u64 = 4;

struct Marker {
    text: String,
    /// Tag of the body.
    block: Option<BytePos>,
    /// Tag of the first statement of the body.
    first: Option<BytePos>,
    /// Tag of the function node itself (`Function`, arrow, constructor):
    /// lowering may give the original body to a new inner function and
    /// keep the function's span on the outer one (async functions).
    func: Option<BytePos>,
    /// An arrow with an expression body.
    expr: bool,
    /// Its expression went into a call (`coercionResult(e)`): the marker
    /// goes before `e`, inside the call.
    coerced: bool,
    /// `first` tags a `void 0` put into an empty constructor body (class
    /// lowering builds a new function for the constructor, and only the
    /// statements carry over); removed again by `place`.
    placeholder: bool,
    /// Placed by [`Markers::place`] (else it stays at its tag).
    placed: bool,
    /// The comment is a leading comment of this position.
    anchor: Option<BytePos>,
}

pub(crate) struct Markers {
    /// Range of positions of the internal file, and the next free one.
    start: u32,
    next: u32,
    end: u32,
    /// Internal position → the original position it stands for (absent:
    /// none, the node had a dummy span).
    fixups: HashMap<BytePos, BytePos>,
    list: Vec<Marker>,
    /// Tags of the markers not placed yet → index into `list`.
    by_block: HashMap<BytePos, usize>,
    by_first: HashMap<BytePos, usize>,
    by_func: HashMap<BytePos, usize>,
    /// Comments of the input kept as they are (the markers of a program
    /// that is already transformed).
    kept: Vec<(BytePos, Comment)>,
    /// An `alloc` failed.
    exhausted: bool,
}

impl Markers {
    /// The internal file for the markers of `source`, added to `cm` before
    /// the source's own file, so that internal positions are below every
    /// original one: a pass that builds a span from a tagged `lo` and an
    /// original `hi` (`span.with_hi(…)`) gets an ordered span.
    ///
    /// Every function has a body that starts with `{`, or is an arrow with
    /// `=>` (a default constructor: the `{` of its class), so their count
    /// bounds the number of markers.
    pub(crate) fn new(cm: &SourceMap, source: &str) -> Self {
        let b = source.as_bytes();
        let bound = b.iter().filter(|&&c| c == b'{').count() + b.windows(2).filter(|w| w == b"=>").count();
        Self::with_spans(cm, (bound as u64 + 1) * SPANS_PER_MARKER)
    }

    /// Room for `spans` internal spans.
    fn with_spans(cm: &SourceMap, spans: u64) -> Self {
        let size = ((spans + 1) * u64::from(SLOT)).min(u64::from(u32::MAX / 4)) as u32;
        let fm = cm.new_source_file(Lrc::new(FileName::Internal("source-markers".into())), " ".repeat(size as usize));
        Markers {
            start: fm.start_pos.0,
            // The first slot is never given out: see `source_file_added`.
            next: fm.start_pos.0 + SLOT,
            end: fm.start_pos.0 + size,
            fixups: HashMap::default(),
            list: vec![],
            by_block: HashMap::default(),
            by_first: HashMap::default(),
            by_func: HashMap::default(),
            kept: vec![],
            exhausted: false,
        }
    }

    /// Error when the internal file ran out of positions (a marker could
    /// not be tagged or anchored): never silently drop a marker.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.exhausted {
            Err("source markers: out of internal positions".into())
        } else {
            Ok(())
        }
    }

    /// The source's file starts at `start`. Some passes build positions
    /// from scratch (`BytePos(1)`, the first position of the first file):
    /// without markers that is the source's start, so the first slot stands
    /// for the source's first positions.
    pub(crate) fn source_file_added(&mut self, start: BytePos) {
        for k in 0..SLOT {
            self.fixups.insert(BytePos(self.start + k), start + BytePos(k));
        }
    }

    /// The original position of each internal one.
    pub(crate) fn internal_positions(&self) -> impl Iterator<Item = (BytePos, BytePos)> + '_ {
        self.fixups.iter().map(|(&k, &v)| (k, v))
    }

    fn is_internal(&self, p: BytePos) -> bool {
        p.0 >= self.start && p.0 < self.end
    }

    /// The original position `p` stands for (`None`: dummy).
    fn original(&self, p: BytePos) -> Option<BytePos> {
        if p.is_dummy() {
            None
        } else if self.is_internal(p) {
            self.fixups.get(&p).copied()
        } else {
            Some(p)
        }
    }

    /// A fresh internal span standing for `orig` (which may be dummy, or
    /// internal itself); `None` when the internal file is full.
    fn alloc(&mut self, orig: Span) -> Option<Span> {
        if self.next.checked_add(SLOT).is_none_or(|n| n > self.end) {
            self.exhausted = true;
            return None;
        }
        let p = BytePos(self.next);
        self.next += SLOT;
        if let Some(lo) = self.original(orig.lo) {
            self.fixups.insert(p, lo);
        }
        if let Some(hi) = self.original(orig.hi) {
            self.fixups.insert(p + BytePos(2), hi);
            if hi.0 > 1 {
                self.fixups.insert(p + BytePos(1), hi - BytePos(1));
            }
        }
        Some(Span::new(p, p + BytePos(2)))
    }

    /// Gives `*span` a fresh internal `lo` standing for its own; `hi` stays
    /// (an original `hi` keeps spans that passes build from it, and the
    /// codegen's comparisons of `hi`s, as they were). A tag the span was
    /// follows it to the new position.
    fn retag(&mut self, span: &mut Span) -> Option<BytePos> {
        let full = span.hi.is_dummy() || span.hi < span.lo;
        self.retag_with(span, full)
    }

    /// [`Self::retag`] of both ends: `hi - 1` is free too (the inner
    /// comment of an empty block, the `}` or `)` mapping of `fix_close`).
    fn retag_full(&mut self, span: &mut Span) -> Option<BytePos> {
        self.retag_with(span, true)
    }

    fn retag_with(&mut self, span: &mut Span, full: bool) -> Option<BytePos> {
        let old = span.lo;
        let mut tag = self.alloc(*span)?;
        if !full {
            tag.hi = span.hi;
        }
        *span = tag;
        let new = tag.lo;
        if self.is_internal(old) {
            if let Some(j) = self.by_block.remove(&old) {
                self.list[j].block = Some(new);
                self.by_block.insert(new, j);
            }
            if let Some(j) = self.by_first.remove(&old) {
                self.list[j].first = Some(new);
                self.by_first.insert(new, j);
            }
            if let Some(j) = self.by_func.remove(&old) {
                self.list[j].func = Some(new);
                self.by_func.insert(new, j);
            }
        }
        Some(new)
    }

    /// The arrow tagged `func` (an expression body) had its expression
    /// wrapped in a call by a later pre-pass.
    pub(crate) fn coerced(&mut self, func: BytePos) {
        if let Some(&i) = self.by_func.get(&func) {
            self.list[i].coerced = self.list[i].expr;
        }
    }

    /// The markers as a comment store for the codegen.
    pub(crate) fn comments(&self) -> SingleThreadedComments {
        let comments = SingleThreadedComments::default();
        for m in &self.list {
            if let Some(a) = m.anchor {
                comments.add_leading(a, Comment { kind: CommentKind::Block, span: DUMMY_SP, text: m.text.as_str().into() });
            }
        }
        for (pos, c) in &self.kept {
            comments.add_leading(*pos, c.clone());
        }
        comments
    }

    /// Maps the internal positions of `mappings` (the codegen's source map
    /// entries) back to the original positions, dropping those that stand
    /// for none, and drops the repeats this creates (as the writer does: a
    /// position at most once per generated location).
    pub(crate) fn fix_mappings(&self, mappings: &mut Vec<(BytePos, LineCol)>) {
        let mut out: Vec<(BytePos, LineCol)> = Vec::with_capacity(mappings.len());
        for &(p, lc) in mappings.iter() {
            let p = if self.is_internal(p) {
                match self.fixups.get(&p) {
                    Some(&o) => o,
                    None => continue,
                }
            } else {
                p
            };
            if out.iter().rev().take_while(|(_, l)| *l == lc).any(|(q, _)| *q == p) {
                continue;
            }
            out.push((p, lc));
        }
        *mappings = out;
    }
}

// ---------------------------------------------------------------------------
// Before the passes.

/// The markers of `program` (as parsed from `fm`); `bom`: the source
/// started with U+FEFF, which the source file does not hold but the offsets
/// count.
pub(crate) fn pre_pass(markers: &mut Markers, fm: &SourceFile, program: &mut Program, script_id: &str, bom: bool) {
    let mut pre = Pre { m: markers, src: &fm.src, base: fm.start_pos, class: None, ranges: vec![] };
    program.visit_mut_with(&mut pre);
    let ranges = std::mem::take(&mut pre.ranges);
    let units = Utf16::new(&fm.src, fm.start_pos, ranges.iter().flat_map(|&(lo, hi)| [lo, hi]), u32::from(bom));
    for (m, (lo, hi)) in markers.list.iter_mut().zip(ranges) {
        m.text = format!("{PREFIX}{script_id}:{}:{}", units.get(lo), units.get(hi));
    }
}

/// The marker comments of an already transformed program, kept where they
/// are: each becomes a leading comment of the token after it.
pub(crate) fn kept(markers: &mut Markers, comments: &SingleThreadedComments, fm: &SourceFile) {
    let (leading, trailing) = comments.borrow_all();
    let keep = |c: &Comment| c.kind == CommentKind::Block && is_marker_text(&c.text);
    for (pos, cs) in leading.iter() {
        for c in cs.iter().filter(|c| keep(c)) {
            markers.kept.push((*pos, Comment { span: DUMMY_SP, ..c.clone() }));
        }
    }
    for cs in trailing.values() {
        for c in cs.iter().filter(|c| keep(c)) {
            markers.kept.push((next_token(&fm.src, fm.start_pos, c.span.hi), Comment { span: DUMMY_SP, ..c.clone() }));
        }
    }
    markers.kept.sort_by_key(|(p, _)| *p);
}

/// Position of the first token at or after `pos` (skipping white space and
/// comments).
fn next_token(src: &str, base: BytePos, pos: BytePos) -> BytePos {
    let mut i = (pos.0 - base.0) as usize;
    loop {
        let rest = &src[i..];
        let trimmed = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        i += rest.len() - trimmed.len();
        if let Some(body) = trimmed.strip_prefix("/*") {
            i += 2 + body.find("*/").map_or(body.len(), |e| e + 2);
        } else if let Some(body) = trimmed.strip_prefix("//") {
            i += 2 + body.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(body.len());
        } else {
            return base + BytePos(i as u32);
        }
    }
}

fn has_constructor(c: &Class) -> bool {
    c.body.iter().any(|m| matches!(m, ClassMember::Constructor(_)))
}

/// `void 0;`
fn void_0() -> Stmt {
    let zero = Expr::Lit(Lit::Num(Number { span: DUMMY_SP, value: 0.0, raw: None }));
    let expr = Expr::Unary(UnaryExpr { span: DUMMY_SP, op: UnaryOp::Void, arg: Box::new(zero) });
    Stmt::Expr(ExprStmt { span: DUMMY_SP, expr: Box::new(expr) })
}

/// `constructor() { void 0 }`, or `constructor(...args) { super(...args) }`
/// in a derived class.
fn default_constructor(derived: bool) -> ClassMember {
    let args = || Ident::new_no_ctxt("args".into(), DUMMY_SP);
    let (params, expr) = if derived {
        let rest = Pat::Rest(RestPat {
            span: DUMMY_SP,
            dot3_token: DUMMY_SP,
            arg: Box::new(Pat::Ident(args().into())),
            type_ann: None,
        });
        let call = CallExpr {
            span: DUMMY_SP,
            callee: Callee::Super(Super { span: DUMMY_SP }),
            args: vec![ExprOrSpread { spread: Some(DUMMY_SP), expr: Box::new(Expr::Ident(args())) }],
            ..Default::default()
        };
        (vec![ParamOrTsParamProp::Param(Param { span: DUMMY_SP, decorators: vec![], pat: rest })], Expr::Call(call))
    } else {
        (vec![], *void_0().expect_expr().expr)
    };
    ClassMember::Constructor(Constructor {
        span: DUMMY_SP,
        ctxt: Default::default(),
        key: PropName::Ident(IdentName::new("constructor".into(), DUMMY_SP)),
        params,
        body: Some(FunctionBody {
            span: DUMMY_SP,
            stmts: vec![Stmt::Expr(ExprStmt { span: DUMMY_SP, expr: Box::new(expr) })],
        }),
        accessibility: None,
        is_optional: false,
    })
}

struct Pre<'a> {
    m: &'a mut Markers,
    src: &'a str,
    base: BytePos,
    /// Span of the class whose members are being visited.
    class: Option<Span>,
    /// Byte range of each marker of `m.list`.
    ranges: Vec<(BytePos, BytePos)>,
}

impl Pre<'_> {
    fn push(&mut self, lo: BytePos, hi: BytePos) -> usize {
        self.ranges.push((lo, hi));
        self.m.list.push(Marker { text: String::new(), block: None, first: None, func: None, expr: false, coerced: false, placeholder: false, placed: false, anchor: None });
        self.m.list.len() - 1
    }

    /// Called after the body's own functions are done (their ranges come
    /// from spans this changes).
    fn body(&mut self, lo: BytePos, hi: BytePos, func: &mut Span, body: &mut FunctionBody) {
        let i = self.push(lo, hi);
        self.func(i, func);
        if let Some(tag) = self.m.retag(&mut body.span) {
            self.m.list[i].block = Some(tag);
            self.m.by_block.insert(tag, i);
        }
        if let Some(span) = body.stmts.first_mut().and_then(stmt_span_mut) {
            if let Some(tag) = self.m.retag(span) {
                self.m.list[i].first = Some(tag);
                self.m.by_first.insert(tag, i);
            }
        }
    }

    fn func(&mut self, i: usize, span: &mut Span) {
        if let Some(tag) = self.m.retag(span) {
            self.m.list[i].func = Some(tag);
            self.m.by_func.insert(tag, i);
        }
    }

    fn expr_body(&mut self, lo: BytePos, hi: BytePos, func: &mut Span, e: &mut Expr) {
        // Found again by the function's tag: an expression is not tagged
        // (lowering builds spans from those of expressions).
        let _ = e;
        let i = self.push(lo, hi);
        self.func(i, func);
        self.m.list[i].expr = true;
    }

    fn function(&mut self, lo: BytePos, f: &mut Function) {
        let hi = f.span.hi;
        f.visit_mut_children_with(self);
        if let Some(body) = &mut f.body {
            self.body(lo, hi, &mut f.span, body);
        }
    }

    /// Start of a static method's text: after `static` and the white space
    /// and comments that follow it (`toString` of `static m(){}` is `m(){}`).
    fn after_static(&self, lo: BytePos) -> BytePos {
        let i = (lo.0 - self.base.0) as usize;
        match self.src.get(i..).filter(|r| r.starts_with("static")) {
            Some(_) => next_token(self.src, self.base, lo + BytePos(6)),
            None => lo,
        }
    }
}

impl VisitMut for Pre<'_> {
    fn visit_mut_class(&mut self, c: &mut Class) {
        if !has_constructor(c) {
            c.body.insert(0, default_constructor(c.super_class.is_some()));
        }
        let outer = self.class.replace(c.span);
        c.visit_mut_children_with(self);
        self.class = outer;
    }

    fn visit_mut_constructor(&mut self, c: &mut Constructor) {
        let (lo, hi) = match self.class {
            Some(s) => (s.lo, s.hi),
            None => (c.span.lo, c.span.hi),
        };
        // Functions in the body are not members of this class.
        let outer = self.class.take();
        c.visit_mut_children_with(self);
        self.class = outer;
        if let Some(body) = &mut c.body {
            let placeholder = body.stmts.is_empty();
            if placeholder {
                body.stmts.push(void_0());
            }
            self.body(lo, hi, &mut c.span, body);
            let i = self.m.list.len() - 1;
            self.m.list[i].placeholder = placeholder && self.m.list[i].first.is_some();
        }
    }

    fn visit_mut_class_method(&mut self, m: &mut ClassMethod) {
        m.key.visit_mut_with(self);
        let lo = if m.is_static { self.after_static(m.function.span.lo) } else { m.function.span.lo };
        self.function(lo, &mut m.function);
    }

    fn visit_mut_private_method(&mut self, m: &mut PrivateMethod) {
        m.key.visit_mut_with(self);
        let lo = if m.is_static { self.after_static(m.function.span.lo) } else { m.function.span.lo };
        self.function(lo, &mut m.function);
    }

    fn visit_mut_class_prop(&mut self, p: &mut ClassProp) {
        // Initializers are not members' bodies.
        let outer = self.class.take();
        p.visit_mut_children_with(self);
        self.class = outer;
    }

    fn visit_mut_function(&mut self, f: &mut Function) {
        let lo = f.span.lo;
        let outer = self.class.take();
        self.function(lo, f);
        self.class = outer;
    }

    fn visit_mut_arrow_expr(&mut self, a: &mut ArrowExpr) {
        let (lo, hi) = (a.span.lo, a.span.hi);
        let outer = self.class.take();
        a.visit_mut_children_with(self);
        self.class = outer;
        match &mut *a.body {
            ArrowFunctionBody::FunctionBody(b) => self.body(lo, hi, &mut a.span, b),
            ArrowFunctionBody::Expr(e) => self.expr_body(lo, hi, &mut a.span, e),
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
}

/// Positions of the source file → UTF-16 offsets into the source.
struct Utf16 {
    base: BytePos,
    map: HashMap<u32, u32>,
}

impl Utf16 {
    /// For the `positions` (in any order) of a file starting at `base` with
    /// text `src`; `shift` units precede the text (a BOM).
    fn new(src: &str, base: BytePos, positions: impl Iterator<Item = BytePos>, shift: u32) -> Self {
        let mut offsets: Vec<u32> = positions.map(|p| p.0 - base.0).collect();
        offsets.sort_unstable();
        offsets.dedup();
        let mut map = HashMap::default();
        map.reserve(offsets.len());
        let mut units = shift;
        let mut chars = src.char_indices().peekable();
        for off in offsets {
            while let Some(&(i, c)) = chars.peek() {
                if i as u32 >= off {
                    break;
                }
                units += c.len_utf16() as u32;
                chars.next();
            }
            map.insert(off, units);
        }
        Utf16 { base, map }
    }

    fn get(&self, p: BytePos) -> u32 {
        self.map[&(p.0 - self.base.0)]
    }
}

// ---------------------------------------------------------------------------
// After the passes.

impl Markers {
    /// Anchors every marker in the body it was found in (see the module
    /// documentation). Markers whose body is not found stay a leading
    /// comment of their tag.
    pub(crate) fn place(&mut self, program: &mut Program) {
        program.visit_mut_with(&mut Place { m: self });
        for m in &mut self.list {
            if !m.placed {
                m.anchor = m.first.or(m.block.map(|b| b + BytePos(1)));
            }
        }
        program.visit_mut_with(&mut CloseMappings { m: self });
    }

    /// The original span `span` stands for (dummy positions as 0).
    fn original_span(&self, span: Span) -> Span {
        let p = |p: BytePos| self.original(p).unwrap_or(BytePos(0));
        Span { lo: p(span.lo), hi: p(span.hi) }
    }

    /// Where the codegen maps the closing `}` / `)` of an internal span
    /// `span`: it picks `hi - 1` or `hi` by comparing the span with those
    /// of the children, which internal positions turn arbitrary. Both are
    /// mapped to what the original spans give (`hi - 1` when `inside`).
    fn fix_close(&mut self, span: Span, inside: bool) {
        let Some(hi) = self.original(span.hi) else { return };
        let target = if inside { hi - BytePos(1) } else { hi };
        if hi.0 > 1 {
            self.fixups.insert(span.hi - BytePos(1), target);
            self.fixups.insert(span.hi, target);
        }
    }

    fn close_block(&mut self, span: Span, stmts: &[Stmt]) {
        if !self.is_internal(span.hi) {
            return;
        }
        // The codegen: `}` at `hi - 1` unless a statement ends at or after `hi`.
        let block = self.original_span(span);
        let inside = !stmts.iter().filter_map(stmt_span).any(|s| {
            let s = self.original_span(s);
            !s.is_dummy() && s.hi >= block.hi
        });
        self.fix_close(span, inside);
    }

    fn claim(&mut self, i: usize) {
        let m = &mut self.list[i];
        m.placed = true;
        if let Some(b) = m.block {
            self.by_block.remove(&b);
        }
        if let Some(f) = m.first {
            self.by_first.remove(&f);
        }
        if let Some(f) = m.func {
            self.by_func.remove(&f);
        }
    }

    /// The marker of a body (of the function at `func`): by its tag or the
    /// function's, else by the tag of one of its statements.
    fn find(&self, func: BytePos, body: &FunctionBody) -> Option<usize> {
        if let Some(&i) = self.by_block.get(&body.span.lo).or_else(|| self.by_func.get(&func)) {
            return Some(i);
        }
        body.stmts.iter().find_map(|s| self.by_first.get(&stmt_span(s)?.lo).copied())
    }

    fn place_body(&mut self, func: BytePos, body: &mut FunctionBody) {
        let Some(i) = self.find(func, body) else { return };
        self.claim(i);
        let (block, mut first, expr, coerced) = (self.list[i].block, self.list[i].first, self.list[i].expr, self.list[i].coerced);
        if self.list[i].placeholder {
            if let Some(k) = body.stmts.iter().position(|s| stmt_span(s).map(|s| s.lo) == first) {
                body.stmts.remove(k);
                first = None;
                self.list[i].first = None;
            }
        }
        let anchor = match body.stmts.first_mut() {
            None => {
                if block.is_some() && block == Some(body.span.lo) && self.is_internal(body.span.hi) {
                    Some(body.span.lo + BytePos(1))
                } else {
                    self.retag_full(&mut body.span).map(|t| t + BytePos(1))
                }
            }
            Some(s) => {
                let own = !matches!(s, Stmt::Labeled(_) | Stmt::With(_));
                let at_first = first.is_some() && stmt_span(s).map(|s| s.lo) == first;
                // The lowered arrow `function(){return e}`: before `e`. Not
                // before an assignment, which the codegen would parenthesize.
                let returned = match s {
                    Stmt::Return(ReturnStmt { arg: Some(arg), .. }) if expr => {
                        let arg = if coerced { call_arg_mut(arg) } else { Some(&mut **arg) };
                        arg.filter(|e| coerced || !matches!(e, Expr::Assign(_))).and_then(expr_span_mut)
                    }
                    _ => None,
                };
                if let Some(span) = returned {
                    self.retag(span)
                } else if own && at_first {
                    first
                } else {
                    anchor_span_mut(s).and_then(|span| self.retag(span))
                }
            }
        };
        self.list[i].anchor = anchor.or(first);
    }

    /// An arrow (at `func`) with the expression body `e`, not lowered.
    fn place_expr(&mut self, func: BytePos, e: &mut Expr) {
        let Some(&i) = self.by_func.get(&func) else { return };
        if !self.list[i].expr {
            return;
        }
        self.claim(i);
        let e = if self.list[i].coerced { call_arg_mut(e) } else { Some(e) };
        self.list[i].anchor = e.and_then(expr_span_mut).and_then(|span| self.retag(span));
    }
}

/// See [`Markers::fix_close`].
struct CloseMappings<'a> {
    m: &'a mut Markers,
}

impl VisitMut for CloseMappings<'_> {
    fn visit_mut_function_body(&mut self, b: &mut FunctionBody) {
        b.visit_mut_children_with(self);
        self.m.close_block(b.span, &b.stmts);
    }

    fn visit_mut_block_stmt(&mut self, b: &mut BlockStmt) {
        b.visit_mut_children_with(self);
        self.m.close_block(b.span, &b.stmts);
    }

    fn visit_mut_paren_expr(&mut self, p: &mut ParenExpr) {
        use swc_core::common::Spanned;
        p.visit_mut_children_with(self);
        let inner = p.expr.span();
        let shared = p.span == inner;
        if !(self.m.is_internal(p.span.lo) || self.m.is_internal(inner.lo) || self.m.is_internal(inner.hi)) {
            return;
        }
        // The codegen: `)` at `hi - 1` when the expression is strictly inside.
        let (outer, inner) = (self.m.original_span(p.span), self.m.original_span(inner));
        let inside = outer.lo < inner.lo && inner.hi < outer.hi;
        // A paren the fixer added has its expression's span: one of its own.
        // An internal `lo` stays (it may be a marker's anchor).
        if !self.m.is_internal(p.span.hi) || shared {
            let Some(tag) = self.m.alloc(p.span) else { return };
            if self.m.is_internal(p.span.lo) {
                p.span.hi = tag.hi;
            } else {
                p.span = tag;
            }
        }
        self.m.fix_close(p.span, inside);
    }
}

struct Place<'a> {
    m: &'a mut Markers,
}

impl VisitMut for Place<'_> {
    fn visit_mut_function(&mut self, f: &mut Function) {
        if let Some(body) = &mut f.body {
            self.m.place_body(f.span.lo, body);
        }
        f.visit_mut_children_with(self);
    }

    fn visit_mut_constructor(&mut self, c: &mut Constructor) {
        if let Some(body) = &mut c.body {
            self.m.place_body(c.span.lo, body);
        }
        c.visit_mut_children_with(self);
    }

    fn visit_mut_arrow_expr(&mut self, a: &mut ArrowExpr) {
        match &mut *a.body {
            ArrowFunctionBody::FunctionBody(b) => self.m.place_body(a.span.lo, b),
            ArrowFunctionBody::Expr(e) => self.m.place_expr(a.span.lo, e),
            #[allow(unreachable_patterns)]
            _ => {}
        }
        a.visit_mut_children_with(self);
    }
}

// ---------------------------------------------------------------------------
// Spans of nodes.

/// The span of the node `e` itself (the one the codegen prints its leading
/// comments at).
fn expr_span_mut(e: &mut Expr) -> Option<&mut Span> {
    Some(match e {
        Expr::This(n) => &mut n.span,
        Expr::Array(n) => &mut n.span,
        Expr::Object(n) => &mut n.span,
        Expr::Fn(n) => &mut n.function.span,
        Expr::Unary(n) => &mut n.span,
        Expr::Update(n) => &mut n.span,
        Expr::Bin(n) => &mut n.span,
        Expr::Assign(n) => &mut n.span,
        Expr::Member(n) => &mut n.span,
        Expr::SuperProp(n) => &mut n.span,
        Expr::Cond(n) => &mut n.span,
        Expr::Call(n) => &mut n.span,
        Expr::New(n) => &mut n.span,
        Expr::Seq(n) => &mut n.span,
        Expr::Ident(n) => &mut n.span,
        Expr::Lit(l) => match l {
            Lit::Str(n) => &mut n.span,
            Lit::Bool(n) => &mut n.span,
            Lit::Null(n) => &mut n.span,
            Lit::Num(n) => &mut n.span,
            Lit::BigInt(n) => &mut n.span,
            Lit::Regex(n) => &mut n.span,
            _ => return None,
        },
        Expr::Tpl(n) => &mut n.span,
        Expr::TaggedTpl(n) => &mut n.span,
        Expr::Arrow(n) => &mut n.span,
        Expr::Class(n) => &mut n.class.span,
        Expr::Yield(n) => &mut n.span,
        Expr::MetaProp(n) => &mut n.span,
        Expr::Await(n) => &mut n.span,
        Expr::Paren(n) => &mut n.span,
        Expr::OptChain(n) => &mut n.span,
        Expr::PrivateName(n) => &mut n.span,
        _ => return None,
    })
}

/// The argument of the call `e` (`f(arg)`), the expression a pre-pass
/// wrapped.
fn call_arg_mut(e: &mut Expr) -> Option<&mut Expr> {
    match e {
        Expr::Call(CallExpr { args, .. }) => match args.as_mut_slice() {
            [ExprOrSpread { spread: None, expr }] => Some(&mut **expr),
            _ => None,
        },
        _ => None,
    }
}

/// Where the codegen prints the leading comments of `s`: its own span,
/// except for the statements that print none of their own (a label's
/// statement: at the label; `with`: at its object).
fn anchor_span_mut(s: &mut Stmt) -> Option<&mut Span> {
    match s {
        Stmt::Labeled(l) => Some(&mut l.label.span),
        Stmt::With(w) => expr_span_mut(&mut w.obj),
        s => stmt_span_mut(s),
    }
}

/// The span of the statement `s` itself.
fn stmt_span_mut(s: &mut Stmt) -> Option<&mut Span> {
    Some(match s {
        Stmt::Block(n) => &mut n.span,
        Stmt::Empty(n) => &mut n.span,
        Stmt::Debugger(n) => &mut n.span,
        Stmt::With(n) => &mut n.span,
        Stmt::Return(n) => &mut n.span,
        Stmt::Labeled(n) => &mut n.span,
        Stmt::Break(n) => &mut n.span,
        Stmt::Continue(n) => &mut n.span,
        Stmt::If(n) => &mut n.span,
        Stmt::Switch(n) => &mut n.span,
        Stmt::Throw(n) => &mut n.span,
        Stmt::Try(n) => &mut n.span,
        Stmt::While(n) => &mut n.span,
        Stmt::DoWhile(n) => &mut n.span,
        Stmt::For(n) => &mut n.span,
        Stmt::ForIn(n) => &mut n.span,
        Stmt::ForOf(n) => &mut n.span,
        Stmt::Decl(Decl::Class(n)) => &mut n.class.span,
        Stmt::Decl(Decl::Fn(n)) => &mut n.function.span,
        Stmt::Decl(Decl::Var(n)) => &mut n.span,
        Stmt::Decl(Decl::Using(n)) => &mut n.span,
        Stmt::Expr(n) => &mut n.span,
        _ => return None,
    })
}

fn stmt_span(s: &Stmt) -> Option<Span> {
    use swc_core::common::Spanned;
    match s {
        Stmt::Decl(Decl::TsInterface(_) | Decl::TsTypeAlias(_) | Decl::TsEnum(_) | Decl::TsModule(_)) => None,
        s => Some(s.span()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use swc_core::common::GLOBALS;

    fn run(src: &str, spans: Option<u64>) -> Result<(), String> {
        GLOBALS.set(&Default::default(), || {
            let cm: Lrc<SourceMap> = Default::default();
            let mut m = match spans {
                Some(n) => Markers::with_spans(&cm, n),
                None => Markers::new(&cm, src),
            };
            let fm = cm.new_source_file(Lrc::new(FileName::Anon), src.to_string());
            m.source_file_added(fm.start_pos);
            let mut program = swc_core::ecma::parser::parse_file_as_program(
                &fm,
                Default::default(),
                EsVersion::latest(),
                None,
                &mut vec![],
            )
            .unwrap();
            pre_pass(&mut m, &fm, &mut program, "ID", false);
            m.place(&mut program);
            m.check()
        })
    }

    /// Running out of positions is an error, not a lost marker.
    #[test]
    fn exhausted_positions_are_an_error() {
        let src = "function f() { return () => 1 } class C { m() {} }";
        assert_eq!(run(src, None), Ok(()));
        assert_eq!(run(src, Some(3)), Err("source markers: out of internal positions".into()));
    }
}
