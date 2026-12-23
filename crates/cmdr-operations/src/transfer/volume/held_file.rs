//! One landed file on its way out of a volume a cancel is reversing, and what a try remembers
//! of it for the next when something else holds it.
//!
//! **Data-safety-critical.** The ledger knows a volume's file by its size alone
//! (`WrittenIdentity::VolumeFile`), which is as much as one look right after the copy can
//! prove. A retry comes after a wait, and whoever held the file is who would save over it, so
//! a retry also needs everything an earlier try saw to hold still: the file's own stamp, and
//! the links on the way to it. A server's stat follows those, so once the copy's folder is a
//! link to the originals, "the copy" is an original.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::rollback::ItemResult;
use cmdr_operation_log::types::SkipReason;

use super::super::super::ledger::{WrittenFile, WrittenIdentity};
use super::super::super::reversal::{PresentRecheck, recheck_volume, recheck_volume_link};
use super::super::super::unblocked_removal::{NodeKind, RemovalRefused, delete_clearing_blockers};
use super::source_ledger::SourceStamp;
use crate::rt::Instant;

/// How long a look at one folder answers for the files under it, once many held files get
/// their last try in a row. The history engine's number
/// (`crates/cmdr-operation-log/src/rollback/copy_links.rs`).
const LOOKED_AT_HOLDS: Duration = Duration::from_secs(5);

/// One file this operation wrote, being reversed.
pub(super) struct HeldFile {
    file: WrittenFile<AppPathBuf>,
    /// Whether an earlier try met something that held it.
    was_held: bool,
    /// The file as the last try saw it. `None` for a link, whose target is all it is.
    stamp: Option<SourceStamp>,
}

impl From<WrittenFile<AppPathBuf>> for HeldFile {
    fn from(file: WrittenFile<AppPathBuf>) -> Self {
        Self {
            file,
            was_held: false,
            stamp: None,
        }
    }
}

impl HeldFile {
    pub(super) fn path(&self) -> &AppPath {
        &self.file.path
    }

    /// Remove the file if the backend still reports the one this operation wrote, and
    /// nothing moved since an earlier try. The whole item every time, ❌ never the bare delete.
    pub(super) async fn reverse(
        &mut self,
        runtime: &Handle,
        volume: &Arc<dyn Volume>,
        links: &mut LinksOnTheWay<'_>,
    ) -> ItemResult {
        let result = self.check_and_remove(runtime, volume, links).await;
        if matches!(result, ItemResult::Skipped(SkipReason::InUse)) {
            self.was_held = true;
            links.note(&**volume, &self.file.path).await;
        }
        result
    }

    async fn check_and_remove(
        &mut self,
        runtime: &Handle,
        volume: &Arc<dyn Volume>,
        links: &mut LinksOnTheWay<'_>,
    ) -> ItemResult {
        let mut recheck = match self.recheck(&**volume).await {
            Ok(recheck) => recheck,
            Err(e) => return self.unread(&e),
        };
        if self.was_held
            && recheck == PresentRecheck::Act
            && let Err(reason) = links.unchanged(&**volume, &self.file.path).await
        {
            recheck = PresentRecheck::Skip(reason);
        }
        if let PresentRecheck::Skip(reason) = recheck {
            log::info!(
                "volume_rollback_with_progress: leaving {} alone ({reason:?})",
                LogPrivate::file_path(&self.file.path)
            );
            return ItemResult::Skipped(reason);
        }
        // One node each: these are the FILES this operation wrote, verified just
        // above, so a Locked one is ours to unlock (invariant 9).
        removal_result(
            &self.file.path,
            delete_clearing_blockers(runtime, volume, &self.file.path, NodeKind::File).await,
        )
    }

    /// Whether what's at the path now is what the ledger and the last try know.
    async fn recheck(&mut self, volume: &dyn Volume) -> Result<PresentRecheck, VolumeError> {
        if let WrittenIdentity::VolumeLink { target } = &self.file.identity {
            let live = volume.read_link_target(&self.file.path).await?;
            return Ok(recheck_volume_link(target, live.as_deref()));
        }
        let live = volume.get_metadata(&self.file.path).await?;
        let now = SourceStamp::of(&live);
        let moved_on = self.stamp.replace(now).is_some_and(|before| before != now);
        if moved_on {
            return Ok(PresentRecheck::Skip(SkipReason::Drift));
        }
        Ok(recheck_volume(&self.file.identity, live.size, &self.file.path))
    }

    /// What a recheck that couldn't read the file comes to.
    fn unread(&self, e: &VolumeError) -> ItemResult {
        // Already gone ⇒ the end state we wanted already holds.
        if matches!(e, VolumeError::NotFound(_)) {
            return ItemResult::Skipped(SkipReason::AlreadyGone);
        }
        log::warn!(
            "volume_rollback_with_progress: couldn't recheck {}: {}",
            LogPrivate::file_path(&self.file.path),
            LogError(e)
        );
        ItemResult::Skipped(match e.is_in_use() {
            true => SkipReason::InUse,
            false => SkipReason::UnverifiablePrecondition,
        })
    }
}

