//! The one mapping from the reading core's [`ArchiveError`] onto [`VolumeError`].

use cmdr_fs::volume::{LockedContainer, VolumeError};

use crate::ArchiveError;

/// Maps the reading core's [`ArchiveError`] onto [`VolumeError`], typed only (no
/// message-string classification).
///
/// The path-shaped errors map to their native `VolumeError` twins so
/// path-aware callers keep working. Encryption maps to the typed
/// `NeedsPassword { wrong_attempt }` the frontend prompts on; the rejection
/// family (not-a-zip / unsupported) collapses to `NotSupported`, damaged data to
/// `ArchiveDamaged`, an archive past one of our limits to `ArchiveTooLarge`, and
/// a faulted byte source to `IoError`: this is the mid-browse **backstop**. A
/// listing words the first two as one "damaged archive" copy
/// (`ListingErrorReason::ArchiveUnreadable`): `ArchiveDamaged` by its type,
/// `NotSupported` from the path at the listing seam (`host_wiring/listing/events.rs`).
/// `ArchiveTooLarge` has words of its own, since that archive may be fine. A copy
/// words `ArchiveDamaged` as its own "this archive entry is damaged".
pub(super) fn to_volume_error(err: ArchiveError) -> VolumeError {
    // EXHAUSTIVE on purpose (no wildcard): a new `ArchiveError` variant must fail
    // to compile here and force a conscious mapping, rather than silently
    // defaulting to `NotSupported`. A future non-rejection variant (say a
    // transient source error once remote-backed archives land) would be
    // mis-served by a catch-all.
    // This is the repo's compile-time-tripwire convention (see `analytics.rs`).
    match err {
        // Path-shaped errors keep their native `VolumeError` twins so path-aware
        // callers keep working.
        ArchiveError::NotFound(path) => VolumeError::NotFound(path),
        ArchiveError::IsADirectory(path) => VolumeError::IsADirectory(path),
        // A link has nothing to copy but itself: one counted skip for whoever can't
        // make it, ❌ never a stand-in file.
        ArchiveError::IsALink(path) => VolumeError::NoContent(path),
        // A structurally broken archive or an entry whose bytes don't decode: a
        // fact about the data, typed so a copy says "damaged" with no Retry and
        // sends no error report (cmdr-reports#142).
        ArchiveError::Corrupt(message) => VolumeError::ArchiveDamaged(message.into()),
        // A live byte-source fault: a serious I/O condition on the path being read.
        ArchiveError::Io { detail, raw_os_error } => VolumeError::IoError {
            message: detail,
            raw_os_error,
        },
        // Password-protected: a typed signal the frontend prompts on (distinct
        // from the rejection family below so it never reads as "damaged"). No
        // password tried yet vs. a rejected one:
        ArchiveError::Encrypted => VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: false,
        },
        ArchiveError::WrongPassword => VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: true,
        },
        // A multi-volume set without one of its parts: typed, naming the part,
        // so the listing and a copy both say which one to bring back.
        ArchiveError::MissingVolume(name) => VolumeError::MissingArchivePart(name),
        // Fine, but past what Cmdr spends on one archive: typed, so the pane says
        // that and never "damaged".
        ArchiveError::TooLarge(message) => VolumeError::ArchiveTooLarge(message.into()),
        limit @ (ArchiveError::TooManyItems { .. } | ArchiveError::PathsTooLong { .. }) => {
            VolumeError::ArchiveTooLarge(cmdr_fs::error_detail::ErrorDetail::of(limit))
        }
        // The rejection family — "this backend can't serve this archive":
        // not-a-zip, or an unsupported codec. Both collapse to `NotSupported`.
        ArchiveError::NotAnArchive | ArchiveError::Unsupported(_) => VolumeError::NotSupported,
    }
}
