//! taintflow-rs patch: a budget for the work of the passes of this crate
//! that are superlinear in the nesting depth of the input.
//!
//! Block scoping copies the `var`s of every block into each enclosing scope,
//! destructuring's fast path walks every statement that contains a pattern
//! once per enclosing statement list, and generator lowering looks for
//! `yield` in every statement it compiles, all the way down: all quadratic in
//! the nesting depth (2 500 nested blocks of 40 `var`s each: over 10 s).
//! They spend from this budget, per thread: [`VAR_COPY`] units per `var` of a
//! block copied (with what goes with it: the copy is indexed, counted and
//! dropped again) and one per node walked by destructuring's fast path or
//! looking for `yield`. The nodes destructuring walks also spend from a
//! second, smaller budget of their own: they cost up to about three times
//! as much as the others, depending on the shape of the code.
//!
//! Once either is spent the pass stops at once: [`spend`] unwinds with an
//! [`Exhausted`] payload (`std::panic::resume_unwind`, so no panic hook
//! runs), which the caller catches with [`catch`]; the AST is left half
//! transformed and must be discarded. The default is unlimited.

use std::cell::Cell;

/// Units per `var` copied into an enclosing scope (measured: about 16 times
/// the cost of a node walked looking for `yield`).
pub const VAR_COPY: u64 = 16;

thread_local! {
    static LEFT: Cell<u64> = const { Cell::new(u64::MAX) };
    static PATTERN_LEFT: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// The payload [`spend`] unwinds with once the budget is spent.
#[derive(Debug)]
pub struct Exhausted;

/// Sets the budget of this thread for the passes that follow: `units` in
/// all, of which at most `pattern_units` for destructuring's walks.
pub fn set(units: u64, pattern_units: u64) {
    LEFT.set(units);
    PATTERN_LEFT.set(pattern_units);
}

/// Runs `f`; `Err(Exhausted)` if it ran out of budget (anything else that
/// unwinds out of `f` goes on unwinding). After an `Err` the state `f` worked
/// on is half transformed.
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, Exhausted> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => Ok(r),
        Err(p) => match p.downcast::<Exhausted>() {
            Ok(_) => Err(Exhausted),
            Err(p) => std::panic::resume_unwind(p),
        },
    }
}

fn take(left: &'static std::thread::LocalKey<Cell<u64>>, units: u64) {
    let l = left.get();
    if units > l {
        left.set(0);
        std::panic::resume_unwind(Box::new(Exhausted));
    }
    left.set(l - units);
}

/// Spends `units`; unwinds with [`Exhausted`] when there are not as many
/// left.
pub(crate) fn spend(units: u64) {
    take(&LEFT, units);
}

/// Spends `units` of destructuring's walks, from both budgets.
pub(crate) fn spend_pattern(units: u64) {
    take(&PATTERN_LEFT, units);
    take(&LEFT, units);
}
