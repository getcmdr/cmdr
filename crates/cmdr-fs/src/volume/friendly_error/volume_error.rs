//! `VolumeError → ListingError`.
//!
//! Most variants delegate to the canonical `kinds::*` constructors so the typed
//! `reason` is the same regardless of which layer the error originated in. A few
//! variants are unique to this layer:
//! - `IoError { raw_os_error: Some(_) }` dispatches to `errno::listing_error_from_class` for
//!   per-class reasons
//! - `FriendlyGit(_)` carries a typed `FriendlyGitErrorKind` from the git module, which rides as
//!   the `Git` reason so the FE renders git copy from its parallel git factory

use std::path::{Path, PathBuf};

use crate::app_path::AppPath;
use crate::os_error::OsErrorClass;
use crate::tcc_paths::{self, NetworkFilesystem};

use super::errno::listing_error_from_class;
use super::{ErrorCategory, ListingError, ListingErrorReason, NfsMountSource, kinds};
use crate::volume::git_error::FriendlyGitErrorKind;
use crate::volume::{DiskImageFault, LockedContainer};
use crate::volume::{RemoteRefuser, VolumeError};

/// Maps each git kind to the closest `ErrorCategory` so `ErrorPane` picks the
/// right icon and severity color.
///
/// A free function here, ❌ never an inherent method on `FriendlyGitErrorKind`:
/// the module graph attributes an impl's methods to the type's module, so it
/// would draw `git_error → friendly_error` and re-weld the two.
pub(super) fn git_category(kind: FriendlyGitErrorKind) -> ErrorCategory {
    match kind {
        // The user can act on these (clone differently, fetch).
        FriendlyGitErrorKind::NotARepo
        | FriendlyGitErrorKind::BareRepo
        | FriendlyGitErrorKind::BlobTooLarge
        | FriendlyGitErrorKind::ShallowBoundary
        // Reconnecting the drive is the fix.
        | FriendlyGitErrorKind::VolumeGone => ErrorCategory::NeedsAction,
        // On-disk damage: serious, retry won't help.
        FriendlyGitErrorKind::CorruptRepo | FriendlyGitErrorKind::MissingObject => ErrorCategory::Serious,
    }
}

/// Converts a `VolumeError` into a typed, word-free `ListingError`.
///
/// For an `IoError` carrying an OS code, matches on that code's `OsErrorClass`.
/// For typed `VolumeError` variants, delegates to the shared `kinds::*` constructors.
///
/// Git failures arrive as `VolumeError::FriendlyGit(FriendlyGitError)` from the
/// git portal's volume; the `FriendlyGit` arm is matched FIRST (the
/// Layer-0 pass-through), before any errno mapping, so git copy isn't clobbered
/// by the generic I/O fallback. The carried kind rides as the `Git` reason and
/// the FE renders the git-specific copy.
/// The "this archive can't be read" listing error, produced at the listing seam
/// when a `.zip` browse fails on a damaged/encrypted/unsupported or mislabeled
/// archive (the `ArchiveVolume` collapses those to `NotSupported`/`IoError`, so
/// they're detected from the path + error kind, not a dedicated `VolumeError`).
/// `Serious` (corrupted data), no retry, no action button.
pub fn archive_unreadable_listing_error() -> ListingError {
    ListingError {
        category: ErrorCategory::Serious,
        reason: ListingErrorReason::ArchiveUnreadable,
        provider: None,
        action_kind: None,
        retry_hint: false,
        raw_detail: "archive unreadable".to_string(),
    }
}

/// The "this needs a password to browse" listing error, produced when a locked
/// container (a HEADER-encrypted archive's metadata, a restic repo) can't be
/// read without the password (`VolumeError::NeedsPassword` on the LISTING path).
/// The FE renders the password prompt over a fallback pane worded by
/// `container`; `wrong_attempt` picks the retry copy. Not `Serious`/no-retry like
/// `archive_unreadable`: supplying the password and re-navigating recovers it.
pub fn archive_needs_password_listing_error(container: LockedContainer, wrong_attempt: bool) -> ListingError {
    ListingError {
        category: ErrorCategory::NeedsAction,
        reason: ListingErrorReason::ArchiveNeedsPassword {
            container,
            wrong_attempt,
        },
        provider: None,
        action_kind: None,
        retry_hint: false,
        raw_detail: "archive needs a password".to_string(),
    }
}

