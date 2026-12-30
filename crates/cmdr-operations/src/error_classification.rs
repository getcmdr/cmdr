//! Maps raw `std::io::Error` values into typed `WriteOperationError` variants.
//!
//! Only the errno's `OsErrorClass` and `ErrorKind` are consulted, never the
//! formatted message. The
//! `IoResultExt` extension trait and the
//! `From<std::io::Error>` impl are the two entry points local-FS code uses to
//! attach a typed variant (and a path) to an IO failure; the native copy calls
//! (`macos_copy`, `linux_copy`) use `classify_copy_io_error`, which also picks
//! the path.

use std::path::Path;

use cmdr_fs::os_error::OsErrorClass;

use super::types::{PermissionSide, ReadOnlySide, WriteOperationError};

/// Classifies a raw `std::io::Error` into a specific `WriteOperationError` variant.
///
/// Only the errno's class and `ErrorKind` are consulted — never the formatted message.
/// Backend errors (SMB, MTP, etc.) are typed and flow through
/// `transfer/volume/transfer_error.rs::map_volume_error`, so this function only sees
/// `std::io::Error` values produced by local-FS calls, which always carry an OS
/// code on Unix. Pre-fix the function had a lowercase-substring
/// fallback (`"disconnect"`, `"read-only"`, `"connection"`, `"operation not
/// permitted"`, …) that quietly misclassified errors on localized macOS
/// (the wording localizes; the substrings don't match) and was the exact
/// shape AGENTS.md bans.
pub(super) fn classify_io_error(e: &std::io::Error, path: String) -> WriteOperationError {
    if cmdr_fs::link_refusal::is_acts_on_target(e) {
        return WriteOperationError::LinkActsOnTarget { path };
    }
    // A few Windows codes mean the link dropped on a share and the drive leaving elsewhere
    // (`ERROR_DEV_NOT_EXIST`), so the class reads where the call failed.
    let class = OsErrorClass::of_io_at(e, &path);
    if let Some(class) = class {
        match class {
            OsErrorClass::ReadOnlyFilesystem => {
                // EROFS came back from a WRITE, so the refusing half is the
                // destination by construction.
                return WriteOperationError::ReadOnlyDevice {
                    path,
                    device_name: None,
                    side: ReadOnlySide::Destination,
                };
            }
            OsErrorClass::NameTooLong => return WriteOperationError::NameTooLong { path },
            // The refused write measured nothing, so it's the sizeless variant.
            OsErrorClass::NoSpace | OsErrorClass::QuotaExceeded => {
                return WriteOperationError::DestinationFull { path };
            }
            // The one transport set, shared with the transfer engine's retry and
            // outage wait, so both agree on what "the link dropped" is.
            class if class.is_transport() => {
                return WriteOperationError::ConnectionInterrupted { path };
            }
            // Both are a drive that isn't there any more: `ENODEV` from a mount
            // that's gone, `ENXIO` from a device node whose hardware left. The
            // SIDE is filled in at the operation's boundary, where the volumes
            // it was handed at start are still known (`transfer_sides.rs`).
            OsErrorClass::NoDevice | OsErrorClass::DeviceNotConfigured => {
                return WriteOperationError::DeviceDisconnected { path, side: None };
            }
            // Windows' sharing and lock violations: another app holds the file open, the
            // fact an SMB share's `FileInUse` states. ❌ Never `Busy` (`EBUSY`).
            OsErrorClass::InUseByAnotherApp => return WriteOperationError::FileInUse { path },
            _ => {} // Fall through to ErrorKind classification
        }
    }

    match e.kind() {
        std::io::ErrorKind::NotFound => WriteOperationError::SourceNotFound { path },
        // The errno rides along (Rust folds `EACCES` and `EPERM` into one kind, and
        // they're opposite advice), and the probe asks the OS which folder actually
        // said no rather than letting the copy guess from the operation's shape.
        std::io::ErrorKind::PermissionDenied => {
            // `path` is the local call's own native path, displayed: the probe reads it back
            // natively.
            let refused_folder = super::validation::refusing_folder(cmdr_fs::native_text::os_path(&path));
            // No side: a `rename(2)` needs both parents, and its errno can't say which
            // one refused.
            WriteOperationError::permission_denied(path, e.to_string(), e.raw_os_error(), refused_folder, None)
        }
        std::io::ErrorKind::AlreadyExists => WriteOperationError::DestinationExists { path },
        _ => WriteOperationError::IoError {
            path,
            message: cmdr_fs::error_detail::ErrorDetail::from_io(e),
        },
    }
}

