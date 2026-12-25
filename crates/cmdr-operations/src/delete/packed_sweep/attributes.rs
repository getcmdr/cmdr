//! What an original wears beyond its contents, asked right before it goes: its own tags and
//! flags, and the `._name` a delete takes along. `../DETAILS.md` § "Originals a compress packed".

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeError;

use super::{Sweep, SweepStop};
use crate::packed_attributes::{are_plain, is_plain_sidecar};
use crate::packed_originals::{Verdict, holds_local_folder, judge_file, local_file};
use crate::removal::LISTING_STAYS_FRESH;
use crate::sidecar_pairs::sidecar_of;

impl Sweep<'_> {
    /// The `._name` beside the item at `path`, if there's one.
    pub(super) async fn sidecar_beside(&self, path: &AppPath) -> Result<Option<(AppPathBuf, FileEntry)>, SweepStop> {
        let Some(sidecar) = sidecar_of(path) else {
            return Ok(None);
        };
        match self.volume.get_metadata(&sidecar).await {
            Ok(entry) if entry.is_directory => Ok(None),
            Ok(entry) => Ok(Some((sidecar, entry))),
            // The second: a name with no room for the `._`.
            Err(VolumeError::NotFound(_) | VolumeError::InvalidName(_)) => Ok(None),
            Err(error) => Err(SweepStop::at(&sidecar, error)),
        }
    }

    /// Whether the item at `path`, not on a local disk, wears nothing a person would miss. `upcoming`:
    /// it, then the files whose turn comes next.
    pub(super) async fn is_plain(
        &self,
        path: &AppPath,
        upcoming: impl Iterator<Item = &AppPathBuf>,
    ) -> Result<bool, SweepStop> {
        let mut answers = std::mem::take(&mut *self.attributes.lock_ignore_poison());
        let answer = answers
            .is_held(
                &**self.volume,
                path,
                &|_| None,
                |most| upcoming.take(most).cloned().collect(),
                LISTING_STAYS_FRESH,
            )
            .await;
        *self.attributes.lock_ignore_poison() = answers;
        answer.map_err(|error| SweepStop::at(path, error))
    }

    /// Whether the archive holds everything a person would miss of what the folder `dir` itself wears.
    pub(super) async fn holds_folder(&self, dir: &AppPath) -> Result<bool, SweepStop> {
        match local_file(&**self.volume, dir) {
            Some(native) => Ok(holds_local_folder(self.state, self.packed, dir, native).await),
            None => match are_plain(&**self.volume, &[dir.to_owned()]).await {
                Ok(plain) => Ok(plain == [true]),
                Err(error) => Err(SweepStop::at(dir, error)),
            },
        }
    }

    /// What the clutter-skipping compress left out beside a LOCAL item says: `Unchanged`, or
    /// `NotHeld`. On a disk that isn't one of a Mac's (a share mounted on Linux), and for files
    /// copied off one, that's where the item's tags are, and the folder's delete takes it along.
    /// Its dates are the item's own look's to judge.
    pub(super) async fn judge_skipped_sidecars(
        &self,
        sidecars: impl Iterator<Item = (&AppPathBuf, &FileEntry)>,
    ) -> Result<Verdict, SweepStop> {
        for (sidecar, row) in sidecars {
            if !self.packed.packed(sidecar)
                && self.packed.left_out_as_junk(row)
                && self.judge_contents_of(sidecar, row).await? == Verdict::NotHeld
            {
                return Ok(Verdict::NotHeld);
            }
        }
        Ok(Verdict::Unchanged)
    }

    /// Whether the `._name` at `sidecar`, which didn't go into the archive, may be lost.
    async fn judge_contents_of(&self, sidecar: &AppPath, row: &FileEntry) -> Result<Verdict, SweepStop> {
        match is_plain_sidecar(&**self.volume, sidecar, row).await {
            Ok(true) => Ok(Verdict::Unchanged),
            Ok(false) => Ok(Verdict::NotHeld),
            Err(error) => Err(SweepStop::at(sidecar, error)),
        }
    }

    /// Whether an item may go as far as its `._name` files say: `Unchanged`, or why it stays.
    pub(super) async fn judge_sidecars(
        &self,
        sidecars: impl Iterator<Item = (&AppPathBuf, &FileEntry)>,
    ) -> Result<Verdict, SweepStop> {
        for (sidecar, row) in sidecars {
            let verdict = if self.packed.packed(sidecar) {
                judge_file(self.state, &**self.volume, self.packed, sidecar, row).await
            } else {
                match self.packed.judge_unpacked_sidecar(sidecar, row) {
                    // On a local disk, one that isn't left out as clutter only sits beside an item
                    // picked by itself, and its item's own attributes are what it holds.
                    Verdict::Unchanged
                        if local_file(&**self.volume, sidecar).is_none() || self.packed.left_out_as_junk(row) =>
                    {
                        self.judge_contents_of(sidecar, row).await?
                    }
                    verdict => verdict,
                }
            };
            if matches!(verdict, Verdict::Changed | Verdict::Unproven | Verdict::NotHeld) {
                return Ok(verdict);
            }
        }
        Ok(Verdict::Unchanged)
    }
}
