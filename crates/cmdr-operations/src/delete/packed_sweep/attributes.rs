//! What an original wears beyond its contents, asked right before it goes: its own tags and
//! flags, and the `._name` a delete takes along. `../DETAILS.md` § "Originals a compress packed".

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeError;

use super::{LISTING_STAYS_FRESH, Sweep, SweepStop};
use crate::packed_attributes::{are_plain, is_plain_sidecar};
use crate::packed_originals::{Verdict, holds_local_folder, judge_file, local_file};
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

    /// Whether the item at `path`, not on a local disk, wears nothing worth keeping. `upcoming`:
    /// it, then the files whose turn comes next.
    pub(super) async fn is_plain(
        &self,
        path: &AppPath,
        upcoming: impl Iterator<Item = &AppPathBuf>,
    ) -> Result<bool, SweepStop> {
        let mut answers = std::mem::take(&mut *self.attributes.lock_ignore_poison());
        let answer = answers
            .is_plain(
                &**self.volume,
                path,
                |most| upcoming.take(most).cloned().collect(),
                LISTING_STAYS_FRESH,
            )
            .await;
        *self.attributes.lock_ignore_poison() = answers;
        answer.map_err(|error| SweepStop::at(path, error))
    }

    /// Whether the archive holds everything worth keeping that the folder `dir` itself wears.
    pub(super) async fn holds_folder(&self, dir: &AppPath) -> Result<bool, SweepStop> {
        match local_file(&**self.volume, dir) {
            Some(native) => Ok(holds_local_folder(self.state, self.packed, dir, native).await),
            None => match are_plain(&**self.volume, &[dir.to_owned()]).await {
                Ok(plain) => Ok(plain == [true]),
                Err(error) => Err(SweepStop::at(dir, error)),
            },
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
                    // On a local disk the item's own attributes are what this one holds.
                    Verdict::Unchanged if local_file(&**self.volume, sidecar).is_none() => {
                        match is_plain_sidecar(&**self.volume, sidecar, row).await {
                            Ok(true) => Verdict::Unchanged,
                            Ok(false) => Verdict::NotHeld,
                            Err(error) => return Err(SweepStop::at(sidecar, error)),
                        }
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
