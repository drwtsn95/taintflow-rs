//! Big-stack execution with panic capture.
//!
//! Every pass (parser, visitors, codegen, even `Drop` of the AST) recurses
//! with the depth of the input, so deeply nested code (`a+a+…+a`, `((((…))))`)
//! needs a very large stack. The stack is only reserved virtually; pages are
//! committed lazily as they are touched. A stack overflow cannot be caught
//! (it aborts the process, a Node process with all its workers), so the
//! parser refuses input nested deeper than [`MAX_NESTING`] levels, which is
//! calibrated to fit this stack with a margin: nothing it accepts can
//! overflow.
//!
//! Spawning such a thread costs ~0.1 ms, as much as transforming a small
//! script, so inputs up to [`REUSE_MAX`] bytes run on a worker kept per
//! calling thread. A bigger input gets a thread of its own: its stack may
//! grow to a few hundred MiB (up to ~6.7 KiB per nesting level), which must
//! not stay committed afterwards. Up to `REUSE_MAX` the kept worker's stack
//! stays within a few dozen MiB even for the deepest input.
//!
//! The job replies as soon as its result is ready ([`Reply::send`]); freeing
//! the AST then happens on the worker, after the caller has its result.
//!
//! A kept worker lives as long as its calling thread (until the job queue is
//! dropped): a panicking job is caught and answered with an error, and the
//! worker goes on (SWC's `GLOBALS`/`HELPERS` are scoped and reset on unwind).
//! Retiring it instead would race with the caller's next job, which could be
//! queued to the exiting worker and lost. After each job the worker frees
//! the atoms no longer referenced from its thread's interned-string store,
//! which otherwise keeps every distinct identifier/string (8–512 bytes) it
//! ever saw: a thread per call used to free it on exit.

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;

use crate::Error;

/// Stack sizes to try, biggest first. Release builds: 512 MiB. Unoptimised
/// frames are several times bigger, so debug builds (tests) reserve more.
#[cfg(not(debug_assertions))]
const STACKS: &[usize] = &[512 << 20, 64 << 20];
#[cfg(debug_assertions)]
const STACKS: &[usize] = &[4 << 30, 512 << 20];

/// Nesting limit of the parser (`Parser::set_max_nesting`, vendored patch)
/// on a stack of `STACKS[0]`; a smaller stack gets a proportionally smaller
/// limit, so no input that the parser accepts can overflow the stack in any
/// pass. Calibrated with `examples/depth_calibrate.rs` (docs/perf.md): in a
/// release build the costliest shapes (`a ?? a ?? …`, nested `async
/// function`s) need ~6.7 KiB per level, 66 MiB at this limit, 13 % of
/// 512 MiB. The stack would allow more, but some nestings take quadratic
/// time in SWC's passes, which the limit also bounds. Babel gives up at a
/// few hundred to a few thousand levels (300–2 500).
pub(crate) const MAX_NESTING: u32 = 10_000;

/// A second, lower limit on the nesting of statements alone (blocks, loops,
/// `try`, `switch`, function bodies: `Parser::set_max_statement_nesting`).
/// Not for the stack (statements are within [`MAX_NESTING`]) but for time:
/// block scoping copies the `var`s of every block into each enclosing block,
/// quadratic in this depth (also bounded by [`lowering_work`]).
/// Babel's own ceiling is about here (`if` 2047; nested `for…of` below 600).
pub(crate) const MAX_STATEMENT_NESTING: u32 = 2_500;

/// Work budget of the quadratic parts of block scoping (16 units per `var`
/// copied into an enclosing scope), of destructuring's fast path and of
/// generator lowering's search for `yield` (one per node walked):
/// `work_budget` in the vendored `swc_ecma_compat_es2015`. All are quadratic
/// in the nesting depth and cost about 3–10 ns per unit with what goes with
/// them (release), so the fixed part is about 1–2 s; it lets through the
/// deepest nested `for (const a of b)` (2 499 levels: 200 M units). The part
/// per byte keeps big files clear of it; `significant` counts the bytes of
/// source that are neither whitespace nor comments, so padding buys nothing
/// (the corpus needs at most 10 units per byte, 10 M in all, which the fixed
/// part alone covers). Input that needs more fails like input nested too
/// deep, and the pass stops as soon as the budget is spent (2 500 nested
/// blocks of 40 `var`s each would need 1.8 G units).
pub(crate) fn lowering_work(significant: usize) -> u64 {
    LOWERING_WORK_BASE + LOWERING_WORK_PER_BYTE * significant as u64
}
const LOWERING_WORK_BASE: u64 = 210_000_000;
const LOWERING_WORK_PER_BYTE: u64 = 50;

