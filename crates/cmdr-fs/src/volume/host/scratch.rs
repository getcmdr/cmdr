//! Room on the local disk for a short-lived copy a backend can't read in place.
//!
//! An archive inside an archive is the case that needs it: the outer archive
//! serves its entries as streams only, and a zip or 7z parser reads the tail
//! first and then seeks back, so the inner archive has to be unpacked to a local
//! file before it parses. The backend streams the bytes itself (so its errors
//! stay typed); this seam only says WHERE they may go and HOW MANY may.
//!
//! The host owns the budget and the cleanup:
//!
//! - **The budget is global**, across every live reservation, so a stack of
//!   nested archives and a zip bomb one level down hit the same ceiling.
//! - **The folder goes when the [`ScratchDir`] drops**, and the host reaps any a
//!   crash left behind at its next launch.
//!
//! ❌ Never write past [`ScratchDir::cap`]: a declared size can lie (a zip's
//! central directory is only checked at the end), so the cap is a backstop the
//! writer enforces while streaming, not a promise the header made.

use std::path::{Path, PathBuf};

/// Where a backend may put a short-lived local copy.
///
/// Cmdr answers this with a folder under its own data directory and a budget
/// sized from that drive's free space; a test answers with a temp folder
/// (`TempScratch`), and [`VolumeHost::detached`](super::VolumeHost::detached)
/// answers [`ScratchRefusal::Unavailable`].
pub trait ScratchSpace: Send + Sync {
    /// A fresh, empty, private folder for one copy of `size` bytes (`None` when
    /// the source doesn't say), held until the returned guard drops.
    ///
    /// # Errors
    ///
    /// [`ScratchRefusal::TooLarge`] when `size` is over what the budget has left,
    /// before a byte is written; [`ScratchRefusal::Unavailable`] when the host
    /// has nowhere to put it.
    fn reserve(&self, size: Option<u64>) -> Result<ScratchDir, ScratchRefusal>;

    /// [`reserve`](Self::reserve) for one file of `size` bytes a person asked to
    /// copy, which passes through this disk because its device can't read and
    /// write at once (MTP, #2661). Browsing an archive is Cmdr's own idea, so
    /// its budget is small; this copy may take whatever the disk can spare.
    ///
    /// Default: the same budget as [`reserve`](Self::reserve).
    ///
    /// # Errors
    ///
    /// As [`reserve`](Self::reserve), with [`ScratchRefusal::TooLarge`]'s `cap`
    /// what the disk can spare.
    fn reserve_for_copy(&self, size: u64) -> Result<ScratchDir, ScratchRefusal> {
        self.reserve(Some(size))
    }
}

/// Why [`ScratchSpace::reserve`] gave no folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScratchRefusal {
    /// The host has no scratch space to give (a test, a tool, the browser build).
    Unavailable,
    /// The copy would take more than the budget has left.
    TooLarge {
        /// The bytes asked for.
        size: u64,
        /// The most the budget had left.
        cap: u64,
    },
}

/// A private folder for one local copy, removed (with everything in it) when
/// this drops, which is also when its share of the budget comes back.
pub struct ScratchDir {
    path: PathBuf,
    cap: u64,
    /// Whatever the host holds the reservation by; dropped after the folder goes.
    _hold: Option<Box<dyn Send + Sync>>,
}

impl ScratchDir {
    /// A guard over the folder at `path` (which the host has created), good for
    /// at most `cap` bytes. `hold` is dropped after the folder is removed, so a
    /// host's budget counts the bytes until they're really gone.
    pub fn new(path: PathBuf, cap: u64, hold: Option<Box<dyn Send + Sync>>) -> Self {
        Self { path, cap, _hold: hold }
    }

    /// The folder to write in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The most the copy may write. A writer stops at this many bytes and
    /// reports the copy as too large, ❌ never writes on.
    pub fn cap(&self) -> u64 {
        self.cap
    }
}

impl std::fmt::Debug for ScratchDir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScratchDir")
            .field("cap", &self.cap)
            .finish_non_exhaustive()
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Err(e) = crate::dir_read::remove_dir_all(&self.path) {
            log::debug!(
                target: "cmdr_fs::volume::host",
                "scratch cleanup left {}: {e}",
                crate::log_private::LogPrivate::dir_path(&self.path)
            );
        }
    }
}

/// No scratch space: every reservation is refused.
pub(super) struct NoScratch;

impl ScratchSpace for NoScratch {
    fn reserve(&self, _size: Option<u64>) -> Result<ScratchDir, ScratchRefusal> {
        Err(ScratchRefusal::Unavailable)
    }
}

#[cfg(any(test, feature = "testing"))]
pub use temp::TempScratch;

#[cfg(any(test, feature = "testing"))]
mod temp {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use super::{ScratchDir, ScratchRefusal, ScratchSpace};

    /// A [`ScratchSpace`] under a test's own folder, with a budget it counts the
    /// way the app's does, so a test can assert a stack shares one ceiling and
    /// that every folder is gone when its holder drops.
    pub struct TempScratch {
        root: PathBuf,
        budget: u64,
        reserved: Arc<AtomicU64>,
        handed_out: AtomicUsize,
    }

    impl TempScratch {
        /// Scratch under `root` (which must exist), `budget` bytes in all.
        pub fn new(root: PathBuf, budget: u64) -> Self {
            Self {
                root,
                budget,
                reserved: Arc::new(AtomicU64::new(0)),
                handed_out: AtomicUsize::new(0),
            }
        }

        /// How many folders it has handed out so far.
        pub fn reservations(&self) -> usize {
            self.handed_out.load(Ordering::SeqCst)
        }

        /// Bytes reserved by guards still alive.
        pub fn reserved_bytes(&self) -> u64 {
            self.reserved.load(Ordering::SeqCst)
        }
    }

    /// Gives its bytes back to the budget when dropped.
    struct Hold {
        reserved: Arc<AtomicU64>,
        bytes: u64,
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            self.reserved.fetch_sub(self.bytes, Ordering::SeqCst);
        }
    }

    impl ScratchSpace for TempScratch {
        fn reserve(&self, size: Option<u64>) -> Result<ScratchDir, ScratchRefusal> {
            let left = self.budget.saturating_sub(self.reserved.load(Ordering::SeqCst));
            if let Some(size) = size
                && size > left
            {
                return Err(ScratchRefusal::TooLarge { size, cap: left });
            }
            let bytes = size.unwrap_or(left);
            let n = self.handed_out.fetch_add(1, Ordering::SeqCst);
            let path = self.root.join(format!("scratch-{n}"));
            std::fs::create_dir(&path).map_err(|_| ScratchRefusal::Unavailable)?;
            self.reserved.fetch_add(bytes, Ordering::SeqCst);
            let hold = Hold {
                reserved: Arc::clone(&self.reserved),
                bytes,
            };
            Ok(ScratchDir::new(path, bytes, Some(Box::new(hold))))
        }
    }
}
