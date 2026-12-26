//! Which folders the index has that an arena of it may lack (Decision 12).

use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};

use cmdr_fs::volume::VolumeId;
use cmdr_index::CoverageDimension;

use super::registry_mount_root;
use crate::ignore_poison::IgnorePoison;
use crate::index_host::index;
use crate::search::ground::Folders;

/// By volume, the folders the index didn't cover when its arena was read, or when a search
/// showed what's in them.
///
/// The index can list those folders at any moment, and from then on it answers for
/// them: from an arena that may predate them, which would leave out whole folders
/// with no signal. Only a query over such a folder catches the
/// arena up. Background indexing writes rows constantly on the boot disk, and
/// catching up on all of that would put work in front of every search
/// ([`get_loaded`](super::get_loaded) says why that was removed once already), while
/// the lag it would close is the ordinary index lag search has always had.
static SHOWN_BEYOND: LazyLock<Mutex<HashMap<String, BTreeSet<String>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Record that a search showed what's in `folders`, which this volume's index doesn't cover.
pub(crate) fn mark_shown_beyond(volume_id: &str, folders: &[String]) {
    SHOWN_BEYOND
        .lock_ignore_poison()
        .entry(volume_id.to_string())
        .or_default()
        .extend(folders.iter().cloned());
}

/// The path a whole volume's coverage is asked about.
pub(crate) fn whole_volume(volume_id: &str) -> String {
    registry_mount_root(volume_id).unwrap_or_else(|| "/".to_string())
}

/// Record what the index doesn't cover of a volume whose arena is about to be read.
///
/// ❗ BEFORE the rows are read: a folder listed in between is then marked for nothing, where the
/// other way round it would be neither marked nor in the arena.
pub(super) fn mark_unlisted(volume_id: &str) {
    let whole = whole_volume(volume_id);
    let unlisted = match index().coverage(&VolumeId::from_wire(volume_id), &whole, CoverageDimension::Listing) {
        Ok(map) => map.frontier,
        Err(e) => {
            log::warn!("Search: no coverage answer for '{volume_id}' before its arena is read: {e}");
            vec![whole]
        }
    };
    mark_shown_beyond(volume_id, &unlisted);
}

/// Whether the volume's arena may lack a folder the index has listed since, asked before a search
/// pays for the coverage question.
pub(crate) fn may_lack_a_folder(volume_id: &str) -> bool {
    SHOWN_BEYOND
        .lock_ignore_poison()
        .get(volume_id)
        .is_some_and(|folders| !folders.is_empty())
}

/// Whether the index has listed a folder in `scopes` since it was marked: since the arena was read, or a
/// search showed what's in it. `frontier` is what the index says about them now.
pub(crate) fn was_taken_over(volume_id: &str, scopes: &[String], frontier: &[String]) -> bool {
    let shown = SHOWN_BEYOND.lock_ignore_poison();
    let Some(shown) = shown.get(volume_id) else {
        return false;
    };
    let (scopes, frontier) = (Folders::of(scopes), Folders::of(frontier));
    shown.iter().any(|folder| {
        if scopes.hold(folder) {
            !frontier.hold(folder)
        } else {
            scopes.inside(folder).any(|scope| !frontier.hold(scope))
        }
    })
}

/// The volume's arena has every row the index's answer about `scopes` relies on.
///
/// Only the folders that answer was about are done with, ❌ never all of them: a search
/// of some other folder says nothing about these. What the index still doesn't cover
/// in one was shown as well.
pub(crate) fn note_in_step(volume_id: &str, scopes: &[String], frontier: &[String]) {
    let mut shown = SHOWN_BEYOND.lock_ignore_poison();
    let Some(shown) = shown.get_mut(volume_id) else {
        return;
    };
    let (scopes, frontier) = (Folders::of(scopes), Folders::of(frontier));
    let listed: Vec<String> = shown
        .extract_if(.., |folder| scopes.hold(folder) && !frontier.hold(folder))
        .collect();
    for folder in listed {
        shown.extend(frontier.inside(&folder).cloned());
    }
}

/// The volume's arena and what was read of it are forgotten.
pub(super) fn unmark(volume_id: &str) {
    SHOWN_BEYOND.lock_ignore_poison().remove(volume_id);
}

/// The arenas are dropped, so the next one is loaded with whatever the index has by
/// then. A volume that's still being read (`stays`) goes on showing more than that.
pub(super) fn unmark_all_but(stays: impl Fn(&str) -> bool) {
    let marked: Vec<String> = SHOWN_BEYOND.lock_ignore_poison().keys().cloned().collect();
    for volume_id in marked.iter().filter(|volume_id| !stays(volume_id)) {
        unmark(volume_id);
    }
}
