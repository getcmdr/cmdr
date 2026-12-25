//! How a volume's refusal reads to the viewer: the one mapping from `VolumeError` to
//! `ViewerError`, shared by the viewer's own positioned reads and the host's pulls.

use std::path::Path;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::volume::{RemoteRefuser, RoutedKind, VolumeError};
use serde::Serialize;

use super::{ArchiveFailureKind, ViewerError};

/// Who can let the viewer read a file it was refused, which is what the window's advice
/// turns on: the payload of `ViewerError::PermissionDenied`. Decided by [`read_refusal`],
/// from the path's scheme and the local privacy and mount probes, ❌ never from a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ReadRefusal {
    /// macOS privacy protection (TCC) keeps Cmdr out: Full Disk Access lets it in.
    SystemPrivacy,
    /// This computer's file permissions: the file's owner or an administrator can grant access.
    FilePermissions,
    /// A server, a mounted share, or a cloud storage account turned down the account Cmdr
    /// connected with: whoever manages it can grant access.
    Server,
    /// A phone (ADB, MTP): Android keeps the path for the system and its apps.
    Phone,
}

/// Maps a `VolumeError` from a read of `path` into a typed `ViewerError`.
/// Path-shaped errors keep their twins whatever the source; the rest depend on it.
///
/// A locked container (`NeedsPassword`) keeps what it is and whether a password was just
/// refused, so the viewer window can prompt and retry, as a copy and a listing do.
///
/// The archive family has its own frontend copy under `ViewerError::Archive`, which
/// the FE renders without inspecting the typed failure or message string. The typed
/// failure preserves `NotSupported` for non-UI consumers. A failed READ is never in
/// that family: an `IoError` is `Io` on every route, with the window's Retry. A portal read and a plain
/// pull have no such family (a repository, git or restic, that can't be opened is a
/// fault, not a kind of file), so they stay a plain `Io`.
pub fn map_volume_error(err: VolumeError, routed: Option<RoutedKind>, path: &AppPath) -> ViewerError {
    match err {
        VolumeError::NotFound(path) => ViewerError::NotFound { path },
        VolumeError::IsADirectory(_) => ViewerError::IsDirectory,
        // Whichever route read it: a zip in cold storage is as unreadable as a
        // file there, and the fix is the same restore.
        VolumeError::ColdStorage(_) => ViewerError::ColdStorage,
        // Open somewhere else, on any route: a zip someone holds open is as closed to
        // a read as a file, and the fix is the same (cmdr-reports#110).
        VolumeError::FileInUse(_) => ViewerError::FileInUse,
        VolumeError::LinkTargetUnreachable(_) => ViewerError::LinkTargetUnreachable,
        VolumeError::LinkNeedsConsent(_) => ViewerError::LinkNeedsConsent,
        // On any route too: a zip nobody may read, or on a share that dropped, has the
        // same way out as a file there.
        VolumeError::PermissionDenied { .. } => ViewerError::PermissionDenied {
            refusal: read_refusal(&path.wire(), path.native_if_any().as_deref()),
        },
        VolumeError::DeviceDisconnected(_) => ViewerError::DeviceDisconnected,
        VolumeError::DirectConnectionOff(_) => ViewerError::DirectConnectionOff,
        // Whichever route read it: the container says what's locked, so the viewer
        // window prompts for that one's password and retries the open.
        VolumeError::NeedsPassword {
            container,
            wrong_attempt,
        } => ViewerError::NeedsPassword {
            container,
            wrong_attempt,
        },
        // A read that failed is a fault to retry on any route, ❌ never "this archive
        // may be damaged": the archive may be fine, and its file only came up short
        // or didn't arrive (a cloud stub's first read, getcmdr/cmdr#1934).
        VolumeError::IoError { .. } => ViewerError::Io {
            message: ErrorDetail::of(err),
        },
        // An archive inside an archive too large to unpack: the same refusal, and the
        // same way out (copy it out), as a file too large to pull.
        VolumeError::NestedArchiveTooLarge { size, cap, .. } => ViewerError::TooLargeToPreview { size, cap },
        other => match routed {
            Some(RoutedKind::Archive | RoutedKind::ArchiveInSnapshot | RoutedKind::NestedArchive) => {
                ViewerError::Archive {
                    failure: match other {
                        VolumeError::NotSupported => ArchiveFailureKind::Unsupported,
                        VolumeError::ArchiveTooLarge(_) => ArchiveFailureKind::TooLarge,
                        VolumeError::NoContent(_) => ArchiveFailureKind::Link,
                        _ => ArchiveFailureKind::Unreadable,
                    },
                    message: ErrorDetail::of(other),
                }
            }
            Some(RoutedKind::GitPortal | RoutedKind::Restic) | None => ViewerError::Io {
                message: ErrorDetail::of(other),
            },
        },
    }
}

/// Who can lift a refusal to read `app_path` (`native`, its OS spelling, if it has one).
/// The far side first, by the path's scheme; then this Mac's privacy gate and a mounted
/// share, the same probes the pane's listing error asks
/// (`cmdr_fs::volume::friendly_error::volume_error`). Costs a directory read and a
/// `statfs` at most, so call it on a refusal only.
pub(crate) fn read_refusal(app_path: &str, native: Option<&Path>) -> ReadRefusal {
    match cmdr_fs::volume::refuser_of_path(app_path) {
        Some(RemoteRefuser::Phone) => ReadRefusal::Phone,
        Some(RemoteRefuser::Server | RemoteRefuser::ObjectStore) => ReadRefusal::Server,
        None => match native {
            Some(path) if cmdr_fs::tcc_paths::tcc_denial_is_plausible(path) => ReadRefusal::SystemPrivacy,
            Some(path) if cmdr_fs::tcc_paths::is_network_volume_path(path) => ReadRefusal::Server,
            _ => ReadRefusal::FilePermissions,
        },
    }
}

#[cfg(test)]
#[path = "volume_error_test.rs"]
mod tests;