/// One errno, several unrelated fixes, so the branches have to be narrow.
///
/// A path whose own scheme names its backend (`refuser_of_path`) never touches TCC or
/// a mount: a phone, a connected server, or an S3 account said no, and macOS has no
/// part in it. The rest is a native path, split by [`local_denial_listing_error`].
///
/// `native` crosses the path to the OS only once the text-only remote split
/// ruled out a phone, server, or object store: the TCC and mount probes are
/// local questions. `None` (an app path with no native spelling) is ordinary
/// filesystem permissions.
fn permission_denied_listing_error(
    path_display: &str,
    raw: String,
    raw_os_error: Option<i32>,
    native: &dyn Fn() -> Option<PathBuf>,
) -> ListingError {
    match crate::volume::refuser_of_path(path_display) {
        Some(RemoteRefuser::Phone) => kinds::phone_refused(raw),
        Some(RemoteRefuser::Server) => kinds::server_refused(raw),
        Some(RemoteRefuser::ObjectStore) => kinds::object_store_refused(path_display, raw),
        None => match native() {
            Some(path) => {
                let share = tcc_paths::network_share_of(&path);
                local_denial_listing_error(
                    path_display,
                    raw,
                    LocalDenial {
                        class: raw_os_error.map(OsErrorClass::of_code),
                        share: share.as_ref().map(|share| share.filesystem),
                        nfs_source: share
                            .as_ref()
                            .filter(|share| share.filesystem == NetworkFilesystem::Nfs)
                            .and_then(|share| NfsMountSource::from_mounted_from(&share.mounted_from)),
                        share_root_refuses: &|| {
                            share
                                .as_ref()
                                .is_some_and(|share| share.root == path || tcc_paths::read_is_denied(&share.root))
                        },
                        tcc_plausible: &|| tcc_paths::tcc_denial_is_plausible(&path),
                    },
                )
            }
            None => kinds::permission_denied(path_display, raw),
        },
    }
}

/// What a permission denial on a native path has to go on: the errno's class, the
/// mounted network share the path sits on (from the mount table, never the server),
/// and two lazy probes, so a test can fake a share and a server refusing it.
pub(super) struct LocalDenial<'a> {
    /// The errno's class, when the denial carried one.
    pub(super) class: Option<OsErrorClass>,
    /// The filesystem of the network share the path is on, if any.
    pub(super) share: Option<NetworkFilesystem>,
    /// Where an NFS share was mounted from (its server and export), from the mount table.
    pub(super) nfs_source: Option<NfsMountSource>,
    /// Whether the share's root refuses too (the path IS the root, or reading it is denied).
    pub(super) share_root_refuses: &'a dyn Fn() -> bool,
    /// Whether a shut macOS TCC gate covers the path (`tcc_paths::tcc_denial_is_plausible`).
    pub(super) tcc_plausible: &'a dyn Fn() -> bool,
}

/// Who refused a native path, in order:
///
/// - **An NFS share whose root refuses too** is the server turning this Mac away:
///   `NfsMountRefused`, whatever the errno. A `secure` export (QNAP, Synology, and
///   TrueNAS write it by default) answers an unprivileged port with `NFS3ERR_PERM`,
///   which reaches us as `EPERM`, the very errno TCC uses, so the errno can't decide it.
///   ❌ Don't ask `tcc_plausible` first: it reads the same share root, which the refusing
///   server refuses too, so it says "shut" for both causes (`DETAILS.md` § The
///   permission-denied split).
/// - **An NFS share whose root opens** refuses only this folder: `RemotePermissionDenied`.
/// - **`EACCES` on any mounted share** is the server's too: TCC answers `EPERM` only
///   (verified in `cmdr-index`'s `scanner/refusal.rs`).
/// - Otherwise TCC explains it only when its gate is shut; then a mounted share's
///   server refused it, and anything else is ordinary filesystem permissions.
pub(super) fn local_denial_listing_error(path_display: &str, raw: String, facts: LocalDenial<'_>) -> ListingError {
    match facts.share {
        Some(NetworkFilesystem::Nfs) if (facts.share_root_refuses)() => {
            kinds::nfs_mount_refused(path_display, facts.nfs_source, raw)
        }
        Some(NetworkFilesystem::Nfs) => kinds::remote_permission_denied(path_display, raw),
        Some(_) if facts.class == Some(OsErrorClass::AccessDenied) => {
            kinds::remote_permission_denied(path_display, raw)
        }
        _ if (facts.tcc_plausible)() => kinds::tcc_restricted(path_display, raw),
        Some(_) => kinds::remote_permission_denied(path_display, raw),
        None => kinds::permission_denied(path_display, raw),
    }
}

