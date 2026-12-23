//! [`LastTry`]: what an undo's retry has to find unchanged. A leaf of its own, since the
//! retries (`in_use.rs`) run the item and the item (`inverse.rs`) asks it.

use cmdr_fs::entry::FileEntry;

use super::super::store::CameHome;

/// What the last try saw of a file whose removal it was refused, which the next one has to
/// find unchanged. A snapshot can be blind to a save at the same size (a row records no date
/// when nothing read it back), and whoever held the file is who would save over it.
#[derive(Debug, Default)]
pub(super) struct LastTry {
    saw: Option<Look>,
    /// The file came home in an earlier try of this round on the spot, and the moved copy
    /// stayed. One from before that is on the unit (`RollbackUnit::came_home`).
    pub(super) came_home: Option<CameHome>,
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
