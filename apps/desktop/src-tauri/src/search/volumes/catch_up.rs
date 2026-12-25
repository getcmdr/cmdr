//! Bringing a warm arena up to the rows its index holds now (Decision 12).

use std::sync::Arc;
use std::time::{Duration, Instant};

use cmdr_fs::volume::VolumeId;

use super::live_arenas::{self, LiveArena, PATIENCE};
use super::{LoadedVolume, SEARCH_INDICES, VolumeLoad, ensure_volume, get_loaded_raw, load_gate};
use crate::ignore_poison::IgnorePoison;
use crate::index_host::index;
use crate::search::index::{SearchIndex, read_created_rows};
use crate::search::query::to_index_relative;

/// Bring a volume's warm arena up to the rows its index holds now, synchronously.
///
/// For the callers that must NOT be served a snapshot: a search limited to a folder, and
/// a coverage answer whose covered half this arena predates, after a search showed
/// what's in it. Doing it here rather than in the background is the whole point — the
/// answer is only true against an arena that holds every row it calls covered.
///
/// A catch-up appends the rows CREATED since the arena was read
/// ([`read_created_rows`]), which is the half a coverage answer depends on:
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
///
/// **One copy at a time**: while a search still reads the arena before this one, the next copy
/// waits for it ([`live_arenas`]). Whoever queued meanwhile is then served by one catch-up.
/// After [`PATIENCE`] the arena is served as it is, and `honors` says it's behind.
pub(crate) fn catch_up_volume(volume_id: &str, asked_at: Instant) -> VolumeLoad {
    catch_up_within(volume_id, asked_at, PATIENCE)
}

pub(super) fn catch_up_within(volume_id: &str, asked_at: Instant, patience: Duration) -> VolumeLoad {
    let gate = load_gate(volume_id);
    let gate_held = gate.lock_ignore_poison();
    loop {
        let Some(warm) = get_loaded_raw(volume_id) else {
            drop(gate_held);
            return ensure_volume(volume_id);
        };
        if warm.read_started_at >= asked_at {
            return VolumeLoad::Loaded(warm);
        }

        // Both taken BEFORE the rows, as a load's are (see `load_volume_blocking`).
        let read_started_at = Instant::now();
        let coverage_token = index().coverage_token(&VolumeId::from_wire(volume_id));
        let created = match read_created_rows(&warm.index, &warm.pool) {
            Ok(created) => created,
            Err(e) => return VolumeLoad::Failed(format!("catch up '{volume_id}': {e}")),
        };
        let rows = created.len();
        let caught_up = |how: &str| {
            log::debug!(
                "Search index caught up for '{volume_id}' {how}: {} created since it was read, took {:?}",
                crate::pluralize::pluralize_with(rows as u64, "row", "rows"),
                read_started_at.elapsed()
            );
        };

        // In place where nobody is reading it and it has room. In the map all the while: a
        // search of the whole drive is served from it without a wait.
        drop(warm);
        if let Some(volume) = SEARCH_INDICES.lock_ignore_poison().get_mut(volume_id)
            && let Some(owned) = Arc::get_mut(volume)
            && (rows == 0 || Arc::get_mut(&mut owned.index).is_some_and(|arena| arena.has_room(&created)))
        {
            SearchIndex::append_created(&mut owned.index, created);
            owned.coverage_token = coverage_token;
            owned.read_started_at = read_started_at;
            caught_up("in place");
            return VolumeLoad::Loaded(Arc::clone(volume));
        }

        if rows > 0 && !live_arenas::has_room(volume_id) {
            if live_arenas::wait_for_room(volume_id, patience.saturating_sub(asked_at.elapsed())) {
                // Read again: rows were created during the wait, for whoever queued in it.
                continue;
            }
            log::warn!("Search index of '{volume_id}' not caught up, other searches keep reading two arenas of it");
            if let Some(warm) = get_loaded_raw(volume_id) {
                return VolumeLoad::Loaded(warm);
            }
            continue;
        }

        // A copy, which leaves whoever reads the old one theirs. Without a new row there's
        // nothing to copy, and both share the rows.
        let Some(warm) = get_loaded_raw(volume_id) else {
            continue;
        };
        let mut volume = LoadedVolume::clone(&warm);
        if rows > 0 {
            volume.live = LiveArena::new(volume_id);
            SearchIndex::append_created(&mut volume.index, created);
        }
        drop(warm);
        volume.coverage_token = coverage_token;
        volume.read_started_at = read_started_at;
        caught_up("beside its readers");

        let volume = Arc::new(volume);
        // Dropped while it caught up (the dialog closed): answer this search, but don't
        // put back the RAM the drop just reclaimed.
        if let Some(slot) = SEARCH_INDICES.lock_ignore_poison().get_mut(volume_id) {
            *slot = Arc::clone(&volume);
        }
        return VolumeLoad::Loaded(volume);
    }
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
