//! Per-stage wall-clock timings (`stage-timings` feature, for profiling only).
//!
//! Without the feature `stage` is a plain call.

#[cfg(feature = "stage-timings")]
mod imp {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    static TIMINGS: Mutex<Vec<(&'static str, Duration)>> = Mutex::new(Vec::new());

    pub(crate) fn stage<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = f();
        let d = t.elapsed();
        TIMINGS.lock().unwrap_or_else(|e| e.into_inner()).push((name, d));
        r
    }

    /// Stage timings recorded since the last call, in order.
    pub fn take_stage_timings() -> Vec<(&'static str, Duration)> {
        std::mem::take(&mut *TIMINGS.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[cfg(not(feature = "stage-timings"))]
mod imp {
    #[inline(always)]
    pub(crate) fn stage<T>(_: &'static str, f: impl FnOnce() -> T) -> T {
        f()
    }
}

pub(crate) use imp::stage;
#[cfg(feature = "stage-timings")]
pub use imp::take_stage_timings;
