//! The filesystem questions routing asks this machine's disk, and the deadline
//! the async [`resolve`](VolumeManager::resolve) asks them under.
//!
//! Two routes can't decide from a path's text and the volume's kind alone: a
//! `.zip` boundary on a LOCAL parent is confirmed by a `stat` and a magic sniff,
//! and the git portal's ID is keyed on the repo's canonical root. "Local"
//! includes an OS-mounted share (`/Volumes/<share>`), where either call can wait
//! 30–120 s on a hung mount. So `resolve` runs them on the blocking pool under
//! [`ROUTING_DISK_DEADLINE`] (`blocking_with_timeout`), ❌ never on the executor,
//! and the sync `resolve_local_only` asks them inline on its own walker thread.
//!
//! [`RoutingDisk`] is the seam: production asks the real disk ([`HostDisk`]), and
//! a test hands in a disk that never answers to pin the deadline.

use super::VolumeManager;
use cmdr_archive::{ArchiveConfirmer, ArchiveFormat};
use cmdr_fs::app_path::{AppPath, AppPathBuf, RelativeAppPathBuf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long `resolve` waits on one routing question to the disk: the read tier
/// (`commands/CLAUDE.md`). A healthy disk or share answers in milliseconds; past
/// this the route is undecided rather than the caller kept waiting.
pub(super) const ROUTING_DISK_DEADLINE: Duration = Duration::from_secs(2);

/// What routing asks this machine's filesystem. Every method may block for as
/// long as the mount under the path does.
pub(crate) trait RoutingDisk: Send + Sync {
    /// The `(archive, inner, format)` split when `path` crosses into a real archive
    /// FILE on this machine's disk ([`ArchiveConfirmer::confirm_on_disk`]), with the
    /// format it was confirmed as.
    fn confirm_archive(
        &self,
        confirmer: &ArchiveConfirmer,
        path: &AppPath,
    ) -> Option<(AppPathBuf, RelativeAppPathBuf, ArchiveFormat)>;

    /// `path` with symlinks resolved, or `None` when it can't be (missing, no
    /// access): the key two spellings of one archive or repo share.
    fn canonicalize(&self, path: &Path) -> Option<PathBuf>;
}

/// The real disk.
pub(super) struct HostDisk;

impl RoutingDisk for HostDisk {
    fn confirm_archive(
        &self,
        confirmer: &ArchiveConfirmer,
        path: &AppPath,
    ) -> Option<(AppPathBuf, RelativeAppPathBuf, ArchiveFormat)> {
        confirmer.confirm_on_disk(path)
    }

    fn canonicalize(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// The disk routing asks, and how long `resolve` waits on it.
pub(super) struct RoutingDiskAccess {
    pub(super) disk: Arc<dyn RoutingDisk>,
    pub(super) deadline: Duration,
}

impl Default for RoutingDiskAccess {
    fn default() -> Self {
        Self {
            disk: Arc::new(HostDisk),
            deadline: ROUTING_DISK_DEADLINE,
        }
    }
}

impl VolumeManager {
    /// A manager whose routing asks `disk`, waiting `deadline` per question: for
    /// a test standing in for a share that never answers.
    #[cfg(test)]
    pub(crate) fn with_routing_disk(disk: Arc<dyn RoutingDisk>, deadline: Duration) -> Self {
        Self {
            routing_disk: RoutingDiskAccess { disk, deadline },
            ..super::test_routes::test_registry()
        }
    }

    /// The disk routing asks right now.
    pub(super) fn routing_disk(&self) -> Arc<dyn RoutingDisk> {
        Arc::clone(&self.routing_disk.disk)
    }

    /// Runs `question` against the routing disk on the blocking pool, under the
    /// routing deadline. `None` when the disk didn't answer in time (or the task
    /// panicked): the caller treats the route as undecided. A late answer lands
    /// on its own thread and is dropped.
    pub(super) async fn ask_routing_disk<T: Send + 'static>(
        &self,
        question: impl FnOnce(&dyn RoutingDisk) -> T + Send + 'static,
    ) -> Option<T> {
        let disk = self.routing_disk();
        cmdr_fs::deadline::blocking_with_timeout(self.routing_disk.deadline, None, move || {
            Some(question(disk.as_ref()))
        })
        .await
    }
}

#[cfg(test)]
#[path = "routing_disk_tests.rs"]
mod routing_disk_tests;