/// A write the destination refused, by a copy that moves the bytes itself and so knows which
/// side said no. What the answer names keeps its type, as in the native calls' table
/// ([`classify_copy_io_error`]): no room, no rights, a name it can't hold, read-only. `doing` words
/// the rest ("write to destination").
pub(crate) fn classify_refused_write(e: &std::io::Error, path: String, doing: &str) -> WriteOperationError {
    let named = matches!(
        OsErrorClass::of_io_at(e, &path),
        Some(
            OsErrorClass::NoSpace
                | OsErrorClass::QuotaExceeded
                | OsErrorClass::ReadOnlyFilesystem
                | OsErrorClass::NameTooLong
        )
    );
    if named || e.kind() == std::io::ErrorKind::PermissionDenied {
        return classify_io_error(e, path);
    }
    let message = format!("Failed to {doing}: {e}").into();
    WriteOperationError::WriteError { path, message }
}

/// A source such a copy couldn't open. ❗ One without read rights, or gone, is that one item's own, and an
/// operation that carries on past those (`carry_on.rs`) can tell only by the type.
pub(crate) fn classify_unopened_source(e: &std::io::Error, path: String, doing: &str) -> WriteOperationError {
    match e.kind() {
        std::io::ErrorKind::NotFound => WriteOperationError::SourceNotFound { path },
        std::io::ErrorKind::PermissionDenied => WriteOperationError::permission_denied(
            path,
            e.to_string(),
            e.raw_os_error(),
            None,
            Some(PermissionSide::Source),
        ),
        _ => {
            let message = format!("Failed to {doing}: {e}").into();
            WriteOperationError::ReadError { path, message }
        }
    }
}

/// Classifies a refusal to create the symlink at `link`.
///
/// Only an answer that can mean nothing else is
/// [`LinksNotSupported`](WriteOperationError::LinksNotSupported): `ENOTSUP` /
/// `EOPNOTSUPP` and `ENOSYS` (the file system has no link operation), and
/// Windows' link creation answering `ErrorKind::Unsupported`. ❗ `EPERM` is one only
/// when the mount under the link is Linux's exFAT or FAT, which answer it: so does an
/// immutable (`uchg`, `chattr +i`) folder on every file system, and telling that
/// person their drive can't hold links would be wrong. macOS's own FAT32, exFAT,
/// and HFS+ make links fine, and its immutable APFS folder answers `EPERM`
/// (verified on macOS 27.0.1, `symlink(2)` on `hdiutil` images and a `chflags
/// uchg` folder, 2026-11-19). Either way the link was staged, so the file it
/// would have replaced survives.
///
/// Windows' `ERROR_PRIVILEGE_NOT_HELD` (a symlink without Developer Mode or an
/// elevated Cmdr) is [`LinksNeedDeveloperMode`](WriteOperationError::LinksNeedDeveloperMode):
/// the drive holds links fine, and the person can allow Cmdr to make them (#1376).
/// Whether a volume's refusal carries Windows' "no privilege to make links"
/// (`ERROR_PRIVILEGE_NOT_HELD`, `LocalWindowsVolume::create_symlink`), by its code,
/// ❌ never its text. Always `false` off Windows.
pub(crate) fn volume_link_needs_privilege(e: &cmdr_fs::volume::VolumeError) -> bool {
    e.raw_os_error()
        .is_some_and(|code| crate::local_disk::platform::link_needs_privilege(&std::io::Error::from_raw_os_error(code)))
}

pub(super) fn classify_link_creation_error(e: &std::io::Error, link: &Path) -> WriteOperationError {
    if crate::local_disk::platform::link_needs_privilege(e) {
        return WriteOperationError::LinksNeedDeveloperMode {
            path: crate::wire_paths::engine_text(link),
        };
    }
    let holds_no_links = e.kind() == std::io::ErrorKind::Unsupported
        || matches!(
            OsErrorClass::of_io(e),
            Some(OsErrorClass::Unsupported | OsErrorClass::OperationNotSupported | OsErrorClass::NotImplemented)
        )
        || crate::local_disk::platform::link_refused_by_a_fat_driver(e, link);
    if holds_no_links {
        WriteOperationError::LinksNotSupported {
            path: crate::wire_paths::engine_text(link),
        }
    } else {
        classify_io_error(e, crate::wire_paths::engine_text(link))
    }
}

