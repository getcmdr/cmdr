//! [`LastTry`]: what an undo's retry has to find unchanged. A leaf of its own, since the
//! retries (`in_use.rs`) run the item and the item (`inverse.rs`) asks it.

use cmdr_fs::entry::FileEntry;

use std::sync::Arc;

use cmdr_fs::volume::Volume;

use super::super::store::CameHome;
use super::runner::HalfMoved;

/// What the last try saw of a file whose removal it was refused, which the next one has to
/// find unchanged. A snapshot can be blind to a save at the same size (a row records no date
/// when nothing read it back), and whoever held the file is who would save over it.
#[derive(Default)]
pub(super) struct LastTry {
    saw: Option<Look>,
    /// The file came home in an earlier try of this round on the spot, and the moved copy
    /// stayed. One from before that is on the unit (`RollbackUnit::came_home`).
    pub(super) came_home: Option<CameHome>,
    /// Whether the item's moved copy may wait for a flush it shares (`home_group.rs`). ❗ Whoever
    /// says yes takes [`Self::waiting`].
    pub(super) may_wait: bool,
    /// The file is home in this try, and its moved copy waits.
    pub(super) waiting: Option<WaitingCopy>,
}

/// A file that's home and its moved copy, on the very volumes it went between: a drive that was
/// connected again since is another one, whose flush says nothing about this file.
pub(super) struct WaitingCopy {
    pub(super) from: Arc<dyn Volume>,
    pub(super) home: Arc<dyn Volume>,
    pub(super) half: Box<HalfMoved>,
}

/// One live file. Whole seconds, so a server that rounds the date it was given can't pass for
/// an edit.
#[derive(Debug, PartialEq, Eq)]
struct Look {
    size: Option<u64>,
    modified_at: Option<u64>,
    inode: Option<u64>,
}

impl LastTry {
    /// No try yet, of an item whose moved copy may wait for a shared flush or not.
    pub(super) fn whose_copy_may_wait(may_wait: bool) -> Self {
        Self {
            may_wait,
            ..Self::default()
        }
    }

    /// Whether `live` is the file the last try saw, or there was none. Notes it for the next.
    pub(super) fn saw_the_same(&mut self, live: &FileEntry) -> bool {
        let now = Look {
            size: live.size,
            modified_at: live.modified_at,
            inode: live.inode,
        };
        let same = self.saw.as_ref().is_none_or(|before| *before == now);
        self.saw = Some(now);
        same
    }
}
