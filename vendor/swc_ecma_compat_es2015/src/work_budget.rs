//! taintflow-rs patch: a budget for the work of the passes of this crate
//! that are superlinear in the nesting depth of the input.
//!
//! Block scoping copies the `var`s of every block into each enclosing scope,
//! and destructuring's fast path walks every statement that contains a
//! pattern once per enclosing statement list: both quadratic in the nesting
//! depth (2 500 nested blocks of 40 `var`s each: over 10 s). They spend from
//! this budget, per thread: [`VAR_COPY`] units per `var` of a block copied
//! (with what goes with it: the copy is indexed, counted and dropped again)
//! and one per node walked.
//! Once it is spent they stop doing that work and the output is wrong:
//! [`exceeded`] tells the caller to discard it. The default is unlimited.

use std::cell::Cell;

/// Units per `var` copied into an enclosing scope (measured: about 16 times
/// the cost of a node walked by destructuring's fast path).
pub const VAR_COPY: u64 = 16;

thread_local! {
    static LEFT: Cell<u64> = const { Cell::new(u64::MAX) };
    static EXCEEDED: Cell<bool> = const { Cell::new(false) };
}

/// Sets the budget of this thread for the passes that follow, and clears
/// [`exceeded`].
pub fn set(units: u64) {
    LEFT.set(units);
    EXCEEDED.set(false);
}

/// The budget ran out since the last [`set`]: the output of the passes is
/// wrong.
pub fn exceeded() -> bool {
    EXCEEDED.get()
}

/// Spends `units`; `false` (from then on) once the budget is spent.
pub(crate) fn spend(units: u64) -> bool {
    if EXCEEDED.get() {
        return false;
    }
    let left = LEFT.get();
    if units > left {
        LEFT.set(0);
        EXCEEDED.set(true);
        return false;
    }
    LEFT.set(left - units);
    true
}
