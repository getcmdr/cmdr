//! The local engines' half of `../carry_on.rs`: what a copy or a move looks at on disk before it goes
//! on without an item that failed. The volume engines' is `volume/failed_item.rs`.

use std::path::{Path, PathBuf};

use cmdr_fs::disk as fs;

use super::headed_folders::missing_above;
use crate::carry_on::{AtItsPlace, FailedItem, SourceLook};
use crate::scan_cache::UnreadableFolder;
use crate::state::WriteOperationState;
use crate::types::Headed;
use crate::types::WriteOperationError;
use crate::validation::{is_real_directory, path_exists_or_is_symlink};
use crate::wire_paths::{engine_app, engine_text};

/// The place an item is about to take, as it is before the item touches it.
pub(super) enum Place {
    /// The operation stops at its first failure, so nobody asks.
    Unasked,
    At {
        path: PathBuf,
        was_taken: bool,
        /// Where a staged item goes from `path` at the end: what the person has there is the original.
        ends_up: Option<PathBuf>,
        /// The place is in a staging folder, known to end up somewhere or not.
        is_staged: bool,
    },
}

impl Place {
    /// Looks at the path `place` answers, when a failure there wouldn't end the operation.
    pub(super) fn before(state: &WriteOperationState, place: impl FnOnce() -> PathBuf) -> Self {
        if !state.carry_on.is_on() {
            return Self::Unasked;
        }
        let path = place();
        Self::At {
            was_taken: path_exists_or_is_symlink(&path),
            path,
            ends_up: None,
            is_staged: false,
        }
    }

    /// The place is in a staging folder, and what lands there goes on to the path `end` answers.
    pub(super) fn ending_up_at(mut self, end: impl FnOnce() -> Option<PathBuf>) -> Self {
        if let Self::At { ends_up, is_staged, .. } = &mut self {
            *is_staged = true;
            *ends_up = end();
        }
        self
    }
}

/// A local item that failed.
pub(super) struct FailedLocal<'a> {
    /// Where the person has it, ❌ never a staged copy.
    pub(super) original: &'a Path,
    pub(super) is_folder: bool,
    /// The files in a folder, where somebody counted them.
    pub(super) files: usize,
    /// Nobody did.
    pub(super) is_uncounted: bool,
    pub(super) place: &'a Place,
}

impl FailedLocal<'_> {
    /// Whether the operation goes on without it. The caller keeps it out of every ledger of what was
    /// carried.
    pub(super) fn is_left_out(&self, state: &WriteOperationState, error: &WriteOperationError) -> bool {
        let Place::At {
            path,
            was_taken,
            ends_up,
            is_staged,
        } = self.place
        else {
            return false;
        };
        let ours = state.placed.holds(path);
        let at_its_place = match AtItsPlace::of(*was_taken, path_exists_or_is_symlink(path), ours) {
            AtItsPlace::Nothing if ends_up.as_deref().is_some_and(path_exists_or_is_symlink) => AtItsPlace::TheOriginal,
            there => there,
        };
        let source = match error {
            WriteOperationError::SourceNotFound { .. } => look_at_source(self.original),
            WriteOperationError::SourceDamaged { .. } => look_at_its_drive(self.original),
            _ => SourceLook::NotAsked,
        };
        state.goes_on_without(FailedItem {
            path: engine_text(self.original),
            is_folder: self.is_folder,
            files: self.files,
            is_uncounted: self.is_uncounted,
            place: engine_text(path),
            headed: match is_staged {
                // The folders above it land with the rest of what's staged.
                true => headed(self.original, ends_up.as_deref(), 0),
                false => headed(self.original, Some(path), missing_above(path)),
            },
            error,
            source,
            at_its_place,
        })
    }
}

/// `None` where there's no telling where it goes, or a path has no app spelling.
fn headed(original: &Path, place: Option<&Path>, may_make: usize) -> Option<Headed> {
    Some(Headed {
        item: engine_app(original).ok()?,
        place: engine_app(place?).ok()?,
        may_make,
    })
}

