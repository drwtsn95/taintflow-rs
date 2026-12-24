//! The `/* taintflow:transformed */` marker (Babel `visitor/Program.ts`).

use swc_core::common::comments::{Comment, CommentKind, Comments};
use swc_core::common::{Span, Spanned, DUMMY_SP};
use swc_core::ecma::ast::Program;

use crate::MARKER;

/// Babel: `program.body.some(stmt => stmt.leadingComments has MARKER)`.
///
/// SWC files a comment that follows a token on the same line as a *trailing*
/// comment of that token, whereas Babel also attaches a comment between two
/// statements as a leading comment of the second; so a statement's leading
/// comments are those at its start plus those trailing the previous one.
pub(crate) fn is_transformed(comments: &dyn Comments, program: &Program) -> bool {
    let marked = |cs: Option<Vec<Comment>>| cs.is_some_and(|cs| cs.iter().any(|c| &*c.text == MARKER));
    let spans: Vec<Span> = match program {
        Program::Script(s) => s.body.iter().map(|st| st.span()).collect(),
        Program::Module(m) => m.body.iter().map(|it| it.span()).collect(),
    };
    spans.iter().enumerate().any(|(i, sp)| {
        marked(comments.get_leading(sp.lo))
            || (i > 0 && marked(comments.get_trailing(spans[i - 1].hi)))
    })
}

/// Puts the marker first among the leading comments of the program's first
/// token, so it precedes any user comment there (as Babel prints it).
pub(crate) fn add(comments: &dyn Comments, program: &Program) {
    let pos = program.span().lo;
    let existing = comments.take_leading(pos).unwrap_or_default();
    comments.add_leading(
        pos,
        Comment { kind: CommentKind::Block, span: DUMMY_SP, text: MARKER.into() },
    );
    if !existing.is_empty() {
        comments.add_leading_comments(pos, existing);
    }
}
