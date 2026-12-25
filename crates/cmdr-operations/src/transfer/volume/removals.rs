//! Which originals a move's sweep took (`source_sweep.rs`), for the history of one that stopped
//! partway (`held_sweeps.rs`).

use std::collections::HashSet;
use std::sync::Mutex;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeError;

/// The originals a sweep asked its volume to remove, for the history of a move
/// that stopped partway: they're the ones an undo has to bring home.
///
/// ❗ Noted BEFORE each request and taken back only on a plain refusal or a
/// listing that still shows the file. A delete whose answer was lost with the
/// share, or was a server's own fault, may have happened, and a file someone else removed first has its only
/// copy at the destination. Missing either would leave the undo without that
/// file, while one listed here that never went is skipped by the undo's own check
/// (its old place is taken).
// DEFAULT-OK: no removals is a sweep that hasn't asked for any.
#[derive(Debug, Default)]
pub(crate) struct Removals(Mutex<HashSet<AppPathBuf>>);

impl Removals {
    pub(super) fn asked_for(&self, files: &[AppPathBuf]) {
        self.0.lock_ignore_poison().extend(files.iter().cloned());
    }

    pub(super) fn still_there(&self, file: &AppPath) {
        self.0.lock_ignore_poison().remove(file);
    }

    /// Whether `file` is gone from the source, as far as anyone can tell.
    pub(super) fn took(&self, file: &AppPath) -> bool {
        self.0.lock_ignore_poison().contains(file)
    }

    /// Reads the answer to a request for `file`.
    pub(super) fn answered(&self, file: &AppPath, answer: &Result<(), VolumeError>) {
        // Gone, or nobody knows: a server's own fault (S3's 500) names no errno.
        let may_be_gone = |e: &VolumeError| {
            e.transport_fault().is_some()
                || matches!(
                    e,
                    VolumeError::NotFound(_)
                        | VolumeError::DeletePending(_)
                        | VolumeError::IoError { raw_os_error: None, .. }
                )
        };
        if answer.as_ref().is_err_and(|e| !may_be_gone(e)) {
            self.still_there(file);
        }
    }
}
