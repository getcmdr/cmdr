//! Reading a warm arena again whole: when catch-ups can't make up for what it lacks, and how.

#[cfg(test)]
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::{LazyLock, Mutex};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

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
///
/// ❌ Nor right after the last one ([`REST`]). A folder's walk beside live changes saves rows out of order
/// too, with no scan running, and a build on a big boot disk keeps doing it.
pub(crate) fn owes_a_whole_read(volume_id: &str, arena: &LoadedVolume, tokens: &[CoverageToken]) -> bool {
    if arena.rests_until.is_some_and(|until| Instant::now() < until) {
        return false;
    }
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

/// How long a volume rests after a whole read, in times what the read took: a tenth of the time at
/// most goes into them, whoever keeps saving rows out of order.
const REST: u32 = 10;

/// Have the volume's warm arena be one that took this long to read again whole, just now.
#[cfg(test)]
pub(crate) fn whole_read_took_for_test(volume_id: &str, took: Duration) {
    let mut arenas = SEARCH_INDICES.lock_ignore_poison();
    let slot = arenas.get_mut(volume_id).expect("a warm arena");
    let mut volume = LoadedVolume::clone(slot);
    volume.rests_until = Some(Instant::now() + took * REST);
    *slot = Arc::new(volume);
}

/// Load a warm volume again and put it in the place of the arena there is, unless that was dropped
/// meanwhile. ❗ Under the volume's load gate, with room for one more arena.
pub(super) fn read_whole_again(volume_id: &str, dirs: &SearchDirs) -> VolumeLoad {
    let cancel = Arc::new(AtomicBool::new(false));
    LOADING
        .lock_ignore_poison()
        .insert(volume_id.to_string(), cancel.clone());
    let started = Instant::now();
    let mut outcome = load_volume_blocking(volume_id, dirs, &cancel);
    if let VolumeLoad::Loaded(volume) = &mut outcome
        && let Some(fresh) = Arc::get_mut(volume)
    {
        fresh.rests_until = Some(Instant::now() + started.elapsed() * REST);
    }
    LOADING.lock_ignore_poison().remove(volume_id);
    if let VolumeLoad::Loaded(volume) = &outcome
        && let Some(slot) = SEARCH_INDICES.lock_ignore_poison().get_mut(volume_id)
    {
        *slot = Arc::clone(volume);
    }
    outcome
}