/// Classifies a failure from a native copy call (`copyfile`, `copy_file_range`,
/// `CopyFileExW`), which touches both ends, so the OS error also decides which path
/// the error names.
///
/// A refusal of the WRITE names the destination (read-only, full, a name it can't
/// hold, no permission, occupied); a missing source, a dropped link, or anything
/// unclassified names the source the user copied from. ❌ Don't give a platform
/// its own copy of this table: the macOS one drifted and sent `EROFS` to the user
/// as a generic failure.
#[cfg(any(unix, windows))]
pub(super) fn classify_copy_io_error(err: &std::io::Error, source: &Path, destination: &Path) -> WriteOperationError {
    let refused_by_destination = matches!(
        err.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AlreadyExists
    ) || matches!(
        OsErrorClass::of_io(err),
        Some(
            OsErrorClass::ReadOnlyFilesystem
                | OsErrorClass::NoSpace
                | OsErrorClass::QuotaExceeded
                | OsErrorClass::NameTooLong
        )
    );
    let path = if refused_by_destination { destination } else { source };
    classify_io_error(err, crate::wire_paths::engine_text(path))
}

/// Extension trait for converting `io::Result` to `Result<T, WriteOperationError>` with path
/// context.
pub(super) trait IoResultExt<T> {
    fn with_path(self, path: &Path) -> Result<T, WriteOperationError>;
}

impl<T> IoResultExt<T> for std::io::Result<T> {
    fn with_path(self, path: &Path) -> Result<T, WriteOperationError> {
        self.map_err(|e| classify_io_error(&e, crate::wire_paths::engine_text(path)))
    }
}

impl From<std::io::Error> for WriteOperationError {
    fn from(err: std::io::Error) -> Self {
        classify_io_error(&err, String::new())
    }
}

pub(super) use crate::local_disk::is_locked_item;

impl WriteOperationError {
    /// A `rename(2)` of `source` refused with no side named, answered for the one
    /// case the errno can't say but the item can: `source` is itself locked, so it's
    /// the source that refused, and the dialog gives the "uncheck Locked" advice
    /// instead of "no permission to move files here". Any other error passes through
    /// untouched.
    pub(crate) fn sided_by_locked_source(self, source: &Path) -> Self {
        match self {
            Self::PermissionDenied {
                path,
                message,
                errno,
                refused_folder,
                side: None,
                ..
            } if is_locked_item(source) => {
                Self::permission_denied(path, message, errno, refused_folder, Some(PermissionSide::Source))
            }
            other => other,
        }
    }
}

impl WriteOperationError {
    /// Whether something may have changed that no item's ending says: a drive that left took the answer to
    /// the last call with it, or the failure itself names what is under another name or in both places.
    pub(crate) fn may_leave_a_change_untold(&self) -> bool {
        matches!(
            self,
            Self::ConnectionInterrupted { .. }
                | Self::ServerConnectionLost { .. }
                | Self::DirectConnectionOff { .. }
                | Self::DeviceDisconnected { .. }
                | Self::WriteNotConfirmed { .. }
                | Self::MoveNotConfirmed { .. }
                | Self::NewDataKeptAt { .. }
                | Self::OriginalsKeptAside { .. }
                | Self::SourceNotRemoved { .. }
                | Self::NewFilesKept { .. }
        )
    }

    /// Whether this outcome is expected, recoverable control flow rather than a
    /// genuine failure.
    ///
    /// Callers log expected-recoverable outcomes at `warn`, not `error`, so they
    /// stay below the error-reporter's auto-report threshold (error level IS that
    /// threshold — see the app's `error_reporter/CLAUDE.md`). Without this an
    /// encrypted-archive extract would queue a false-positive auto error report on
    /// every password prompt and every wrong attempt.
    ///
    /// `ArchiveNeedsPassword` is the sole case today: extracting from an encrypted
    /// archive raises it purely to prompt the user for a password and retry.
    pub(crate) fn is_expected_recoverable(&self) -> bool {
        matches!(self, WriteOperationError::ArchiveNeedsPassword { .. })
    }

