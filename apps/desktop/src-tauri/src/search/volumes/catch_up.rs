//! Bringing a warm arena up to the rows its index holds now (Decision 12).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use cmdr_fs::volume::VolumeId;

use super::{CANCEL_EPOCH, LoadedVolume, SEARCH_INDICES, VolumeLoad, ensure_volume, get_loaded_raw, load_gate};
use crate::ignore_poison::IgnorePoison;
use crate::index_host::index;
use crate::search::index::catch_up_search_index;
use crate::search::query::to_index_relative;

/// Bring a volume's warm arena up to the rows its index holds now, synchronously.
///
/// For the callers that must NOT be served a snapshot: a search limited to a folder, and
/// a coverage answer whose covered half this arena predates, after a search showed
/// what's in it. Doing it here rather than in the background is the whole point — the
/// answer is only true against an arena that holds every row it calls covered.
///
/// A catch-up appends the rows CREATED since the arena was read
/// ([`catch_up_search_index`]), which is the half a coverage answer depends on:
/// a few milliseconds and a few MB where a rebuild read every row again and held a
/// second copy of the arena through its merge (`search/DETAILS.md` § "Decision 12").
/// A volume that isn't warm any more loads cold, which is newer than any answer.
///
/// The caller drops its own handle to the arena first, or the catch-up has to copy
/// it rather than extend it.
///
/// `asked_at` is when the search asked: an arena somebody else read since then is served
/// as it is. Searches that ask together queue on the gate, and each catch-up behind a
/// search still reading the arena is a whole copy of it, so without this a queue of
/// them took seconds on a big drive (`docs/notes/search-fresh-files-2026-12-25.md`).
pub(crate) fn catch_up_volume(volume_id: &str, asked_at: Instant) -> VolumeLoad {
    let epoch = CANCEL_EPOCH.load(Ordering::Relaxed);
    let gate = load_gate(volume_id);
    let gate_held = gate.lock_ignore_poison();
    if let Some(warm) = get_loaded_raw(volume_id).filter(|warm| warm.read_started_at >= asked_at) {
        return VolumeLoad::Loaded(warm);
    }
    // Out of the map for the length of the catch-up, so the arena is ours to extend.
    // Anyone who wants it meanwhile waits on the gate and gets the caught-up one.
    let Some(stale) = SEARCH_INDICES.lock_ignore_poison().remove(volume_id) else {
        drop(gate_held);
        return ensure_volume(volume_id);
    };

    // Both taken BEFORE the rows, as a load's are (see `load_volume_blocking`).
    let read_started_at = Instant::now();
    let coverage_token = index().coverage_token(&VolumeId::from_wire(volume_id));
    let mut volume = Arc::unwrap_or_clone(stale);
    let appended = match catch_up_search_index(&mut volume.index, &volume.pool) {
        Ok(rows) => rows,
        Err(e) => return VolumeLoad::Failed(format!("catch up '{volume_id}': {e}")),
    };
    volume.coverage_token = coverage_token;
    volume.read_started_at = read_started_at;
    log::debug!(
        "Search index caught up for '{volume_id}': {} created since it was read, took {:?}",
        crate::pluralize::pluralize_with(appended as u64, "row", "rows"),
        read_started_at.elapsed()
    );

    let volume = Arc::new(volume);
    // Dropped while it caught up (the dialog closed): answer this search, but don't
    // put back the RAM the drop just reclaimed.
    if CANCEL_EPOCH.load(Ordering::Relaxed) == epoch {
        SEARCH_INDICES
            .lock_ignore_poison()
            .insert(volume_id.to_string(), Arc::clone(&volume));
    }
    VolumeLoad::Loaded(volume)
}

impl LoadedVolume {
    /// Whether one of a search's canonical scope paths is this volume's own root, which
    /// makes it a search of the whole drive. The dialog's "This volume" and a volume an
    /// agent names without a folder both come as that path, ❌ never as no scope.
    pub(crate) fn is_whole<'a>(&self, mut scopes: impl Iterator<Item = &'a str>) -> bool {
        scopes.any(|scope| to_index_relative(scope, self.mount_root.as_deref()).is_some_and(|path| path == "/"))
    }
}

/// [`ensure_volume`], with every row the index holds now: a warm arena that has fallen
/// behind catches up first ([`catch_up_volume`]). For a search limited to a folder, so
/// it finds a file made a moment ago. `scope` is its folders, each as written beside its
/// canonical form; one that is the volume's own root is a search of the whole drive.
pub(crate) fn ensure_volume_in_step(volume_id: &str, scope: &[(String, String)]) -> VolumeLoad {
    let asked_at = Instant::now();
    let token = index().coverage_token(&VolumeId::from_wire(volume_id));
    let load = ensure_volume(volume_id);
    match &load {
        VolumeLoad::Loaded(volume)
            if !volume.honors(asked_at, &[token])
                && !volume.is_whole(scope.iter().map(|(_, canonical)| canonical.as_str())) => {}
        _ => return load,
    }
    // Our handle goes first, or the catch-up has to copy the arena.
    drop(load);
    catch_up_volume(volume_id, asked_at)
}
