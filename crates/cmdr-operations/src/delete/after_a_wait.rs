//! Whether a volume delete's paths still run through folders, after it stood still.
//!
//! The walk lists everything first and then deletes by path. While it's paused, or waits for its
//! server to come back, a folder on the way can become a link, and the same path then names a
//! file in another folder. So from the first wait on, each folder is asked about once more
//! before anything in it goes. A delete that never waited asks nothing twice.
//!
//! Through the mount of a share the walk couldn't tell a link from a folder at all, and the person
//! said to go on. What the mount gives away (`share_links.rs`) still stops the delete there.

use std::collections::HashSet;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::types::WriteOperationError;
use crate::share_links::is_given_away;
use crate::transfer::volume::{PathRole, failed_path_text, map_volume_error};

/// The folders one delete goes through, and what it knows of them since it last stood still.
pub(super) struct FoldersOnTheWay {
    /// The session the walk ran on (`Volume::connection_generation`).
    session: Option<u64>,
    waited: bool,
    /// Asked since the last wait, and still folders.
    sure: HashSet<AppPathBuf>,
}

impl FoldersOnTheWay {
    /// As the walk left them, on the session it ran on.
    pub(super) fn walked(volume: &dyn Volume) -> Self {
        Self {
            session: volume.connection_generation(),
            waited: false,
            sure: HashSet::new(),
        }
    }

    /// The delete stood still: whatever it knew is old.
    pub(super) fn note_a_wait(&mut self) {
        self.waited = true;
        self.sure.clear();
    }

    /// Settles that `path` still leads where the walk found it, asking only after a wait and only
    /// where listings may call a link a folder.
    ///
    /// # Errors
    ///
    /// `SourceChanged`, naming the folder on the way that's a link by now, and whatever the server
    /// answered instead: ❌ never read as "still a folder".
    pub(super) async fn still_lead_to(
        &mut self,
        runtime: &Runtime,
        volume: &dyn Volume,
        sources: &[AppPathBuf],
        path: &AppPath,
    ) -> Result<(), WriteOperationError> {
        let session = volume.connection_generation();
        if session != self.session {
            self.session = session;
            self.note_a_wait();
        }
        // A mount marks no link and gives some away, so each folder is asked about once.
        let mounted = volume.local_path().is_some();
        if !mounted && (!self.waited || volume.backend_kind().listings_mark_links()) {
            return Ok(());
        }
        let mut unsure: Vec<AppPathBuf> = Vec::new();
        let mut at = path;
        // Up to the selected item, whose own way there is the person's.
        while !sources.iter().any(|source| **source == *at) {
            let Some(folder) = at.parent() else { break };
            if self.sure.contains(folder) {
                break;
            }
            unsure.push(folder.to_owned());
            at = folder;
        }
        // From the top: below a link, every answer is the target's.
        for folder in unsure.into_iter().rev() {
            if mounted {
                if is_given_away(runtime, volume, &folder).await {
                    let path = failed_path_text(&folder);
                    return Err(WriteOperationError::LinkActsOnTarget { path });
                }
                self.sure.insert(folder);
                continue;
            }
            match volume.entry_kind(&folder).await {
                Ok(EntryKind::Directory) => {
                    self.sure.insert(folder);
                }
                // The item went with its folder, which its own delete settles.
                Err(VolumeError::NotFound(_)) => return Ok(()),
                Ok(EntryKind::Symlink | EntryKind::File) => {
                    return Err(WriteOperationError::SourceChanged {
                        path: failed_path_text(&folder),
                    });
                }
                Err(error) => return Err(map_volume_error(&failed_path_text(&folder), PathRole::Source, error)),
            }
        }
        Ok(())
    }
}
