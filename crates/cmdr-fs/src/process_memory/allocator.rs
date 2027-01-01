//! Which global allocator the app runs on, decided in one place.
//!
//! macOS defaults to the system allocator and Linux to mimalloc; the `mimalloc` feature
//! puts macOS on mimalloc too. `build.rs` folds that into the `cmdr_mimalloc` cfg, and
//! everything allocator-specific asks it: the type `main.rs` installs, the constant a
//! reader reports, and which heap reader runs. Why the platforms differ:
//! `crates/cmdr-fs/DETAILS.md` § "Which global allocator".

/// The allocator behind every Rust allocation in the shipped app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum GlobalAllocator {
    /// mimalloc. Its arenas sit under VM tag 100 (`IOAccelerator`), outside every malloc
    /// zone, so the zone APIs can't see the Rust heap.
    Mimalloc,
    /// The platform's `malloc`. On macOS the Rust heap shares the default malloc zone with
    /// Objective-C and C code, and shows as the `MALLOC_*` VM tags.
    System,
}

/// The allocator this build installs as its global one.
#[cfg(cmdr_mimalloc)]
pub const GLOBAL_ALLOCATOR: GlobalAllocator = GlobalAllocator::Mimalloc;
/// The allocator this build installs as its global one.
#[cfg(not(cmdr_mimalloc))]
pub const GLOBAL_ALLOCATOR: GlobalAllocator = GlobalAllocator::System;

/// The type the app's `main.rs` installs with `#[global_allocator]`.
#[cfg(cmdr_mimalloc)]
pub type GlobalAlloc = mimalloc::MiMalloc;
/// The type the app's `main.rs` installs with `#[global_allocator]`.
#[cfg(not(cmdr_mimalloc))]
pub type GlobalAlloc = std::alloc::System;

/// The value the app's `main.rs` installs with `#[global_allocator]`. Only a binary that
/// installs it runs on [`GLOBAL_ALLOCATOR`]: test binaries install their own counting
/// allocator over `System`.
#[cfg(cmdr_mimalloc)]
pub const GLOBAL_ALLOC: GlobalAlloc = mimalloc::MiMalloc;
/// The value the app's `main.rs` installs with `#[global_allocator]`. Only a binary that
/// installs it runs on [`GLOBAL_ALLOCATOR`]: test binaries install their own counting
/// allocator over `System`.
#[cfg(not(cmdr_mimalloc))]
pub const GLOBAL_ALLOC: GlobalAlloc = std::alloc::System;

/// Set what Cmdr wants different from the allocator's own defaults. `main` calls it before
/// anything else. Does nothing on the system allocator.
///
/// One option today: mimalloc hands freed memory back in 64 KiB steps. From 3.7 on it
/// defaults to 2 MiB steps on a Linux that has transparent huge pages, to keep those whole,
/// and then every partly free 2 MiB range stays resident: ~85 MiB more after a search and
/// listing burst (`docs/notes/performance/mimalloc-3-7-linux-2027-01-01.md`). A
/// `MIMALLOC_ALLOW_THP` in the environment still wins.
pub fn configure_global_allocator() {
    #[cfg(cmdr_mimalloc)]
    // SAFETY: a plain atomic store into mimalloc's option table, valid at any time and from
    // any thread; the id is mimalloc's own constant, which it also range-checks.
    unsafe {
        mimalloc::sys::mi_option_set_default(mimalloc::sys::mi_option_allow_thp, ALLOW_HUGE_PAGES);
    }
}

/// mimalloc's `allow_thp`: 0 turns huge pages off for the whole process (and every process it
/// starts), 1 uses them, 2 uses them and never gives back less than a whole one.
#[cfg(cmdr_mimalloc)]
const ALLOW_HUGE_PAGES: std::ffi::c_long = 1;

#[cfg(all(test, cmdr_mimalloc))]
mod tests {
    use super::*;

    #[test]
    fn freed_memory_goes_back_in_steps_smaller_than_a_huge_page() {
        configure_global_allocator();
        // SAFETY: a plain read of mimalloc's option table, by mimalloc's own constant.
        let allow_thp = unsafe { mimalloc::sys::mi_option_get(mimalloc::sys::mi_option_allow_thp) };
        assert_eq!(allow_thp, ALLOW_HUGE_PAGES);
    }
}
