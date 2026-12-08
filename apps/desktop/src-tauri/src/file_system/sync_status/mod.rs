//! Cloud sync status (Dropbox, iCloud Drive, Google Drive, OneDrive, …) for the
//! pane's per-row badge, on macOS and Windows.
//!
//! The status of one file comes from this OS's probe (`platform/`). Everything
//! else here exists because macOS's probe ends in a **synchronous XPC call into a
//! File Provider daemon that can block forever**, while the caller is a file pane
//! that re-asks for every visible path several times a second. Windows' probe is
//! one folder-record read, but a dead drive can hang it too, so it takes the same
//! road.
//!
//! - `../framework_pool.rs`: a long-lived, hard-capped set of 8 MB-stack OS threads.
//!   The probe never runs anywhere else (never rayon, never tokio's blocking pool).
//! - `cache.rs`: per-directory, TTL'd answers, so an unchanged folder is free.
//! - `service.rs`: one batch in flight at a time, cancellable, with a deadline that
//!   bounds the caller's wait and never the work.
//!
//! Design rationale and the incident that produced it: `DETAILS.md`.

mod bench;
mod cache;
mod platform;
mod service;

use crate::file_system::framework_pool::PoolConfig;
use cache::Ttls;
use serde::{Deserialize, Serialize};
use service::Service;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// Sync status for a file in a cloud-synced folder (Dropbox, iCloud, etc.).
// DEFAULT-OK: the zero value is `Unknown`, which is the ABSENCE of a claim rather than
// one — the variant exists to carry exactly that.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Synced,
    /// Stub file, content in cloud only.
    OnlineOnly,
    /// Content here, and the user asked the provider to always keep it on this
    /// device (Windows' "Always keep on this device", a pinned placeholder).
    AlwaysKept,
    Uploading,
    Downloading,
    /// Not a cloud file or status cannot be determined.
    #[default]
    Unknown,
}

/// What we learned about one file, which is more than the badge shows.
///
/// [`SyncStatus::Unknown`] means "no badge" for two opposite reasons, and they
/// want opposite cache lifetimes: "no cloud provider manages this file" is
/// structural and outlives any TTL, while "the read didn't answer" is a failure
/// that has to be retried soon. Keeping them apart in the TYPE is what stops a
/// failed read being remembered for half an hour — the cache stores this, and
/// `Unknown` can't be put into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncKnowledge {
    Synced,
    OnlineOnly,
    /// Only Windows' pinned Cloud Files placeholders answer this; a File Provider has
    /// no "always keep" state macOS reports.
    #[cfg_attr(
        target_os = "macos",
        allow(dead_code, reason = "only Windows' pinned placeholders answer it")
    )]
    AlwaysKept,
    Uploading,
    Downloading,
    /// No File Provider domain manages this path, so it has no cloud state at all.
    /// The permanent, correct answer for the overwhelming majority of files.
    NotCloudManaged,
    /// Nothing came back: the file vanished mid-probe, or the resource-value read
    /// failed. Says nothing about the file, so it's cached only long enough to
    /// damp a retry burst.
    Indeterminate,
}

impl SyncKnowledge {
    /// The badge the frontend draws for this. Both "no cloud file" and "no answer"
    /// collapse to [`SyncStatus::Unknown`], which is the absence of a badge.
    fn status(self) -> SyncStatus {
        match self {
            Self::Synced => SyncStatus::Synced,
            Self::OnlineOnly => SyncStatus::OnlineOnly,
            Self::AlwaysKept => SyncStatus::AlwaysKept,
            Self::Uploading => SyncStatus::Uploading,
            Self::Downloading => SyncStatus::Downloading,
            Self::NotCloudManaged | Self::Indeterminate => SyncStatus::Unknown,
        }
    }
}

/// Sizing of the thread pool the probe runs on.
///
/// `target_workers` is deliberately far below `available_parallelism()`: the work
/// is XPC latency, not CPU, and the pane asks about a visible range (tens of
/// paths), not a whole folder. `max_workers` is the number of threads this feature
/// can ever cost, including ones lost inside a provider that stopped answering.
const POOL: PoolConfig = PoolConfig {
    name: "cmdr-sync-status",
    target_workers: 4,
    max_workers: 12,
    wedged_after: Duration::from_secs(30),
    spare_after: None,
};

/// Roughly a hundred directories' worth of files. Overflow evicts whole
/// directories, least recently used first.
const CACHE_CAPACITY: usize = 4096;

const TTLS: Ttls = Ttls {
    settled: Duration::from_secs(60),
    transitional: Duration::from_secs(2),
    structural: Duration::from_secs(30 * 60),
    indeterminate: Duration::from_secs(2),
};

static SERVICE: LazyLock<Service> =
    LazyLock::new(|| Service::new(Arc::new(platform::sync_status_for), POOL, CACHE_CAPACITY, TTLS));

/// Sync status for many paths, waiting at most `deadline`.
///
/// The returned bool is "we ran out of time". Timing out abandons the *wait*, not
/// the work: the batch keeps running on the bounded pool and caches what it learns,
/// so a caller that asks again gets those answers without touching the provider.
pub async fn statuses_within(paths: Vec<String>, deadline: Duration) -> (HashMap<String, SyncStatus>, bool) {
    SERVICE.statuses_within(paths, deadline).await
}

/// Sync status for one path, for callers with no async context (the native context
/// menu). Bounded by `deadline`; falls back to [`SyncStatus::Unknown`] rather than
/// blocking the caller on an unresponsive provider. macOS only: Windows' context menu
/// asks no cloud facts yet.
#[cfg_attr(
    target_os = "windows",
    allow(
        dead_code,
        reason = "only macOS's context menu asks; Windows' asks no cloud facts yet"
    )
)]
pub fn status_within_blocking(path: &str, deadline: Duration) -> SyncStatus {
    SERVICE.status_within_blocking(path, deadline)
}

/// Forgets the cached statuses of the files directly inside `dir`. Called from the
/// listing change notification, so a badge follows what the filesystem did.
pub fn invalidate_dir(dir: &Path) {
    SERVICE.invalidate_dir(dir);
}

/// Forgets one file's cached status. For actions that change it without reliably
/// producing an FS event, like evicting a download (macOS's iCloud actions, the only
/// caller).
#[cfg_attr(
    target_os = "windows",
    allow(
        dead_code,
        reason = "only macOS's iCloud actions change a file's cloud state from Cmdr"
    )
)]
pub fn invalidate_path(path: &Path) {
    SERVICE.invalidate_path(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_status_serializes_to_the_names_the_frontend_expects() {
        assert_eq!(serde_json::to_string(&SyncStatus::Synced).unwrap(), "\"synced\"");
        assert_eq!(
            serde_json::to_string(&SyncStatus::OnlineOnly).unwrap(),
            "\"online_only\""
        );
        assert_eq!(
            serde_json::to_string(&SyncStatus::AlwaysKept).unwrap(),
            "\"always_kept\""
        );
        assert_eq!(serde_json::to_string(&SyncStatus::Uploading).unwrap(), "\"uploading\"");
        assert_eq!(
            serde_json::to_string(&SyncStatus::Downloading).unwrap(),
            "\"downloading\""
        );
    }
}
