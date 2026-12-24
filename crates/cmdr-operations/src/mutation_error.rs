//! Why an instant mutation (rename, new folder, new file) didn't happen, as a
//! value rather than a sentence.
//!
//! ❌ **Nothing in this file is prose a user reads.** The frontend renders every
//! word from the typed variant, through the message catalog, in ten locales
//! (`src/lib/file-operations/mutation-error-messages.ts`). The `String` fields
//! are paths and technical detail for the log and the details disclosure. Same
//! split as `WriteOperationError` on the transfer path and `ListingError` on the
//! listing path; `docs/guides/error-handling.md` is the map.
//!
//! The volume's own refusals ride through [`MutationError::Volume`] carrying the
//! whole `VolumeError`, so a backend that grows a variant reaches the frontend
//! without a second vocabulary to keep in step.

use super::host::{self, UnregisteredVolume};
use super::types::{HomeFolderRelation, TrashRefusalKind};
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::log_error::{ErrorLogText, ErrorText, write_plain};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;
use serde::{Deserialize, Serialize};

/// A typed refusal from `rename_file`, `create_directory`, `create_file`, or
/// `check_rename_permission`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MutationError {
    /// The name was blank, or only whitespace.
    NameEmpty,
    /// The destination's filesystem doesn't take the name: a `/` or a null byte
    /// anywhere, or what its `NameRules` refuse (a reserved device name on a share,
    /// a `:` on an exFAT stick). Carries which rule, for the frontend to word.
    NameNotAllowed {
        /// Which rule the name breaks.
        reason: cmdr_fs::validation::ValidationError,
    },
    /// The item to rename isn't there any more.
    NotFound {
        /// The path that was asked for.
        path: String,
    },
    /// A volume's root has no parent to be renamed within.
    CantRenameVolumeRoot,
    /// The rename named the person's own home folder, or a folder that holds
    /// it, which would leave macOS looking for the account in the wrong place
    /// (`home_folder.rs`). Refused before anything changes.
    HomeFolder {
        /// The source as sent, tilde expanded.
        path: String,
        /// Whether it IS the home folder or holds it.
        relation: HomeFolderRelation,
    },
    /// The item is a link on a mounted share, and a rename there takes away what it leads to
    /// (`WriteOperationError::LinkOnMount`). Refused before anything changes.
    LinkOnMount {
        /// The link.
        path: String,
        /// The share, as its volume shows it.
        share: String,
        /// What keeps the direct connection from being used.
        why: crate::types::LinkDoubt,
    },
    /// The containing folder refuses writes, so the rename can't land.
    ParentNotWritable {
        /// The folder, so the message can name it.
        path: String,
    },
    /// macOS's user-immutable flag ("Locked" in Get Info) is set.
    FileLocked {
        /// The locked item.
        path: String,
    },
    /// System Integrity Protection owns this path; no permission grant unlocks it.
    SipProtected {
        /// The protected item.
        path: String,
    },
    /// The volume left the registry between the caller reading it and the write
    /// (an unmount race). ❗ Not the same as a disconnected device: there is no
    /// backend left to ask.
    VolumeGone {
        /// The id that no longer resolves.
        volume_id: String,
    },
    /// The path crosses into an archive that can't be opened for editing right now.
    ArchiveNotEditable,
    /// The archive format is browse-and-extract only (tar, 7z); only zip is writable.
    ArchiveReadOnly,
    /// Renaming can't lift an entry OUT of an archive; that's a move.
    RenameOutOfArchive,
    /// Renaming can't carry an entry from one archive into another; that's a move.
    RenameAcrossArchives,
    /// The archive-edit driver isn't wired up yet (no Tauri event sink), which
    /// only happens before the app finishes starting.
    ArchiveEditNotReady,
    /// The archive edit refused to start.
    ArchiveEditCouldntStart {
        /// Why the driver refused (its `WriteOperationError`, kept typed so a log line marks
        /// its paths), for the technical-details disclosure.
        detail: ErrorDetail,
    },
    /// Something already holds that name.
    AlreadyExists {
        /// The name the user asked for, which is what the message quotes.
        name: String,
    },
    /// The folder lists two items under the source's one name, and a lookup reaches one of them,
    /// whichever row was picked (`twin_names.rs`). Refused before anything changes.
    SharesItsName {
        /// The name both show.
        name: String,
    },
    /// The folder already holds an item under that name, stored in a form no lookup reaches from here
    /// (`twin_names.rs`). ❗ Not [`AlreadyExists`](Self::AlreadyExists): nothing here can replace or
    /// delete that item. Refused before anything changes.
    NameOutOfReach {
        /// The name that was asked for.
        name: String,
    },
    /// This volume has no Trash to move anything into (a network mount, a FAT
    /// stick). Permanent delete is the only way through.
    TrashNotSupported,
    /// The OS refused the move to the Trash.
    TrashRefused {
        /// Why, classified from the `NSError` domain and code at the boundary. It
        /// decides whether a surface may offer Full Disk Access as the next step,
        /// which is a question `detail` can't answer without string-matching
        /// localized prose.
        reason: TrashRefusalKind,
        /// What `NSFileManager` (or the Linux `trash` crate) reported, for the
        /// technical-details disclosure.
        detail: String,
        /// The OS's error codes, the underlying ones too (`NSCocoaErrorDomain 513 <
        /// NSOSStatusErrorDomain -5000`): what tells two refusals with the same
        /// sentence apart (cmdr-reports#104). Typed, so a batch refusal can carry
        /// them ahead of its words (`WriteOperationError::TrashRefused::codes`).
        /// `None` where the platform gives none.
        #[serde(default)]
        codes: Option<String>,
    },
    /// The volume refused, and said why in its own vocabulary.
    Volume {
        /// The backend's typed answer, rendered by the frontend's volume factory.
        error: VolumeError,
    },
    /// The deadline passed before the volume answered. ❗ The write was NOT
    /// cancelled: `timeout_detached` bounds the frontend's wait, not the work,
    /// so it may still land.
    TimedOut,
    /// The one honest fallback, for a failure nothing above classifies (a
    /// panicked task, a join failure). The frontend renders a single "something
    /// went wrong" message and shows `detail` only as technical detail; ❌ it
    /// never renders `detail` as the message itself.
    Unexpected {
        /// What the layer below reported, for the log and the details disclosure. Typed when
        /// it wraps an error of ours, so a log line marks that error's paths.
        detail: ErrorDetail,
    },
}

