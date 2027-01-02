//! Linux: the shared POSIX reader (`unix.rs`); `errno` lives at `__errno_location`.

#[cfg(test)]
pub(crate) use super::unix::{CLOSEDIR, Closer, remove_dir_all_closing_with};
pub(crate) use super::unix::{RawEntry, Stream, list_with_sizes, remove_dir_all};

/// See the re-export in `mod.rs`.
pub(crate) const RMDIR_TAKES_DOTTED_FILES: bool = false;

/// This thread's `errno` slot.
pub(crate) fn errno_slot() -> *mut i32 {
    // SAFETY: `__errno_location` has no preconditions and returns this thread's slot.
    unsafe { libc::__errno_location() }
}
