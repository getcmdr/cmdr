//! A drive that keeps a file's tags in `._name` beside it ([`crate::apple_double`]), played on any
//! disk, since no automated test may attach a FAT or exFAT image.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::ignore_poison::IgnorePoison;

static ROOTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// How many are played, so a removal pays one relaxed load while none is.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// While it lives, everything under its folder is on such a drive: the volume probe says so, and
/// removing `name` takes `._name` along, as macOS's kernel does.
#[must_use = "the folder is an ordinary one again when the guard drops"]
pub struct PlayedSidecarDrive(PathBuf);

impl PlayedSidecarDrive {
    /// Plays one at `root`, a folder this test alone uses.
    pub fn at(root: &Path) -> Self {
        let mut roots = ROOTS.lock_ignore_poison();
        roots.push(root.to_path_buf());
        COUNT.store(roots.len(), Ordering::Relaxed);
        Self(root.to_path_buf())
    }
}

impl Drop for PlayedSidecarDrive {
    fn drop(&mut self) {
        let mut roots = ROOTS.lock_ignore_poison();
        roots.retain(|root| *root != self.0);
        COUNT.store(roots.len(), Ordering::Relaxed);
    }
}

/// Whether `path` is on a played one.
pub(crate) fn is_on_one(path: &Path) -> bool {
    COUNT.load(Ordering::Relaxed) > 0 && ROOTS.lock_ignore_poison().iter().any(|root| path.starts_with(root))
}

/// The kernel's part once `removed` is gone.
pub(crate) fn take_its_sidecar(removed: &Path) {
    if is_on_one(removed)
        && let Some(name) = removed.file_name()
    {
        let mut sidecar = std::ffi::OsString::from("._");
        sidecar.push(name);
        drop(std::fs::remove_file(removed.with_file_name(sidecar)));
    }
}
