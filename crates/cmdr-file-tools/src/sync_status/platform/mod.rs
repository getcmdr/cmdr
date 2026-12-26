//! Picks this OS's probe: what one file's cloud state is.

use super::SyncStatus;
use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// What we learned about one file, which is more than the badge shows.
///
/// [`SyncStatus::Unknown`] means "no badge" for two opposite reasons, and they
/// want opposite cache lifetimes: "no cloud provider manages this file" is
/// structural and outlives any TTL, while "the read didn't answer" is a failure
/// that has to be retried soon. Keeping them apart in the TYPE is what stops a
/// failed read being remembered for half an hour — the cache stores this, and
/// `Unknown` can't be put into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyncKnowledge {
    Synced,
    OnlineOnly,
    /// Only Windows' pinned Cloud Files placeholders answer this; a File Provider has
    /// no "always keep" state macOS reports.
    #[cfg_attr(
        target_os = "macos",
        allow(dead_code, reason = "only Windows' pinned placeholders answer it")
    )]
    AlwaysKept,
    /// Never Windows' answer, nor is `Downloading`: both live in the sync engine's own process
    /// (`windows.rs`).
    #[cfg_attr(
        all(target_os = "windows", not(test)),
        expect(dead_code, reason = "a placeholder's state doesn't say it's uploading")
    )]
    Uploading,
    #[cfg_attr(
        target_os = "windows",
        expect(dead_code, reason = "a placeholder's state doesn't say it's downloading")
    )]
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
    pub(super) fn status(self) -> SyncStatus {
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

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> SyncKnowledge = sync_status_for;
    let _: fn(&Path, &Path) -> Option<String> = provider_name;
}

/// What the OS knows about one native path's cloud state. May block for as long as
/// the owning provider takes (macOS's XPC), so it runs only on the service's pool.
pub(super) use imp::sync_status_for;

/// The display name of the cloud provider that owns native `path`, from the path's
/// shape alone (no syscall: a wedge report must not block), or `None`.
pub(super) use imp::provider_name;

/// The macOS probe with its File Provider domain resolver injected, for the bench.
#[cfg(all(test, target_os = "macos"))]
pub(super) use imp::knowledge_for;