/// Asks about each folder the scan couldn't open, before anything is written: one the operation goes on
/// without is on its list, stays where it is, and the scan's `files` have none of it. `landing` answers
/// where it was to go.
///
/// # Errors
///
/// The failure of the first one the operation stops at, as the scan's own.
pub(super) fn leave_out_unreadable(
    state: &WriteOperationState,
    unreadable: &[UnreadableFolder],
    landing: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<(), WriteOperationError> {
    for UnreadableFolder { path, .. } in unreadable {
        state.carry_on.note_uncounted(engine_text(path));
    }
    for UnreadableFolder { path, error } in unreadable {
        let place = landing(path).map(|at| Place::before(state, || at));
        let is_left_out = place.is_some_and(|place| {
            let failed = FailedLocal {
                original: path,
                is_folder: true,
                files: 0,
                is_uncounted: true,
                place: &place,
            };
            failed.is_left_out(state, error)
        });
        if !is_left_out {
            return Err(error.clone());
        }
    }
    Ok(())
}

/// ❗ `SourceNotFound` is what every missing path reads as here, the destination's folder included, so
/// only an original that is gone from a folder that stands makes it the item's own.
fn look_at_source(original: &Path) -> SourceLook {
    let gone = fs::symlink_metadata(original).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if gone && original.parent().is_some_and(is_real_directory) {
        SourceLook::OnlyTheItemLeft
    } else {
        SourceLook::CantTell
    }
}

/// Whether the drive of an `original` it couldn't read still answers for the file and for its folder.
pub(super) fn look_at_its_drive(original: &Path) -> SourceLook {
    let lists = |folder: &Path| {
        let mut entries = cmdr_fs::dir_read::read_dir(folder).ok()?;
        entries.next()?.ok()
    };
    let is_there = fs::symlink_metadata(original).is_ok_and(|look| look.is_file());
    match is_there && original.parent().and_then(lists).is_some() {
        true => SourceLook::BothAnswer,
        false => SourceLook::CantTell,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestOperations;
    use crate::transfer_sides::{TransferSide, TransferSides, test_hook};
    use cmdr_fs::testing::{TestDir, test_volume_id};
    use std::time::Duration;

    /// ❗ A drive that left answers like a missing file, and the mount table is who knows. The folder
    /// the file was in still stands here, as a mount point does.
    #[test]
    fn a_missing_file_on_a_drive_that_left_stops_the_operation() {
        let engine = TestOperations::new();
        let dir = TestDir::new("carry-on-drive-left");
        for name in ["from", "to"] {
            std::fs::create_dir(dir.join(name)).expect("mkdir");
        }
        let error = WriteOperationError::SourceNotFound { path: "x".into() };
        for gone in [Some("from"), Some("to"), None] {
            let side = |name: &str| TransferSide::new(test_volume_id(name), name.to_owned(), dir.join(name));
            let state = engine.new_operation_state(Duration::ZERO).carrying_on();
            let state = state.with_sides(Some(TransferSides::new(side("from"), side("to"))));
            let left = gone.map(|name| dir.join(name));
            let _table = test_hook::answer(move |root| Some(Some(left.as_deref() != Some(root))));
            let original = dir.join("from").join("gone.txt");
            let failed = FailedLocal {
                original: &original,
                is_folder: false,
                files: 1,
                is_uncounted: false,
                place: &Place::before(&state, || dir.join("to").join("gone.txt")),
            };
            assert_eq!(failed.is_left_out(&state, &error), gone.is_none(), "{gone:?} left");
        }
    }

    /// ❗ A file the drive couldn't read is its own failure only while the file and its folder still answer,
    /// on a drive that's still in the mount table.
    #[test]
    fn a_file_that_cant_be_read_on_a_drive_that_doesnt_answer_stops_the_operation() {
        let engine = TestOperations::new();
        let dir = TestDir::new("carry-on-drive-silent");
        for name in ["from", "to"] {
            std::fs::create_dir(dir.join(name)).expect("mkdir");
        }
        let original = dir.join("from").join("bad.txt");
        let error = WriteOperationError::SourceDamaged {
            path: "x".into(),
            message: "unread".into(),
        };
        for (is_there, left, goes_on) in [(true, None, true), (false, None, false), (true, Some("from"), false)] {
            match is_there {
                true => std::fs::write(&original, "bad").expect("write"),
                false => std::fs::remove_file(&original).expect("it goes"),
            }
            let side = |name: &str| TransferSide::new(test_volume_id(name), name.to_owned(), dir.join(name));
            let state = engine.new_operation_state(Duration::ZERO).carrying_on();
            let state = state.with_sides(Some(TransferSides::new(side("from"), side("to"))));
            let left = left.map(|name: &str| dir.join(name));
            let _table = test_hook::answer(move |root| Some(Some(left.as_deref() != Some(root))));
            let failed = FailedLocal {
                original: &original,
                is_folder: false,
                files: 1,
                is_uncounted: false,
                place: &Place::before(&state, || dir.join("to").join("bad.txt")),
            };
            assert_eq!(failed.is_left_out(&state, &error), goes_on, "there: {is_there}");
        }
    }

    /// `SourceNotFound` is also what a missing DESTINATION folder reads as.
    #[test]
    fn a_missing_path_that_isnt_the_original_stops_the_operation() {
        let dir = TestDir::new("carry-on-there-after-all");
        let original = dir.join("here.txt");
        std::fs::write(&original, "here").expect("write");
        let state = TestOperations::new().new_operation_state(Duration::ZERO).carrying_on();
        let failed = FailedLocal {
            original: &original,
            is_folder: false,
            files: 1,
            is_uncounted: false,
            place: &Place::before(&state, || dir.join("gone").join("here.txt")),
        };
        assert!(!failed.is_left_out(&state, &WriteOperationError::SourceNotFound { path: "x".into() }));
    }
}
