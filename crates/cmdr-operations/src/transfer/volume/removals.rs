//! Which originals a move's sweep took (`source_sweep.rs`), for the history of one that stopped
//! partway (`held_sweeps.rs`), and how many files that is.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeError;

use super::source_ledger::CarriedSource;

/// Told how many files went so far, and which was the last.
type OnFiles<'a> = dyn Fn(usize, &AppPath) + Sync + 'a;

/// Told what the volume just removed.
type OnGone<'a> = dyn Fn(&AppPath) + Sync + 'a;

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
#[derive(Default)]
pub(crate) struct Removals<'a> {
    went: Mutex<HashSet<AppPathBuf>>,
    /// Hears how many files went so far and which was the last, after each request for some.
    on_files: Option<&'a OnFiles<'a>>,
    files: AtomicUsize,
    /// Hears of each file or folder the volume said it removed, right then.
    on_gone: Option<&'a OnGone<'a>>,
}

impl<'a> Removals<'a> {
    pub(crate) fn telling(on_files: &'a OnFiles<'a>) -> Self {
        Self {
            on_files: Some(on_files),
            ..Self::default()
        }
    }

    /// [`Self::telling`], and `on_gone` hears of each one that went as it goes.
    pub(crate) fn telling_each(on_files: &'a OnFiles<'a>, on_gone: &'a OnGone<'a>) -> Self {
        Self {
            on_gone: Some(on_gone),
            ..Self::telling(on_files)
        }
    }

    pub(super) fn asked_for(&self, files: &[AppPathBuf]) {
        self.went.lock_ignore_poison().extend(files.iter().cloned());
    }

    pub(super) fn still_there(&self, file: &AppPath) {
        self.went.lock_ignore_poison().remove(file);
    }

    /// Whether `file` is gone from the source, as far as anyone can tell.
    pub(crate) fn took(&self, file: &AppPath) -> bool {
        self.went.lock_ignore_poison().contains(file)
    }

    /// How many of the files `carried` out of `source` are gone, one behind a link that went included.
    pub(crate) fn files_gone(&self, source: &AppPath, carried: &CarriedSource) -> usize {
        let went = self.went.lock_ignore_poison();
        match carried {
            _ if went.contains(source) => carried.file_count(),
            CarriedSource::File(_) => 0,
            CarriedSource::Folder(ledger) => {
                let gone = |file: &&AppPathBuf| {
                    std::iter::successors(Some(file.as_app_path()), |path| path.parent())
                        .take_while(|path| *path != source)
                        .any(|path| went.contains(path))
                };
                ledger.files.keys().filter(gone).count()
            }
        }
    }

    /// `files` were answered for: tells whoever watches how far the source is.
    pub(super) fn tell(&self, files: &[AppPathBuf]) {
        let gone = files.iter().filter(|file| self.took(file)).count();
        let so_far = self.files.fetch_add(gone, Ordering::Relaxed) + gone;
        if let (Some(tell), Some(last)) = (self.on_files, files.last()) {
            tell(so_far, last);
        }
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
        match answer {
            Ok(()) => {
                if let Some(gone) = self.on_gone {
                    gone(file);
                }
            }
            Err(e) if may_be_gone(e) => {}
            Err(_) => self.still_there(file),
        }
    }
}