/// What one verified removal came to, as a rollback item.
fn removal_result(path: &AppPath, removed: Result<(), RemovalRefused>) -> ItemResult {
    match removed {
        Ok(()) | Err(RemovalRefused::Volume(VolumeError::NotFound(_))) => ItemResult::Reversed,
        Err(RemovalRefused::Locked) => {
            log::warn!(
                "volume_rollback_with_progress: {} wears a lock this process can't clear",
                LogPrivate::file_path(path)
            );
            ItemResult::Skipped(SkipReason::Locked)
        }
        Err(RemovalRefused::Volume(e)) => {
            log::warn!(
                "volume_rollback_with_progress: couldn't delete {}: {e}",
                LogPrivate::file_path(path),
                e = LogError(&e)
            );
            ItemResult::Skipped(SkipReason::of_refusal(&e))
        }
    }
}

/// The links on the way to the files something held, as the first refusal under each folder
/// saw them. Asks nothing until a file is held.
///
/// By what changed, ❌ not by a link's date as the history engine does: the waits are seconds,
/// and a server's clock is often off by more.
pub(super) struct LinksOnTheWay<'a> {
    /// The folders this operation made, so none was a link, whatever a refusal finds there.
    made_here: &'a [AppPathBuf],
    /// Filled at the first refusal, from `made_here` first.
    folders: HashMap<AppPathBuf, Seen>,
}

/// What stands where a folder on the way should be.
#[derive(Debug, PartialEq, Eq)]
enum Way {
    /// A folder, or one the volume has no row for: what's below it answered.
    Folder,
    /// A link, and where it leads if the volume can say.
    Link(Option<PathBuf>),
}

struct Seen {
    way: Way,
    /// When it was last found that way; `None` once that's too old to act on.
    looked_at: Option<Instant>,
}

impl From<Way> for Seen {
    fn from(way: Way) -> Self {
        Self { way, looked_at: None }
    }
}

impl<'a> LinksOnTheWay<'a> {
    pub(super) fn under(made_here: &'a [AppPathBuf]) -> Self {
        Self {
            made_here,
            folders: HashMap::new(),
        }
    }

    /// Looks at every folder again before the next retry: what was seen before a wait says
    /// nothing about what was linked during it. Walks every noted folder, so call it before a
    /// retry, ❌ not per file.
    pub(super) fn forget(&mut self) {
        for folder in self.folders.values_mut() {
            folder.looked_at = None;
        }
    }

    /// Notes the folders above `path` that no held file noted yet. One that can't be read
    /// isn't noted, so a retry under it leaves the file.
    async fn note(&mut self, volume: &dyn Volume, path: &AppPath) {
        for made in std::mem::take(&mut self.made_here) {
            self.folders.insert(made.clone(), Seen::from(Way::Folder));
        }
        for folder in folders_above(volume, path) {
            if !self.folders.contains_key(folder)
                && let Ok(way) = way_at(volume, folder).await
            {
                self.folders.insert(folder.to_owned(), Seen::from(way));
            }
        }
    }

    /// `Ok` when every folder above `path` is as it was when a file under it was first held.
    /// One that's a link now, or leads elsewhere, is [`SkipReason::Drift`].
    async fn unchanged(&mut self, volume: &dyn Volume, path: &AppPath) -> Result<(), SkipReason> {
        for above in folders_above(volume, path) {
            let Some(folder) = self.folders.get_mut(above) else {
                return Err(SkipReason::UnverifiablePrecondition);
            };
            if folder
                .looked_at
                .is_some_and(|at| crate::rt::since(at) < LOOKED_AT_HOLDS)
            {
                continue;
            }
            let now = way_at(volume, above)
                .await
                .map_err(|_| SkipReason::UnverifiablePrecondition)?;
            if now != folder.way {
                return Err(SkipReason::Drift);
            }
            folder.looked_at = Some(crate::rt::now());
        }
        Ok(())
    }
}

/// Every folder above `path`, up to the volume's root.
fn folders_above<'a>(volume: &'a dyn Volume, path: &'a AppPath) -> impl Iterator<Item = &'a AppPath> {
    std::iter::successors(path.parent(), |above| above.parent()).take_while(|above| *above != volume.root())
}

/// What stands at `folder` right now.
async fn way_at(volume: &dyn Volume, folder: &AppPath) -> Result<Way, VolumeError> {
    match volume.entry_kind(folder).await {
        Ok(EntryKind::Symlink) => Ok(Way::Link(volume.read_link_target(folder).await.ok().flatten())),
        Ok(_) | Err(VolumeError::NotFound(_)) => Ok(Way::Folder),
        Err(e) => Err(e),
    }
}
