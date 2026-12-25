//! What a zip holds of the originals a move put into it, asked right before each of them goes
//! (`transfer/volume/source_sweep.rs`): one whose tags, icon, resource fork, flags, or extra data
//! streams the zip lacks stays (#2311). The rule is the one "Move into the archive" follows, a local
//! item's by the same `archive_holds` (`packed_originals.rs`), a server's by its values
//! (`packed_attributes.rs`), since the copy pulled off the server did bring its attributes along.
//!
//! ❗ A move between drives has none of this: its copy carries what it can, and
//! `metadata_losses.rs` counts the rest.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use cmdr_archive::mutator::AttributesPrint;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{Volume, VolumeError};

use super::packed_attributes::{Answers, are_held};
use super::packed_originals::{holds_local_item, local_file, missed_listed_flags};
use super::state::WriteOperationState;

/// How old a server's answer may be when a file is deleted on its word.
const ANSWER_STAYS_FRESH: Duration = Duration::from_secs(5);

/// One of the sources picked for the move.
pub(crate) struct PackedSource {
    pub(crate) original: AppPathBuf,
    /// Where the zip edit read it: the original itself on a local disk, else the copy pulled first.
    pub(crate) read_at: PathBuf,
    pub(crate) is_folder: bool,
}

/// What the zip holds of every original one move put into it.
pub(crate) struct HeldByArchive<'a> {
    state: &'a WriteOperationState,
    /// What each item's sidecar gives back, by where the edit read the item. One that isn't here has
    /// none in the zip.
    prints: &'a HashMap<PathBuf, AttributesPrint>,
    /// Where the edit read each picked source.
    read_at: HashMap<AppPathBuf, PathBuf>,
    /// The picked files, in the order they go, so one ask to a server covers many.
    picked_files: Vec<AppPathBuf>,
    /// What a volume that isn't a local disk said so far.
    answers: Mutex<Answers>,
}

impl<'a> HeldByArchive<'a> {
    /// `sources` in the order they go.
    pub(crate) fn new(
        state: &'a WriteOperationState,
        prints: &'a HashMap<PathBuf, AttributesPrint>,
        sources: impl Iterator<Item = PackedSource>,
    ) -> Self {
        let mut read_at = HashMap::new();
        let mut picked_files = Vec::new();
        for source in sources {
            if !source.is_folder {
                picked_files.push(source.original.clone());
            }
            read_at.insert(source.original, source.read_at);
        }
        Self {
            state,
            prints,
            read_at,
            picked_files,
            answers: Mutex::default(),
        }
    }

    /// Whether the zip has everything the flags on `listed` say: it has a place for none of them.
    /// A local item's are read with the rest, right before it goes.
    pub(crate) fn holds_listed_flags(&self, volume: &dyn Volume, listed: &FileEntry) -> bool {
        volume.supports_local_fs_access() || missed_listed_flags(listed).is_empty()
    }

    /// Whether the zip holds everything a person would miss of what the file at `file` wears, the
    /// flags of a listed one aside ([`Self::holds_listed_flags`]). `later`: the files whose turn
    /// comes next, asked about in the same go; after a picked one come the other picks.
    ///
    /// # Errors
    ///
    /// When the volume went away or the operation stopped, ❌ never read as an answer.
    pub(crate) async fn holds_file<'l>(
        &self,
        volume: &dyn Volume,
        file: &AppPath,
        later: impl Iterator<Item = &'l AppPathBuf> + Send,
    ) -> Result<bool, VolumeError> {
        if let Some(native) = local_file(volume, file) {
            return Ok(holds_local_item(self.state, self.print_of(file), native).await);
        }
        let upcoming = |most: usize| -> Vec<AppPathBuf> {
            let picked = self.picked_files.iter().skip_while(|picked| ***picked != *file).skip(1);
            std::iter::once(file.to_owned())
                .chain(later.cloned().chain(picked.cloned()))
                .take(most)
                .collect()
        };
        let mut answers = std::mem::take(&mut *self.answers.lock_ignore_poison());
        let held = answers
            .is_held(volume, file, &|path| self.print_of(path), upcoming, ANSWER_STAYS_FRESH)
            .await;
        *self.answers.lock_ignore_poison() = answers;
        held
    }

    /// [`Self::holds_file`] for what the folder at `folder` itself wears, its flags included.
    ///
    /// # Errors
    ///
    /// As [`Self::holds_file`].
    pub(crate) async fn holds_folder(&self, volume: &dyn Volume, folder: &AppPath) -> Result<bool, VolumeError> {
        if let Some(native) = local_file(volume, folder) {
            return Ok(holds_local_item(self.state, self.print_of(folder), native).await);
        }
        let asked = [folder.to_owned()];
        let print_of = |path: &AppPath| self.print_of(path);
        // Together, so a slow server answers both in one round trip's time.
        let (row, held) = futures_util::join!(volume.get_metadata(folder), are_held(volume, &asked, &print_of));
        let flags_held = match row {
            Ok(row) => missed_listed_flags(&row).is_empty(),
            // Nothing left to lose, or a folder that only existed through what was in it.
            Err(VolumeError::NotFound(_)) => true,
            Err(error) if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) => {
                return Err(error);
            }
            Err(error) => {
                log::debug!(target: "archive_edit", "a folder's flags didn't read: {}", LogError(&error));
                false
            }
        };
        Ok(held? == [true] && flags_held)
    }

    /// Lets go of every answer: the server went away since.
    pub(crate) fn forget_answers(&self) {
        self.answers.lock_ignore_poison().forget();
    }

    /// What the zip holds of the xattrs of `original`, a picked source or anything below one.
    fn print_of(&self, original: &AppPath) -> Option<AttributesPrint> {
        if self.prints.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        let mut at = original;
        let picked = loop {
            if let Some(read_at) = self.read_at.get(at) {
                break read_at;
            }
            names.push(at.file_name()?.native_text()?);
            at = at.parent()?;
        };
        let read_at = names.iter().rev().fold(picked.clone(), |folder, name| {
            crate::unique_name::sibling_in(&folder, name)
        });
        self.prints.get(Path::new(&read_at)).copied()
    }
}

#[cfg(test)]
#[path = "held_by_archive_tests.rs"]
mod tests;