/// The part of [`lowering_work`] that destructuring's walks may spend: a
/// node they walk costs up to three times as much as the others (nested
/// `for (const [a = g(), {b} = {}] of x)`), so they have a lower ceiling
/// (about 1 s). The corpus needs at most 10 units per byte here (3 % of what
/// it gets).
pub(crate) fn pattern_work(significant: usize) -> u64 {
    PATTERN_WORK_BASE + LOWERING_WORK_PER_BYTE * significant as u64
}
const PATTERN_WORK_BASE: u64 = 80_000_000;

/// The nesting limit for a stack of `size` bytes.
fn max_nesting(size: usize) -> u32 {
    (MAX_NESTING as u64 * size as u64 / STACKS[0] as u64) as u32
}

/// Inputs up to this many bytes run on the calling thread's kept worker.
pub(crate) const REUSE_MAX: usize = 8 << 10;

/// A job, called with the nesting limit for the worker's stack; it never
/// unwinds (panics are caught and answered).
type Job = Box<dyn FnOnce(u32) + Send>;

thread_local! {
    /// Job queue of this thread's kept worker.
    static WORKER: RefCell<Option<mpsc::Sender<Job>>> = const { RefCell::new(None) };
}

/// Where a job sends its result (once; later sends are ignored).
pub(crate) struct Reply<T>(Option<mpsc::SyncSender<Result<T, Error>>>);

impl<T> Reply<T> {
    pub(crate) fn send(&mut self, r: Result<T, Error>) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(r);
        }
    }
}

/// Runs `f` on a big-stack thread (the kept worker if `reuse`) and returns
/// what it sends to its [`Reply`]; a panic before that becomes
/// `Error::Internal` (message preserved). `f` gets the nesting limit for the
/// stack it runs on: if a stack of the preferred size cannot be allocated,
/// smaller ones are tried, with smaller limits.
pub(crate) fn run_big_stack<T: Send + 'static>(
    reuse: bool,
    f: impl FnOnce(u32, &mut Reply<T>) + Send + 'static,
) -> Result<T, Error> {
    let (tx, rx) = mpsc::sync_channel(1);
    let job: Job = Box::new(move |max_nesting| {
        let mut reply = Reply(Some(tx));
        if let Err(p) = catch_unwind(AssertUnwindSafe(|| f(max_nesting, &mut reply))) {
            reply.send(Err(panic_error(p)));
        }
    });
    if reuse {
        WORKER.with(|w| -> Result<(), Error> {
            let mut w = w.borrow_mut();
            let job = match w.as_ref() {
                Some(q) => match q.send(job) {
                    Ok(()) => return Ok(()),
                    // The worker is gone (cannot happen: it outlives its queue).
                    Err(mpsc::SendError(job)) => job,
                },
                None => job,
            };
            *w = Some(spawn(job, true)?);
            Ok(())
        })?;
    } else {
        spawn(job, false)?;
    }
    rx.recv().unwrap_or_else(|_| Err(Error::Internal("worker exited without a result".into())))
}

/// Starts a worker running `first`, then (if `keep`) the jobs sent to the
/// returned queue until it is dropped.
fn spawn(first: Job, keep: bool) -> Result<mpsc::Sender<Job>, Error> {
    let mut last = String::new();
    for &size in STACKS {
        let (tx, rx) = mpsc::channel::<Job>();
        let limit = max_nesting(size);
        let worker = move || {
            while let Ok(job) = rx.recv() {
                job(limit);
                if !keep {
                    break;
                }
                swc_core::atoms::hstr::global_atom_store_gc();
            }
        };
        match std::thread::Builder::new().name("taintflow".into()).stack_size(size).spawn(worker) {
            Ok(_) => {
                // The worker holds `rx` until it exits, so this cannot fail.
                let _ = tx.send(first);
                return Ok(tx);
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(Error::Internal(format!("spawn: {last}")))
}

/// Runs `f` on a new thread with a stack of `size` bytes (calibration).
#[cfg(feature = "calibrate")]
pub(crate) fn run_on_stack<T: Send + 'static>(
    size: usize,
    f: impl FnOnce(&mut Reply<T>) + Send + 'static,
) -> Result<T, Error> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .stack_size(size)
        .spawn(move || f(&mut Reply(Some(tx))))
        .map_err(|e| Error::Internal(format!("spawn: {e}")))?;
    rx.recv().unwrap_or_else(|_| Err(Error::Internal("worker exited without a result".into())))
}

fn panic_error(p: Box<dyn std::any::Any + Send>) -> Error {
    let m = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into());
    Error::Internal(format!("panic: {m}"))
}