impl std::fmt::Display for MutationError {
    /// ❗ For logs and debugging only; the frontend renders every user-facing
    /// word from the typed variant. A log line prints it through `LogError`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_plain(self, f)
    }
}

/// The one text behind `Display` and `LogError`: each path and the asked-for name marked.
impl ErrorLogText for MutationError {
    fn write_log_text(&self, out: &mut ErrorText<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        match self {
            Self::NameEmpty => out.write_str("name is empty"),
            Self::NameNotAllowed { reason } => write!(out, "the destination doesn't take the name: {reason:?}"),
            Self::NotFound { path } => {
                out.write_str("not found: ")?;
                out.value(LogPrivate::path(path))
            }
            Self::CantRenameVolumeRoot => out.write_str("a volume root can't be renamed"),
            Self::HomeFolder { path, relation } => {
                write!(out, "the home folder stays ({relation:?}): ")?;
                out.value(LogPrivate::path(path))
            }
            Self::LinkOnMount { path, why, .. } => {
                write!(out, "a link its mount acts through ({why:?}): ")?;
                out.value(LogPrivate::path(path))
            }
            Self::ParentNotWritable { path } => {
                out.write_str("parent not writable: ")?;
                out.value(LogPrivate::dir_path(path))
            }
            Self::FileLocked { path } => {
                out.write_str("locked (immutable): ")?;
                out.value(LogPrivate::path(path))
            }
            Self::SipProtected { path } => {
                out.write_str("SIP-protected: ")?;
                out.value(LogPrivate::path(path))
            }
            Self::VolumeGone { volume_id } => write!(out, "volume gone: {volume_id}"),
            Self::ArchiveNotEditable => out.write_str("archive not editable"),
            Self::ArchiveReadOnly => out.write_str("archive is read-only"),
            Self::RenameOutOfArchive => out.write_str("rename out of an archive"),
            Self::RenameAcrossArchives => out.write_str("rename across archives"),
            Self::ArchiveEditNotReady => out.write_str("archive-edit driver not ready"),
            Self::ArchiveEditCouldntStart { detail } => {
                out.write_str("archive edit didn't start: ")?;
                out.error(detail)
            }
            Self::AlreadyExists { name } => {
                out.write_str("already exists: ")?;
                out.value(LogPrivate::name(name))
            }
            Self::SharesItsName { name } => {
                out.write_str("two items are listed as: ")?;
                out.value(LogPrivate::name(name))
            }
            Self::NameOutOfReach { name } => {
                out.write_str("taken by an item no lookup reaches: ")?;
                out.value(LogPrivate::name(name))
            }
            Self::TrashNotSupported => out.write_str("this platform has no Trash"),
            Self::TrashRefused {
                reason,
                detail,
                codes: Some(codes),
            } => write!(out, "the Trash refused it ({reason:?}; {codes}): {detail}"),
            Self::TrashRefused {
                reason,
                detail,
                codes: None,
            } => write!(out, "the Trash refused it ({reason:?}): {detail}"),
            Self::Volume { error } => {
                out.write_str("volume: ")?;
                out.error(error)
            }
            Self::TimedOut => out.write_str("timed out"),
            Self::Unexpected { detail } => {
                out.write_str("unexpected: ")?;
                out.error(detail)
            }
        }
    }
}

impl From<VolumeError> for MutationError {
    fn from(error: VolumeError) -> Self {
        Self::Volume { error }
    }
}

/// The refusal for an instant mutation whose volume isn't registered. A listed
/// phone or a saved server nothing has connected answers the volume's own
/// `NotConnected`, which the frontend's volume factory already words; any other
/// id is `VolumeGone` (an unmount race). `path_text` names what the mutation targeted,
/// as `Path::display` spells it.
/// The classification: `OperationVolumes::unregistered`.
pub(crate) async fn unregistered_volume_refusal(
    volumes: &dyn host::OperationVolumes,
    volume_id: String,
    path_text: String,
) -> MutationError {
    match volumes.unregistered(&volume_id).await {
        UnregisteredVolume::NotConnected => MutationError::Volume {
            error: VolumeError::NotConnected(path_text),
        },
        UnregisteredVolume::Gone => MutationError::VolumeGone { volume_id },
    }
}
