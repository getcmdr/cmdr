//! What the sweep does differently for the delete a person asked for after a move
//! (`../undated_originals.rs`): a file goes only once its copy stood, over the connection its move had,
//! and a folder only once nothing at all is in it.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::transfer_error::{AtPath, PathedVolumeError};
use super::super::undated_originals::{LOOKED_AT_TOGETHER, UndatedCheck};
use super::{FileNow, FolderLeftovers, Sweep, SweepRun, look_at_file};
use crate::removal::{Stamp, ends_the_sweep, going_together};

impl Sweep<'_> {
    /// Whether `dir` lists nothing at all right now, sidecars and OS junk included. Some servers delete
    /// a folder with whatever it holds.
    pub(super) async fn is_empty_now(&self, dir: &AppPath) -> Result<bool, PathedVolumeError> {
        match self.volume.list_directory(dir, None).await {
            Ok(rows) => Ok(rows.is_empty() && self.may_still_take()),
            // Gone, which its delete finds out.
            Err(VolumeError::NotFound(_)) => Ok(true),
            Err(e) => Err(e).at_source(dir),
        }
    }

    /// Whether nothing speaks against a delete here that no file's own look would show: undated
    /// originals go only over the connection their move had. Asked right before each request.
    pub(super) fn may_still_take(&self) -> bool {
        self.undated.is_none_or(UndatedCheck::is_on_the_same_connection)
    }

    /// How many files go side by side.
    pub(super) fn going_together(&self) -> usize {
        let together = going_together(&**self.volume);
        match self.undated {
            // Their copies are looked at first, and that look may not get old.
            Some(_) => together.min(LOOKED_AT_TOGETHER),
            None => together,
        }
    }

    /// The volumes whose outage it waits out: the copies' too, since a file goes only once its copy
    /// answered.
    pub(super) fn volumes(&self) -> Vec<&Arc<dyn Volume>> {
        let copies_on = self.undated.map(|check| check.copies_on);
        std::iter::once(self.volume).chain(copies_on).collect()
    }

    /// One run at `file`, picked by itself, that lacked a date when its move read it as `before`.
    pub(super) async fn take_undated_file(
        &self,
        check: &UndatedCheck<'_>,
        file: &AppPath,
        before: Option<Stamp>,
        delete: impl AsyncFnOnce() -> Result<SweepRun, PathedVolumeError>,
    ) -> Result<SweepRun, PathedVolumeError> {
        let kept = |undated| {
            Ok(SweepRun::Through(FolderLeftovers {
                unproven: undated,
                read_gone: undated == 0,
                ..FolderLeftovers::default()
            }))
        };
        if !check.copy_stands(file).await.at_source(file)? {
            return kept(1);
        }
        let look = look_at_file(self, file, before).await;
        if self.halts() {
            return Ok(SweepRun::Halted);
        }
        match look {
            Ok(FileNow::Undated) if self.may_still_take() => delete().await,
            // ❌ Not deleted by its name: what turns up there by then is nobody's to take.
            Ok(FileNow::Gone) if self.may_still_take() => {
                self.removals.asked_for(std::slice::from_ref(&file.to_owned()));
                kept(0)
            }
            Err(e) if ends_the_sweep(&e.error) => Err(e),
            _ => kept(1),
        }
    }
}