    /// Whether this failure is an expected refusal from the world, which the error
    /// dialog explains with a way forward, rather than something that may be our
    /// own defect.
    ///
    /// Callers log it at `warn` and raise no error report, for the same reason as
    /// [`is_expected_recoverable`](Self::is_expected_recoverable): an error log
    /// counts toward an auto-sent report, so a refusal the person's environment
    /// caused would send one about it (cmdr-reports#99: a permission refusal;
    /// cmdr-reports#111: a file open elsewhere on a share). A wrapper that carries
    /// the reason it stopped answers for its cause.
    ///
    /// The ONE rule, shared with the frontend's `logLevelFor`
    /// (`transfer-error-log-level.ts`, which rides the dialog's `serious` category):
    /// both are pinned to `write_error_log_levels.json`, a sample of every variant
    /// and its level, so they can't drift. Exhaustive on purpose: a new variant
    /// doesn't compile here until someone picks its side.
    pub(crate) fn is_expected_refusal(&self) -> bool {
        match self {
            // What may be ours to fix: an unclassified I/O failure, a read or write the
            // device couldn't do, a link loop the walker should have caught.
            Self::ReadError { .. }
            | Self::SourceDamaged { .. }
            | Self::WriteError { .. }
            | Self::IoError { .. }
            | Self::SymlinkLoop { .. } => false,
            Self::OriginalsKeptAside { cause, .. }
            | Self::SourceNotRemoved { cause, .. }
            | Self::FolderStayed {
                holds_items: false, cause, ..
            }
            | Self::NewFilesKept { cause, .. } => cause.is_expected_refusal(),
            Self::FolderStayed { holds_items: true, .. } | Self::SourceNotFound { .. }
            | Self::SourceAlreadyAtDestination { .. }
            | Self::DestinationNotFound { .. }
            | Self::DestinationNotAFolder { .. }
            | Self::SourceNotConnected { .. }
            | Self::DestinationNotConnected { .. }
            | Self::SourceNoLongerConnected { .. }
            | Self::DestinationExists { .. }
            | Self::PermissionDenied { .. }
            | Self::InsufficientSpace { .. }
            | Self::DestinationFull { .. }
            | Self::DestinationInsideSource { .. }
            | Self::LandsOnItsOwnArchive { .. }
            | Self::DuplicateSourceNames { .. }
            | Self::SharesItsName { .. }
            | Self::ItemOutOfReach { .. }
            | Self::NameOutOfReach { .. }
            | Self::NamedLeavesRefused { .. }
            | Self::SourcesSpanVolumes { .. }
            | Self::MountedVolumeInside { .. }
            | Self::FoldersMayBeLinks { .. }
            | Self::LinkLeadsBack { .. }
            | Self::LinkOnMount { .. }
            | Self::LinkActsOnTarget { .. }
            | Self::HomeFolder { .. }
            | Self::FoldersNotWritable { .. }
            | Self::ArchiveEntryNameRefused { .. }
            | Self::ArchiveEntryNamesCollide { .. }
            | Self::ArchiveTooBigToOpen { .. }
            | Self::ArchiveDuplicateEntryName { .. }
            | Self::ArchiveAccessWouldChange { .. }
            | Self::ArchiveEncryptedEntry { .. }
            | Self::ArchiveEntryUnderFile { .. }
            | Self::ArchiveEntryNotFound { .. }
            | Self::ArchiveChangedMeanwhile { .. }
            | Self::Cancelled { .. }
            | Self::DeviceDisconnected { .. }
            | Self::MoveNotConfirmed { .. }
            | Self::ReadOnlyDevice { .. }
            | Self::DestinationNotWritable { .. }
            | Self::AttributesUnavailable { .. }
            | Self::FileLocked { .. }
            | Self::TrashNotSupported { .. }
            | Self::ConnectionInterrupted { .. }
            // The device's own doing, after every byte arrived, like an interruption.
            | Self::WriteNotConfirmed { .. }
            | Self::LinkNeedsConsent { .. }
            | Self::ServerConnectionLost { .. }
            | Self::DirectConnectionOff { .. }
            | Self::ChangedWhileDisconnected { .. }
            | Self::ReplySignatureRefused { .. }
            | Self::SmbEncryptionRequired { .. }
            | Self::SmbNegotiationInvalid { .. }
            | Self::SmbEncryptionUnavailable { .. }
            | Self::NameTooLong { .. }
            | Self::InvalidName { .. }
            | Self::DeletePending { .. }
            | Self::FileInUse { .. }
            | Self::SourceInColdStorage { .. }
            | Self::FolderHoldsUnlistedItems { .. }
            | Self::NoOverwriteGuard { .. }
            | Self::CantTellIfSameFile { .. }
            | Self::SourceChanged { .. }
            | Self::FilesTooLargeForFilesystem { .. }
            | Self::ArchiveNeedsPassword { .. }
            | Self::ArchiveMissingPart { .. }
            | Self::ArchiveEntryDamaged { .. }
            | Self::DiskImage { .. }
            | Self::ArchiveTooLarge { .. }
            | Self::NestedArchiveTooLarge { .. }
            | Self::NoRoomOnThisComputer { .. }
            | Self::NewDataKeptAt { .. }
            | Self::LandingNotRecorded { .. }
            | Self::LinksNotSupported { .. }
            | Self::LinksNeedDeveloperMode { .. }
            | Self::HoldsProtected { .. }
            | Self::LandsProtected { .. }
            | Self::TrashRefused { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full disk and a spent quota have one fix, room, and nothing was measured:
    /// neither may read as a generic failure, nor as "needs 0 bytes".
    #[cfg(unix)]
    #[test]
    fn a_full_disk_and_a_spent_quota_are_a_full_destination() {
        for errno in [libc::ENOSPC, libc::EDQUOT] {
            let err = classify_io_error(
                &std::io::Error::from_raw_os_error(errno),
                "/Volumes/Stick/a".to_string(),
            );
            assert!(
                matches!(&err, WriteOperationError::DestinationFull { path } if path == "/Volumes/Stick/a"),
                "errno {errno}: got {err:?}"
            );
        }
    }

    /// The copy that moves the bytes itself (to another drive, or a share) says so too, and
    /// any other refusal of it stays the plain one.
    #[cfg(unix)]
    #[test]
    fn a_refused_write_names_a_full_destination() {
        let refused = |errno| {
            let e = std::io::Error::from_raw_os_error(errno);
            classify_refused_write(&e, "/Volumes/Stick/a".to_string(), "write to destination")
        };
        for errno in [libc::ENOSPC, libc::EDQUOT] {
            let err = refused(errno);
            assert!(
                matches!(&err, WriteOperationError::DestinationFull { path } if path == "/Volumes/Stick/a"),
                "errno {errno}: got {err:?}"
            );
        }
        let err = refused(libc::EACCES);
        assert!(
            matches!(&err, WriteOperationError::PermissionDenied { .. }),
            "got {err:?}"
        );
        let err = refused(libc::EIO);
        assert!(matches!(&err, WriteOperationError::WriteError { .. }), "got {err:?}");
    }

    /// Every errno the transfer engine waits out as a dropped link reads as one
    /// here too: the two used to keep separate lists, and this one lacked
    /// `ECONNRESET` (plus `EPIPE` and `ECONNABORTED`, which neither had).
    #[cfg(unix)]
    #[test]
    fn a_dropped_link_is_an_interrupted_connection() {
        for errno in [
            libc::ECONNRESET,
            libc::EPIPE,
            libc::ECONNABORTED,
            libc::ENOTCONN,
            libc::ENETDOWN,
            libc::ENETUNREACH,
            libc::EHOSTUNREACH,
            libc::ETIMEDOUT,
        ] {
            let err = classify_io_error(
                &std::io::Error::from_raw_os_error(errno),
                "/Volumes/testshare/a".to_string(),
            );
            assert!(
                matches!(&err, WriteOperationError::ConnectionInterrupted { path } if path == "/Volumes/testshare/a"),
                "errno {errno}: got {err:?}"
            );
        }
    }

    #[test]
    fn archive_needs_password_is_expected_recoverable() {
        // Both the fresh prompt and the wrong-attempt re-prompt are recoverable.
        for wrong_attempt in [false, true] {
            let err = WriteOperationError::ArchiveNeedsPassword {
                path: "/secret.zip".to_string(),
                container: cmdr_fs::volume::LockedContainer::Archive,
                wrong_attempt,
            };
            assert!(
                err.is_expected_recoverable(),
                "needs-password must stay below the auto-report threshold (wrong_attempt={wrong_attempt})"
            );
        }
    }

    /// ❗ A same-volume move of a Finder-locked file refuses with `EPERM` from
    /// `rename(2)`, whose errno can't say which side refused; the item's own lock
    /// flag can, and it's the source. Without it the dialog said "You don't have
    /// permission to move files here" (QA round 2, M5).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_rename_refused_over_a_locked_source_names_the_source() {
        let dir = tempfile::tempdir().expect("temp dir");
        let locked = dir.path().join("locked.txt");
        std::fs::write(&locked, "hi").expect("write");
        let chflags = |flags: &str| {
            let done = std::process::Command::new("chflags").arg(flags).arg(&locked).status();
            assert!(done.is_ok_and(|status| status.success()), "chflags {flags}");
        };
        chflags("uchg");
        let refused = std::fs::rename(&locked, dir.path().join("moved.txt")).expect_err("a locked file won't rename");
        let error = classify_io_error(&refused, locked.display().to_string()).sided_by_locked_source(&locked);
        chflags("nouchg");

        assert!(
            matches!(
                error,
                WriteOperationError::PermissionDenied {
                    side: Some(PermissionSide::Source),
                    ..
                }
            ),
            "got {error:?}"
        );
    }

    /// cmdr-reports#111: a file open elsewhere on a share refused three copies, and
    /// each logged at error, which crossed the auto-send threshold. The refusal is
    /// the world's doing and the dialog says what to do, so it logs at warn, on
    /// its own and as the cause a wrapper carries.
    #[test]
    fn a_file_in_use_is_an_expected_refusal() {
        let in_use = || WriteOperationError::FileInUse {
            path: "/Volumes/share/report.pdf".to_string(),
        };
        assert!(in_use().is_expected_refusal());
        let not_removed = WriteOperationError::SourceNotRemoved {
            path: "/Volumes/share/report.pdf".to_string(),
            landed_at: "/Users/me/report.pdf".to_string(),
            cause: Box::new(in_use()),
        };
        assert!(not_removed.is_expected_refusal());
    }

    /// A file system with no link operation answers `symlink(2)` with `ENOTSUP`,
    /// `EOPNOTSUPP`, or `ENOSYS`, and Windows' link creation with
    /// `ERROR_INVALID_FUNCTION` (FAT, exFAT) or `ERROR_NOT_SUPPORTED`: the typed
    /// refusal. `EPERM` (an immutable folder as readily as Linux's
    /// exFAT) and `EACCES` stay permission refusals.
    #[test]
    fn a_link_the_file_system_cant_hold_is_links_not_supported() {
        let link = Path::new("/Volumes/USB/note.txt");
        #[cfg(unix)]
        let errnos = vec![libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS];
        #[cfg(windows)]
        let errnos = vec![1, 50];
        let refusals = std::iter::once(std::io::Error::from(std::io::ErrorKind::Unsupported))
            .chain(errnos.into_iter().map(std::io::Error::from_raw_os_error));
        for e in refusals {
            let err = classify_link_creation_error(&e, link);
            assert!(
                matches!(&err, WriteOperationError::LinksNotSupported { path } if path == "/Volumes/USB/note.txt"),
                "{e:?}: got {err:?}"
            );
            assert!(err.is_expected_refusal(), "a drive's limit is the world's refusal");
        }
        #[cfg(unix)]
        for errno in [libc::EPERM, libc::EACCES] {
            let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(errno), link);
            assert!(
                matches!(err, WriteOperationError::PermissionDenied { .. }),
                "{errno}: got {err:?}"
            );
        }
    }

    /// A symlink without Developer Mode or an elevated Cmdr (`ERROR_PRIVILEGE_NOT_HELD`)
    /// is something the person can allow, ❌ never "this drive can't hold links": NTFS
    /// holds them fine (#1376).
    #[cfg(windows)]
    #[test]
    fn a_windows_link_without_the_privilege_needs_developer_mode() {
        let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(1314), Path::new("C:/x/link"));
        assert!(
            matches!(&err, WriteOperationError::LinksNeedDeveloperMode { path } if path == "C:/x/link"),
            "got {err:?}"
        );
        assert!(err.is_expected_refusal());
    }

