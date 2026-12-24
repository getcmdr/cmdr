//! The photos the index would read and can't, because their bytes are only in the cloud: how many per
//! folder, per volume. Neither eligible's nor accounted's: such a photo qualifies, and nothing is
//! stored for it, so without a count of its own a folder of them would read as work forever.
//!
//! A photo that was indexed and then freed isn't counted. It keeps its entry, so it IS indexed.
//!
//! The pass fills this, because only a pass asks where each photo's bytes are: a full pass replaces a
//! volume's counts, a live tick those of the folders it walked, and a photo freed under a running pass
//! is added as its read finds out. Counted per folder as the pass goes, ❌ never from a list of paths.
//! Not stored: a restart starts at "unknown", and the launch pass answers within its first moments.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

use crate::media_index::scheduler::enrich::WalkedDirs;

use super::FolderImageCounts;
use super::rollup::build_subtree_rollup;

/// One volume's counts, and their subtree sums once somebody asked for them.
#[derive(Default)]
struct VolumeOnlineOnly {
    counts: Arc<FolderImageCounts>,
    subtree: Option<HashMap<String, u64>>,
}

/// Per volume id. No entry means no pass has asked yet: unknown, ❌ never zero.
static ONLINE_ONLY: LazyLock<Mutex<HashMap<VolumeId, VolumeOnlineOnly>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Replaces a volume's counts with what a full pass found.
pub(crate) fn replace(volume_id: &VolumeId, per_folder: HashMap<String, u64>) {
    let entry = VolumeOnlineOnly {
        counts: Arc::new(totaled(per_folder)),
        subtree: None,
    };
    ONLINE_ONLY.lock_ignore_poison().insert(volume_id.clone(), entry);
}

/// Replaces the counts of exactly the folders a live tick walked. Nothing to patch while the volume
/// has no counts: a few folders' worth would read as the whole drive's.
pub(crate) fn patch_walked_dirs(volume_id: &VolumeId, walked: WalkedDirs<'_>, found: &HashMap<String, u64>) {
    edit(volume_id, |per_folder| {
        for dir in walked.iter() {
            per_folder.remove(dir);
        }
        for (dir, count) in found {
            per_folder.insert(dir.clone(), *count);
        }
    });
}

/// Adds photos a running pass found freed, per folder.
pub(crate) fn add(volume_id: &VolumeId, freed: &HashMap<String, u64>) {
    if freed.is_empty() {
        return;
    }
    edit(volume_id, |per_folder| {
        for (dir, count) in freed {
            *per_folder.entry(dir.clone()).or_default() += count;
        }
    });
}

/// Drops the folders `drop_folder` names: an excluded folder isn't left out for being in the cloud.
pub(crate) fn forget_folders(volume_id: &VolumeId, drop_folder: &dyn Fn(&str) -> bool) {
    edit(volume_id, |per_folder| per_folder.retain(|dir, _| !drop_folder(dir)));
}

/// The volume's counts, or `None` while no pass has asked.
pub(crate) fn cached(volume_id: &VolumeId) -> Option<Arc<FolderImageCounts>> {
    let cache = ONLINE_ONLY.lock_ignore_poison();
    cache.get(volume_id).map(|entry| Arc::clone(&entry.counts))
}

/// Each folder's count over itself and everything below it, or `None` while no pass has asked.
pub(super) fn subtrees(volume_id: &VolumeId, folders: &[String]) -> Vec<Option<u64>> {
    let mut cache = ONLINE_ONLY.lock_ignore_poison();
    let Some(VolumeOnlineOnly { counts, subtree }) = cache.get_mut(volume_id) else {
        return vec![None; folders.len()];
    };
    let rollup = subtree.get_or_insert_with(|| build_subtree_rollup(&counts.per_folder));
    folders
        .iter()
        .map(|folder| Some(rollup.get(folder).copied().unwrap_or(0)))
        .collect()
}

/// Forgets a volume, so a test starts at "no pass has asked".
#[cfg(test)]
pub(crate) fn forget(volume_id: &VolumeId) {
    ONLINE_ONLY.lock_ignore_poison().remove(volume_id);
}

fn edit(volume_id: &VolumeId, change: impl FnOnce(&mut HashMap<String, u64>)) {
    let mut cache = ONLINE_ONLY.lock_ignore_poison();
    if let Some(entry) = cache.get_mut(volume_id) {
        let mut per_folder = std::mem::take(&mut Arc::make_mut(&mut entry.counts).per_folder);
        change(&mut per_folder);
        entry.counts = Arc::new(totaled(per_folder));
        entry.subtree = None;
    }
}

fn totaled(per_folder: HashMap<String, u64>) -> FolderImageCounts {
    FolderImageCounts {
        total: per_folder.values().sum(),
        per_folder,
    }
}

#[cfg(test)]
#[path = "online_only_test.rs"]
mod tests;
