//! [`EditError`], the one failure type every archive-edit stage speaks, local
//! planning and the remote pull / upload / swap alike.
//!
//! A leaf on purpose: `engine` dispatches INTO `remote`, and both name this type,
//! so it lives below the two of them. Defining it in either one welds them into
//! a module cycle.

use std::path::Path;

use cmdr_archive::mutator::MutationError;

use super::super::types::WriteOperationError;

/// An archive-edit failure that separates a user cancel (archive untouched,
/// nothing to report as an error) from a genuine fault.
///
/// `pub(crate)` (not `pub(super)`) so the live-SMB and MTP integration suites can
/// drive `remote::pull_apply_upload_swap` directly against a real remote volume.
pub enum EditError {
    /// The user cancelled: a Stop prompt's oneshot sender was dropped, or the op
    /// was cancelled before a remote swap committed (the remote original is
    /// untouched).
    Cancelled,
    /// A real fault: an unreadable source, an unparseable archive, Stop under a
    /// pre-resolved policy, or a remote stage (pull, upload, or swap) failing.
    Op(WriteOperationError),
}

/// Maps a mutator failure onto the typed `WriteOperationError` the FE renders.
/// `Cancelled` never reaches here (it's handled as a `write-cancelled`).
pub(super) fn to_write_error(archive_path: &Path, err: MutationError) -> WriteOperationError {
    let path = crate::wire_paths::engine_text(archive_path);
    match err {
        MutationError::Cancelled => WriteOperationError::Cancelled {
            message: "the archive edit was cancelled".into(),
        },
        MutationError::OpenOriginal(io) | MutationError::Io(io) => {
            super::super::error_classification::classify_io_error(&io, path)
        }
        MutationError::Zip(zip_err) => WriteOperationError::WriteError {
            path,
            message: zip_err.to_string().into(),
        },
        MutationError::EncryptedEntryRetained { name } => WriteOperationError::ArchiveEncryptedEntry { path, name },
        MutationError::DuplicateEntryName { name } => WriteOperationError::ArchiveDuplicateEntryName { path, name },
        MutationError::EntryUnderFile { entry, file } => {
            WriteOperationError::ArchiveEntryUnderFile { path, entry, file }
        }
        MutationError::EntryNameRefused { name, reason } => WriteOperationError::refused_entry_name(name, reason),
        MutationError::EntryNotFound { name } => WriteOperationError::ArchiveEntryNotFound { path, name },
        MutationError::ReadSource { inner_path, source } => WriteOperationError::ReadError {
            path: inner_path,
            message: cmdr_fs::error_detail::ErrorDetail::from_io(&source),
        },
    }
}