    /// No POSIX errno reads as a missing privilege: `EPERM` keeps its meaning.
    #[cfg(unix)]
    #[test]
    fn no_posix_errno_reads_as_a_missing_link_privilege() {
        let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(libc::EPERM), Path::new("/x/link"));
        assert!(
            !matches!(err, WriteOperationError::LinksNeedDeveloperMode { .. }),
            "got {err:?}"
        );
    }

    /// A local file another app holds open (Windows' `ERROR_SHARING_VIOLATION` and
    /// `ERROR_LOCK_VIOLATION`) is the refusal an SMB share's sharing violation is. No
    /// Unix code means this, so the cell runs only there.
    #[cfg(windows)]
    #[test]
    fn a_windows_sharing_violation_is_a_file_in_use() {
        for code in [32, 33] {
            let err = classify_io_error(&std::io::Error::from_raw_os_error(code), "C:\\a.pdf".to_string());
            assert!(
                matches!(err, WriteOperationError::FileInUse { .. }),
                "{code}: got {err:?}"
            );
        }
    }

    /// The ONE rule, shared with the frontend's `logLevelFor` through
    /// `write_error_log_levels.json`: a sample of every variant and the level it earns. An
    /// expected refusal logged at error auto-sends a report about the person's environment
    /// (cmdr-reports#99, #110: a permission refusal and a file open elsewhere on a share).
    #[test]
    fn every_variant_logs_at_the_level_the_frontend_gives_it() {
        #[derive(serde::Deserialize)]
        struct Case {
            level: String,
            error: WriteOperationError,
        }
        #[derive(serde::Deserialize)]
        struct Fixture {
            cases: Vec<Case>,
        }
        let fixture: Fixture =
            serde_json::from_str(include_str!("write_error_log_levels.json")).expect("the shared cases parse");
        assert!(fixture.cases.len() > 50, "the shared cases cover every variant");
        for case in fixture.cases {
            let warn = match case.level.as_str() {
                "warn" => true,
                "error" => false,
                other => panic!("unknown level {other:?}"),
            };
            assert_eq!(
                case.error.is_expected_refusal(),
                warn,
                "{:?} should log at {}",
                case.error,
                case.level
            );
        }
    }

    #[test]
    fn genuine_failures_are_not_expected_refusals() {
        let failures = [
            WriteOperationError::IoError {
                path: "/x".to_string(),
                message: "boom".into(),
            },
            WriteOperationError::SourceNotRemoved {
                path: "/x".to_string(),
                landed_at: "/y".to_string(),
                cause: Box::new(WriteOperationError::IoError {
                    path: "/x".to_string(),
                    message: "boom".into(),
                }),
            },
        ];
        for err in failures {
            assert!(!err.is_expected_refusal(), "must still log at error: {err:?}");
        }
    }

    #[test]
    fn genuine_failures_are_not_expected_recoverable() {
        let failures = [
            WriteOperationError::IoError {
                path: "/x".to_string(),
                message: "boom".into(),
            },
            WriteOperationError::SourceNotFound { path: "/x".to_string() },
            WriteOperationError::permission_denied("/x".to_string(), "denied".to_string(), None, None, None),
        ];
        for err in failures {
            assert!(
                !err.is_expected_recoverable(),
                "genuine failure must still log at error and auto-report: {err:?}"
            );
        }
    }

    /// What one errno's write failure becomes, and which end the native copy names.
    #[cfg(unix)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Outcome {
        PermissionDenied(crate::types::PermissionRefusal),
        SourceNotFound,
        DestinationExists,
        DeviceDisconnected,
        DestinationFull,
        ReadOnlyDevice,
        NameTooLong,
        ConnectionInterrupted,
        IoError,
    }

    /// The outcome, and the path the error names.
    #[cfg(unix)]
    fn outcome_of(err: &WriteOperationError) -> (Outcome, &str) {
        match err {
            WriteOperationError::PermissionDenied { refusal, path, .. } => (Outcome::PermissionDenied(*refusal), path),
            WriteOperationError::SourceNotFound { path } => (Outcome::SourceNotFound, path),
            WriteOperationError::DestinationExists { path } => (Outcome::DestinationExists, path),
            WriteOperationError::DeviceDisconnected { path, side: None } => (Outcome::DeviceDisconnected, path),
            WriteOperationError::DestinationFull { path } => (Outcome::DestinationFull, path),
            WriteOperationError::ReadOnlyDevice {
                path,
                side: ReadOnlySide::Destination,
                device_name: None,
            } => (Outcome::ReadOnlyDevice, path),
            WriteOperationError::NameTooLong { path } => (Outcome::NameTooLong, path),
            WriteOperationError::ConnectionInterrupted { path } => (Outcome::ConnectionInterrupted, path),
            WriteOperationError::IoError { path, .. } => (Outcome::IoError, path),
            other => panic!("an outcome the table doesn't know: {other:?}"),
        }
    }

    /// The characterization table, every errno: what a local write failure becomes,
    /// and whether a native copy's failure names the destination. Each named errno
    /// is listed; every other one is a generic failure naming the source.
    #[cfg(unix)]
    #[test]
    fn every_errno_keeps_its_write_outcome_and_its_side() {
        use crate::types::PermissionRefusal::{FolderPermissions, SystemProtected};

        let named = [
            (libc::EPERM, Outcome::PermissionDenied(SystemProtected), true),
            (libc::EACCES, Outcome::PermissionDenied(FolderPermissions), true),
            (libc::ENOENT, Outcome::SourceNotFound, false),
            (libc::EEXIST, Outcome::DestinationExists, true),
            (libc::ENXIO, Outcome::DeviceDisconnected, false),
            (libc::ENODEV, Outcome::DeviceDisconnected, false),
            (libc::ENOSPC, Outcome::DestinationFull, true),
            (libc::EDQUOT, Outcome::DestinationFull, true),
            (libc::EROFS, Outcome::ReadOnlyDevice, true),
            (libc::ENAMETOOLONG, Outcome::NameTooLong, true),
            (libc::EPIPE, Outcome::ConnectionInterrupted, false),
            (libc::ECONNRESET, Outcome::ConnectionInterrupted, false),
            (libc::ECONNABORTED, Outcome::ConnectionInterrupted, false),
            (libc::ENOTCONN, Outcome::ConnectionInterrupted, false),
            (libc::ETIMEDOUT, Outcome::ConnectionInterrupted, false),
            (libc::ENETDOWN, Outcome::ConnectionInterrupted, false),
            (libc::ENETUNREACH, Outcome::ConnectionInterrupted, false),
            (libc::EHOSTUNREACH, Outcome::ConnectionInterrupted, false),
        ];
        let (source, destination) = (Path::new("/src/a"), Path::new("/dst/a"));
        for code in 0..=4096 {
            let (outcome, names_destination) = named
                .iter()
                .find(|(errno, ..)| *errno == code)
                .map_or((Outcome::IoError, false), |&(_, outcome, side)| (outcome, side));
            let err = std::io::Error::from_raw_os_error(code);
            let classified = classify_io_error(&err, "/p".to_string());
            assert_eq!(outcome_of(&classified), (outcome, "/p"), "errno {code}");
            let copied = classify_copy_io_error(&err, source, destination);
            let expected = if names_destination { destination } else { source };
            let expected = expected.display().to_string();
            assert_eq!(outcome_of(&copied), (outcome, expected.as_str()), "errno {code}");
        }
    }

    /// A refusal's advice, every errno: only `EACCES` and `EPERM` say who refused.
    #[cfg(unix)]
    #[test]
    fn every_errno_keeps_its_permission_advice() {
        use crate::types::PermissionRefusal;

        for code in 0..=4096 {
            let expected = match code {
                libc::EACCES => PermissionRefusal::FolderPermissions,
                libc::EPERM => PermissionRefusal::SystemProtected,
                _ => PermissionRefusal::Unclassified,
            };
            assert_eq!(PermissionRefusal::from_errno(Some(code)), expected, "errno {code}");
        }
        assert_eq!(PermissionRefusal::from_errno(None), PermissionRefusal::Unclassified);
    }
}
