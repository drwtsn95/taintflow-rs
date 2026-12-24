//! SWC port of the taintflow Babel instrumentation plugin.
//!
//! `taint_pass` implements the taintflow runtime contract (see README): interception of
//! expressions, release of conditions and the transformation marker.

use swc_core::common::{comments::Comments, Mark};
use swc_core::ecma::ast::{Pass, Program};
use swc_core::ecma::visit::VisitMutWith;

mod assignments;
mod intercept;
mod is_static;
mod marker;
mod release;

pub use assignments::assignments_pass;

#[cfg(feature = "test-util")]
pub mod test_util;

/// Name of the runtime global the instrumented code talks to.
pub const RUNTIME: &str = "taintflow";

/// Text of the block comment marking a transformed program
/// (emitted as `/* taintflow:transformed */`).
pub const MARKER: &str = " taintflow:transformed ";

/// Whether the program already carries the marker among the leading comments
/// of its top-level statements (Babel `Program.enter` → `stop()`).
pub fn is_transformed(comments: &dyn Comments, program: &Program) -> bool {
    marker::is_transformed(comments, program)
}

/// The taintflow pass: interception + release + marker.
///
/// A program already carrying the marker among the leading comments of its
/// top-level statements is left untouched (Babel `Program.enter` → `stop()`).
pub fn taint_pass(comments: &dyn Comments, unresolved_mark: Mark) -> impl Pass + '_ {
    TaintPass { comments, unresolved_mark }
}

struct TaintPass<'a> {
    comments: &'a dyn Comments,
    unresolved_mark: Mark,
}

impl Pass for TaintPass<'_> {
    fn process(&mut self, program: &mut Program) {
        if marker::is_transformed(self.comments, program) {
            return;
        }
        program.visit_mut_with(&mut intercept::Intercept::new(self.unresolved_mark));
        marker::add(self.comments, program);
    }
}
