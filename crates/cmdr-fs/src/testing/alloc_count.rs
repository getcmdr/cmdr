//! Counts heap allocations and bytes, for a test that pins an allocation ceiling.
//!
//! A binary gets exactly ONE global allocator, so the crate whose test binary measures
//! installs [`CountingAllocator`] itself:
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOCATOR: cmdr_fs::testing::alloc_count::CountingAllocator =
//!     cmdr_fs::testing::alloc_count::CountingAllocator;
//! ```
//!
//! Then [`allocations_during`] counts every allocation the whole process makes while its
//! closure runs, worker threads included (a listing may hop to a blocking pool). nextest
//! runs each test in its own process, so nothing else in the suite counts along.
//! [`heap_during`] measures bytes the same way: what's still held after, and the peak. The
//! allocator is `System` with one relaxed load per call while no count is open.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
/// Bytes allocated minus bytes freed since the count opened, and the highest that got.
static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
static PEAK_BYTES: AtomicI64 = AtomicI64::new(0);

/// `System`, plus a counter of allocations (`alloc`, `alloc_zeroed`, `realloc`) that
/// [`allocations_during`] reads, and of live bytes that [`heap_during`] reads.
pub struct CountingAllocator;

fn count(grown_by: i64) {
    if COUNTING.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        track(grown_by);
    }
}

fn track(grown_by: i64) {
    let live = LIVE_BYTES.fetch_add(grown_by, Ordering::Relaxed) + grown_by;
    PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
}

/// A `Layout`'s size never passes `isize::MAX`, so it always fits.
fn bytes(size: usize) -> i64 {
    size as i64
}

// SAFETY: every method forwards its arguments unchanged to `System`, whose `GlobalAlloc`
// impl is sound; the only added work is relaxed atomics, which never allocate and so
// can't re-enter the allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(bytes(layout.size()));
        // SAFETY: `layout` is our caller's, forwarded untouched.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(bytes(layout.size()));
        // SAFETY: `layout` is our caller's, forwarded untouched.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(bytes(new_size) - bytes(layout.size()));
        // SAFETY: `ptr`, `layout`, and `new_size` are our caller's, forwarded untouched.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Ordering::Relaxed) {
            track(-bytes(layout.size()));
        }
        // SAFETY: `ptr` and `layout` are our caller's, forwarded untouched.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// `work`'s result and how many allocations the process made while it ran. Reads zero
/// unless the test binary installed [`CountingAllocator`].
///
/// The whole process counts, so ❌ never let `work` decide on timing whether to spawn a
/// thread: a tokio runtime's blocking pool spawns one when its thread is still busy, so
/// the measuring runtime needs `max_blocking_threads(1)`.
pub fn allocations_during<T>(work: impl FnOnce() -> T) -> (T, u64) {
    ALLOCATIONS.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let out = work();
    COUNTING.store(false, Ordering::SeqCst);
    (out, ALLOCATIONS.load(Ordering::SeqCst))
}

/// What [`heap_during`] measured, in bytes past what the process held when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapUse {
    /// Still allocated once the work returned, its result included.
    pub held: i64,
    /// The most that was allocated at once while it ran.
    pub peak: i64,
}

/// `work`'s result and the heap it took. Reads zero unless the test binary installed
/// [`CountingAllocator`]. The whole process counts, as in [`allocations_during`].
pub fn heap_during<T>(work: impl FnOnce() -> T) -> (T, HeapUse) {
    LIVE_BYTES.store(0, Ordering::SeqCst);
    PEAK_BYTES.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let out = work();
    COUNTING.store(false, Ordering::SeqCst);
    let used = HeapUse {
        held: LIVE_BYTES.load(Ordering::SeqCst),
        peak: PEAK_BYTES.load(Ordering::SeqCst),
    };
    (out, used)
}

/// The allocations one listed entry costs: a listing of one entry minus a listing of
/// none, so the fixed cost of a listing cancels out. `count_at(n)` lists a folder of `n`
/// entries and reports what that cost.
///
/// One entry, ❌ never a slope over many: a listing's sort can allocate per COMPARISON
/// (`InMemoryVolume` lowercases both names), and how many comparisons a sort makes
/// depends on the order a `HashMap` hands the entries over, which changes per process.
/// One entry makes no comparison, so the count is exact and the same every run.
pub fn allocations_for_one_entry(mut count_at: impl FnMut(u64) -> u64) -> u64 {
    // Warm whatever a first call sets up once (thread pools, lazy statics).
    count_at(1);
    let none = count_at(0);
    let one = count_at(1);
    one.saturating_sub(none)
}
