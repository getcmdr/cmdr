//! Reading a warm arena again whole: when catch-ups can't make up for what it lacks, and how.

#[cfg(test)]
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::{LazyLock, Mutex};

use cmdr_fs::volume::VolumeId;
use cmdr_index::CoverageToken;

use super::{LOADING, LoadedVolume, SEARCH_INDICES, SearchDirs, VolumeLoad, load_volume_blocking};
use crate::ignore_poison::IgnorePoison;
use crate::index_host::index;

/// Whether this arena can lack a row for good, with `tokens` the index's own: rows landed below its
/// highest id since it was read whole, and a catch-up reads only the ones above. The one thing left
/// is to read it whole, once.
///
/// ❌ Not while the index is scanning the volume. Its parallel walkers do this all the time, so every
/// key typed would read the whole drive again; a search goes on with the catch-up until the scan is over
/// (`search/DETAILS.md` § "Decision 12").
pub(crate) fn owes_a_whole_read(volume_id: &str, arena: &LoadedVolume, tokens: &[CoverageToken]) -> bool {
    let lacks_rows = tokens
        .iter()
        .any(|token| !token.only_grew_upward_since(&arena.read_whole_at));
    lacks_rows && !scan_is_running(volume_id)
}

/// Whether the index is scanning the volume, the pauses between the pieces of a first scan included.
fn scan_is_running(volume_id: &str) -> bool {
    #[cfg(test)]
    if SCANNING_FOR_TEST.lock_ignore_poison().contains(volume_id) {
        return true;
    }
    index()
        .status(&VolumeId::from_wire(volume_id))
        .is_ok_and(|status| status.scanning)
}

#[cfg(test)]
static SCANNING_FOR_TEST: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Have the volume read as being scanned until the guard goes.
#[cfg(test)]
pub(crate) fn scan_running_for_test(volume_id: &str) -> ScanForTest {
    SCANNING_FOR_TEST.lock_ignore_poison().insert(volume_id.to_string());
    ScanForTest(volume_id.to_string())
}

#[cfg(test)]
pub(crate) struct ScanForTest(String);

#[cfg(test)]
impl Drop for ScanForTest {
    fn drop(&mut self) {
        SCANNING_FOR_TEST.lock_ignore_poison().remove(&self.0);
    }
}

/// Load a warm volume again and put it in the place of the arena there is, unless that was dropped
/// meanwhile. ❗ Under the volume's load gate, with room for one more arena.
pub(super) fn read_whole_again(volume_id: &str, dirs: &SearchDirs) -> VolumeLoad {
    let cancel = Arc::new(AtomicBool::new(false));
    LOADING
        .lock_ignore_poison()
        .insert(volume_id.to_string(), cancel.clone());
    let outcome = load_volume_blocking(volume_id, dirs, &cancel);
    LOADING.lock_ignore_poison().remove(volume_id);
    if let VolumeLoad::Loaded(volume) = &outcome
        && let Some(slot) = SEARCH_INDICES.lock_ignore_poison().get_mut(volume_id)
    {
        *slot = Arc::clone(volume);
    }
    outcome
}