/// The entry point: classifies any [`VolumeError`] into a typed
/// [`ListingError`], dispatching to the errno table when the variant is a raw
/// `IoError` carrying one.
///
/// The git pass-through matches FIRST and is never provider-enriched, so a git
/// failure keeps its own kind instead of being swallowed by the generic I/O
/// fallback.
pub fn listing_error_from_volume_error(err: &VolumeError, path: &Path) -> ListingError {
    classify(err, path.display().to_string(), &|| Some(path.to_path_buf()))
}

/// [`listing_error_from_volume_error`] for an app path: the reasons carry its
/// app text, and only the permission arm's local probes cross it to the OS
/// (`to_native`), after the remote split.
pub fn listing_error_at(err: &VolumeError, path: &AppPath) -> ListingError {
    classify(err, path.wire().into_owned(), &|| path.native_if_any())
}

fn classify(err: &VolumeError, path_display: String, native: &dyn Fn() -> Option<PathBuf>) -> ListingError {
    let raw = err.to_string();

    match err {
        VolumeError::FriendlyGit(git_err) => {
            let raw_detail = git_err.raw_detail();
            ListingError {
                category: git_category(git_err.kind),
                reason: ListingErrorReason::Git { kind: git_err.kind },
                provider: None,
                action_kind: None,
                retry_hint: matches!(git_category(git_err.kind), ErrorCategory::Transient),
                raw_detail,
            }
        }
        VolumeError::NotFound(_) => kinds::not_found(&path_display, raw),
        VolumeError::PermissionDenied { raw_os_error, .. } => {
            permission_denied_listing_error(&path_display, raw, *raw_os_error, native)
        }
        VolumeError::AlreadyExists(_) => kinds::already_exists(&path_display, raw),
        VolumeError::NotSupported => kinds::not_supported(raw),
        VolumeError::DeviceDisconnected(_) => kinds::device_disconnected(&path_display, raw),
        VolumeError::NotConnected(_) => kinds::not_connected(&path_display, raw),
        VolumeError::LinkTargetUnreachable(_) => kinds::link_target_unreachable(&path_display, raw),
        VolumeError::LinkNeedsConsent(sign_in) => {
            kinds::link_needs_consent(&path_display, &sign_in.server, &sign_in.target, raw)
        }
        VolumeError::ShareListRefused(refusal) => kinds::share_list_refused(refusal, raw),
        VolumeError::DeviceSessionReset(_) => kinds::device_reconnecting(&path_display, raw),
        VolumeError::ReadOnly(_) => kinds::read_only(raw),
        // Write-only, like the one beside it: a listing never passes through the disk.
        VolumeError::StorageFull { .. } | VolumeError::NoRoomOnThisComputer { .. } => kinds::storage_full(raw),
        VolumeError::ConnectionTimeout(_) | VolumeError::AnswerCutOff(_) => kinds::connection_timeout(raw),
        // Write-only (a WebDAV upload the server cut off mid-pause); a listing
        // never pauses. Read as the timeout it is.
        VolumeError::PauseOutlasted(_) => kinds::connection_timeout(raw),
        VolumeError::Cancelled(_) => kinds::cancelled(raw),
        VolumeError::InvalidName(_) => kinds::invalid_name(&path_display, raw),
        VolumeError::DeletePending(_) => kinds::delete_pending(&path_display, raw),
        // The fact `EBUSY` states, already typed: another handle holds it
        // exclusively until it closes, so it's the same reason and a Retry.
        VolumeError::FileInUse(_) => ListingError {
            category: ErrorCategory::Transient,
            reason: ListingErrorReason::ResourceBusy { path: path_display },
            provider: None,
            action_kind: None,
            retry_hint: true,
            raw_detail: raw,
        },
        VolumeError::AmbiguousName(_) => kinds::ambiguous_name(&path_display, raw),
        VolumeError::DuplicateName(_) => kinds::duplicate_name(&path_display, raw),
        VolumeError::ColdStorage(_) => kinds::cold_storage(&path_display, raw),
        // Write-only error (the MTP upload path's stale-handle signal); it never
        // reaches the listing pipeline. Mapped defensively to a not-found on the
        // path actually being listed (never a source path), so the match stays
        // exhaustive without inventing a listing reason for a write condition.
        VolumeError::StaleDestinationHandle(_) => kinds::not_found(&path_display, raw),
        // Copy-only too (a server-side copy's source changed under it); mapped
        // defensively to the generic serious I/O reason.
        VolumeError::SourceChanged(_) | VolumeError::SourceChangedCopyStays { .. } => {
            kinds::io_serious(&path_display, &raw, raw.clone())
        }
        // Upload-only (an MTP device that never answered `SendObject`); a listing
        // never writes. Mapped defensively to the generic serious I/O reason.
        VolumeError::WriteNotConfirmed(_) => kinds::io_serious(&path_display, &raw, raw.clone()),
        // Upload-only (a server that takes no upload of unknown length), and answered
        // by the transfer engine itself. Mapped defensively like the one above.
        VolumeError::LengthRequired(_) => kinds::io_serious(&path_display, &raw, raw.clone()),
        // Read-only too (a copy skips the item); a listing never reads bytes.
        VolumeError::NoContent(_) => kinds::not_supported(raw),
        // Delete-only (an S3 folder whose keys can't list); a listing never deletes.
        // Mapped defensively to the generic serious I/O reason.
        VolumeError::HoldsUnlistedItems(_) => kinds::io_serious(&path_display, &raw, raw.clone()),
        // Create-only; a listing never writes. Mapped defensively.
        VolumeError::NoOverwriteGuard(_) => kinds::not_supported(raw),
        // Write-only too; a listing changes nothing. Mapped defensively.
        VolumeError::LinkActsOnTarget(_) => kinds::not_supported(raw),
        // A refused reply: the generic serious reason until the notice work (#457) gives it its
        // own words. Never a retry hint: asking again over the same path invites the same answer.
        VolumeError::SignatureInvalid(_) => kinds::io_serious(&path_display, &raw, raw.clone()),
        VolumeError::EncryptionRequired(_) => kinds::smb_encryption_required(&path_display, raw),
        VolumeError::DirectConnectionOff(_) => kinds::smb_direct_connection_off(&path_display, raw),
        // Both come from building a session (a reconnect, or an extra scan or transfer session),
        // ❌ never a retry hint: the same server gives the same answer.
        VolumeError::NegotiationInvalid(_) => {
            kinds::smb_session_refused(ListingErrorReason::SmbNegotiationInvalid { path: path_display }, raw)
        }
        VolumeError::EncryptionUnavailable(_) => {
            kinds::smb_session_refused(ListingErrorReason::SmbEncryptionUnavailable { path: path_display }, raw)
        }
        VolumeError::IsADirectory(_) => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::IsADirectory { path: path_display },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        // The same fact `ENOTDIR` states, already typed: no second reason needed.
        VolumeError::NotADirectory(_) => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::NotAFolder { path: path_display },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        // A limit of what Cmdr browses: no retry or setting changes it.
        VolumeError::NestedArchive(_) => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::NestedArchive { path: path_display },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        // Too large for the room the host gives a nested archive: copying it
        // out is the fix, and a retry asks for the same room.
        VolumeError::NestedArchiveTooLarge { size, cap, .. } => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::NestedArchiveTooLarge {
                path: path_display,
                size: *size,
                cap: *cap,
            },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        // A part of a multi-part archive isn't there: bringing it back is the
        // fix, so the pane names it. A retry can only help once it's back.
        VolumeError::MissingArchivePart(part) => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::MissingArchivePart { part: part.clone() },
            provider: None,
            action_kind: None,
            retry_hint: true,
            raw_detail: raw,
        },
        // Bytes that don't decode: the archive-unreadable screen a broken browse
        // gets, with no retry, since reading again decodes the same bytes.
        VolumeError::ArchiveDamaged(_) => ListingError {
            raw_detail: raw,
            ..archive_unreadable_listing_error()
        },
        // The image says what it is, or isn't whole; macOS, or a fresh download, is the way on.
        VolumeError::DiskImage { fault, .. } => ListingError {
            category: match fault {
                DiskImageFault::Damaged => ErrorCategory::Serious,
                DiskImageFault::Encrypted | DiskImageFault::Unsupported => ErrorCategory::NeedsAction,
            },
            reason: ListingErrorReason::DiskImage { fault: *fault },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        // Past what Cmdr spends on one archive: another app may well open it.
        VolumeError::ArchiveTooLarge(_) => ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::ArchiveTooLarge,
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: raw,
        },
        VolumeError::IoError {
            raw_os_error: Some(errno),
            ..
        } => listing_error_from_class(OsErrorClass::of_code(*errno), *errno, &path_display, err),
        VolumeError::IoError {
            raw_os_error: None,
            message,
        } => kinds::io_serious(&path_display, &message.to_string(), raw),
        // A HEADER-encrypted archive (a `-mhe=on` 7z) or a locked restic repo
        // reaches the LISTING path with `NeedsPassword`, so even browsing needs
        // the password. Surface the dedicated reason the FE renders as a password
        // prompt, carrying which container asked (content-encrypted archives list
        // fine and prompt only on extract, via the write-op path's
        // `WriteOperationError::ArchiveNeedsPassword`).
        VolumeError::NeedsPassword {
            container,
            wrong_attempt,
        } => archive_needs_password_listing_error(*container, *wrong_attempt),
    }
}
