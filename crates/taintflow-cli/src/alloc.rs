//! The global allocator (mimalloc) with an optional cap on live heap bytes
//! (`serve --max-memory`). Over the cap an allocation fails, which aborts
//! the process. Uncapped, the cost is one relaxed load per allocation.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed};

// mimalloc v3 here: the addon is on v2 only because v3 crashes a Node worker
// that loads it after another worker exited; a plain process is unaffected.
pub struct Capped;

/// The cap in bytes; 0: none.
static CAP: AtomicUsize = AtomicUsize::new(0);
/// Bytes allocated minus bytes freed since the cap was set (signed: memory
/// allocated before may be freed after). Approximate by design: memory
/// allocated before the cap is not counted; concurrent allocations near the
/// cap may be refused by each other's transient reservation; a shrinking
/// `realloc` that fails still counts as shrunk.
static LIVE: AtomicIsize = AtomicIsize::new(0);

/// Caps live heap allocations at `bytes` from now on.
pub fn set_cap(bytes: usize) {
    CAP.store(bytes, Relaxed);
}

impl Capped {
    #[inline]
    fn reserve(size: usize) -> bool {
        let cap = CAP.load(Relaxed);
        if cap == 0 {
            return true;
        }
        let live = LIVE.fetch_add(size as isize, Relaxed) + size as isize;
        if live > cap as isize {
            LIVE.fetch_sub(size as isize, Relaxed);
            return false;
        }
        true
    }

    #[inline]
    fn release(size: usize) {
        if CAP.load(Relaxed) != 0 {
            LIVE.fetch_sub(size as isize, Relaxed);
        }
    }
}

unsafe impl GlobalAlloc for Capped {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !Self::reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        mimalloc::MiMalloc.alloc(layout)
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !Self::reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        mimalloc::MiMalloc.alloc_zeroed(layout)
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        Self::release(layout.size());
        mimalloc::MiMalloc.dealloc(ptr, layout)
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() {
            if !Self::reserve(new_size - layout.size()) {
                return std::ptr::null_mut();
            }
        } else {
            Self::release(layout.size() - new_size);
        }
        let p = mimalloc::MiMalloc.realloc(ptr, layout, new_size);
        if p.is_null() && new_size > layout.size() {
            Self::release(new_size - layout.size());
        }
        p
    }
}
