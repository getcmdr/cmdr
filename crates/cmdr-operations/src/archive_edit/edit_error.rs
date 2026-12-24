//! [`EditError`], the one failure type every archive-edit stage speaks, local
//! planning and the remote pull / upload / swap alike.
//!
//! A leaf on purpose: `engine` dispatches INTO `remote`, and both name this type,
//! so it lives below the two of them. Defining it in either one welds them into
//! a module cycle.

use super::super::transfer::volume::failed_path_text;
use super::super::types::WriteOperationError;
use cmdr_archive::mutator::MutationError;
use cmdr_fs::app_path::AppPath;
use cmdr_operation_log::types::ExecutionStatus;
use std::path::Path;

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

/// Journal the result the driver reports, after any decision to keep originals.
pub(super) fn terminal_status<T>(outcome: &Result<T, EditError>) -> ExecutionStatus {
    match outcome {
        Ok(_) => ExecutionStatus::Done,
        Err(EditError::Cancelled) => ExecutionStatus::Canceled,
        Err(EditError::Op(_)) => ExecutionStatus::Failed,
    }
}

/// The zip at `archive_path` isn't provably the one the edit read any more, so the edit
/// leaves it as it is.
pub(super) fn changed_meanwhile(archive_path: &AppPath) -> EditError {
    EditError::Op(WriteOperationError::ArchiveChangedMeanwhile {
        path: failed_path_text(archive_path),
    })
}

/// A mutator failure on the zip at `archive_path`, as the typed `WriteOperationError` the
/// FE renders, or as the cancel it is.
pub(super) fn of_mutation(archive_path: &Path, err: MutationError) -> EditError {
    let path = crate::wire_paths::engine_text(archive_path);
    EditError::Op(match err {
        MutationError::Cancelled => return EditError::Cancelled,
        MutationError::OpenOriginal(io) | MutationError::Io(io) => {
            super::super::error_classification::classify_io_error(&io, path)
        }
        MutationError::ChangedMeanwhile => WriteOperationError::ArchiveChangedMeanwhile { path },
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
    })
}
