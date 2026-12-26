//! Persistent, user-editable favorites store (`favorites.json`).
//!
//! An ordered list of `{ id, path, name }` favorites that the frontend's favorites menu (⌃D)
//! renders. The store is the single source of truth: it replaces the previously hardcoded four
//! favorites (`/Applications`, `~/Desktop`, `~/Documents`, `~/Downloads`).
//!
//! ## Seed-once via file presence
//!
//! On first launch (file absent) we write the four defaults, computed from `dirs::home_dir()`. Every
//! launch after that reads the file verbatim and NEVER re-injects defaults. An emptied list stays
//! empty. Existing beta users (data dir present, no `favorites.json` yet) get the four seeded on the
//! first launch after the update, with no regression.
//!
//! ## Design notes (mirrors `go_to_path/history.rs` and `install_id.rs`)
//!
//! - In-memory `Mutex<FavoritesStore>` loaded lazily from disk via `OnceLock`.
//! - The data dir is resolved WITHOUT an `AppHandle` (mirroring `install_id.rs`): `CMDR_DATA_DIR` if
//!   set, else the OS default for the bundle id. This is load-bearing: `get_favorites()` (the read
//!   path, in `crates/cmdr-volumes/src/discovery/mod.rs`) is sync and has no `AppHandle`, so the accessors must stay no-arg.
//! - Read and written through `crate::state_recovery::{read_state_file, write_state_file}`: an atomic
//!   temp-then-rename write, and never one over a file that is there but did not load.
//! - `id` is a stable random UUID minted on add, NEVER derived from the path: paths can repeat across
//!   a rename, and a user can re-add a path they removed, so the id must outlive the path string.
//! - `add` dedups by normalized path: re-adding an existing path moves it to the end (keeps its id),
//!   so the user's existing label and position context isn't silently dropped.
//! - Schema-versioned: an unreadable file, a parse error, or a version mismatch sets the file aside and starts
//!   fresh, so a stray hand-edit can't break the menu forever.
//! - The disk file is never locked across an `.await`; the in-memory mutex guard is always dropped
//!   before any `fs` call.

use crate::config;
use crate::ignore_poison::IgnorePoison;
use crate::state_recovery;
use crate::state_recovery::unsaved::SavedList;

use super::letters;
use super::model::{CURRENT_SCHEMA_VERSION, FavoritesStore};
pub use super::model::{Favorite, FavoriteVolume};
use cmdr_fs::volume::app_paths::{path_under, rebase};
use cmdr_fs::volume::path_grammar::{PathFlavor, app_spelling};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

/// Filename inside `{app_data_dir}/`.
const FAVORITES_FILE_NAME: &str = "favorites.json";

/// Tri-state cache: `None` until the first access loads (and lazily seeds) from disk.
static CACHE: OnceLock<Mutex<Option<FavoritesStore>>> = OnceLock::new();

/// Serializes the disk read-modify-write cycle so concurrent commands can't clobber each other.
static DISK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn cache() -> &'static Mutex<Option<FavoritesStore>> {
    CACHE.get_or_init(|| Mutex::new(None))
}

fn disk_lock() -> &'static Mutex<()> {
    DISK_LOCK.get_or_init(|| Mutex::new(()))
}

/// For a test process on its way out: lets a load or save that's under way finish, waiting up to
/// `patience`, then keeps every later one off the disk for good. A volume listing seeds the store
/// on a thread nobody joins, and working out the defaults takes long enough for that thread to
/// write after the exit cleanup removed the folder (`test_support::process_scratch_dir`).
#[cfg(test)]
pub(crate) fn stop_disk_access_for_exit(patience: std::time::Duration) {
    use std::sync::TryLockError;

    let started = std::time::Instant::now();
    loop {
        match disk_lock().try_lock() {
            Ok(guard) => return std::mem::forget(guard),
            // A failed test's panic poisoned it, and the process is ending anyway.
            Err(TryLockError::Poisoned(poisoned)) => return std::mem::forget(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if started.elapsed() >= patience => return,
            // allowed-test-sleep: std's mutex has no timed lock, and an exit can't wait forever
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
}

// ---------------------------------------------------------------------------
// Default seed
// ---------------------------------------------------------------------------

/// The favorites seeded on first launch (file absent). Computed from `dirs::home_dir()`.
///
/// Which folders, and what each is called, is the OS's answer (`platform::default_seed`).
fn default_favorites() -> Vec<Favorite> {
    let home = dirs::home_dir().unwrap_or_default();

    super::platform::default_seed(&home)
        .into_iter()
        .map(|(path, name, _letter)| Favorite {
            id: new_id(),
            // The app path (`C:/Users/…` on Windows), which the location resolver and the panes
            // read: a native `C:\Users\…` resolves to no volume.
            path: app_spelling(&path.to_string_lossy(), PathFlavor::HOST),
            name: name.to_string(),
            shortcut: None,
            // The first listing claims them (boot volume), so the seed stays syscall-free.
            volume: None,
        })
        .collect()
}

/// The default letters for this machine's rows (`letters.rs`): the seeded favorites' by their
/// app path, the drives' and the Servers row's by volume id.
fn default_letters() -> letters::DefaultLetters {
    let home = dirs::home_dir().unwrap_or_default();
    letters::DefaultLetters {
        favorites: super::platform::default_seed(&home)
            .into_iter()
            .map(|(path, _name, letter)| (app_spelling(&path.to_string_lossy(), PathFlavor::HOST), letter))
            .collect(),
        volumes: super::platform::default_volume_letters(),
    }
}

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

/// Derives a display label from a path: the last component, falling back to the full path when there
/// isn't one (for example `/`).
fn name_from_path(path: &str) -> String {
    crate::app_text::last_name(path).unwrap_or_else(|| path.to_string())
}

/// Normalizes a path for dedup comparison: strips a single trailing separator (but never the root
/// `/`). Case-sensitivity is a known limitation, same as `go_to_path/history.rs`: on
/// case-insensitive APFS `/Users/x/Foo` and `/Users/x/foo` compare unequal. Worst case is a
/// duplicate-looking row.
fn normalize_for_dedup(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

// ---------------------------------------------------------------------------
// Pure core (testable without disk or an AppHandle)
// ---------------------------------------------------------------------------

/// Whether `favorite` and an add of `path` on `volume` name the same folder.
///
/// By `(volume id, path under its root)` when both know their volume, so one share mounted at
/// `/Volumes/testshare` and later at `/Volumes/testshare-1` is one favorite. Otherwise by normalized path,
/// which is how a legacy entry (no volume yet) meets its own re-add.
fn is_same_folder(favorite: &Favorite, path: &str, volume: Option<&FavoriteVolume>) -> bool {
    if let (Some(known), Some(added)) = (favorite.volume.as_ref(), volume)
        && let (Some(known_under), Some(added_under)) =
            (path_under(&favorite.path, &known.root), path_under(path, &added.root))
    {
        return known.id == added.id && known_under == added_under;
    }
    normalize_for_dedup(&favorite.path) == normalize_for_dedup(path)
}

/// Adds a favorite, deduping by [`is_same_folder`]. A re-add moves the existing entry to the end,
/// applies an explicit `name` override when given, keeps its id, and takes the add's `path` and
/// `volume` when it names one (the volume's root and name may have moved since). Returns the id of
/// the affected entry.
fn add_to_store(
    store: &mut FavoritesStore,
    path: &str,
    name: Option<String>,
    volume: Option<FavoriteVolume>,
) -> String {
    if let Some(pos) = store
        .favorites
        .iter()
        .position(|f| is_same_folder(f, path, volume.as_ref()))
    {
        let mut existing = store.favorites.remove(pos);
        if let Some(name) = name {
            existing.name = name;
        }
        if volume.is_some() {
            existing.path = path.to_string();
            existing.volume = volume;
        }
        let id = existing.id.clone();
        store.favorites.push(existing);
        return id;
    }

    let id = new_id();
    let label = name.unwrap_or_else(|| name_from_path(path));
    store.favorites.push(Favorite {
        id: id.clone(),
        path: path.to_string(),
        name: label,
        shortcut: None,
        volume,
    });
    id
}

/// Fills in the volume of each favorite a claim names, ❗ only where it's still `None`: a volume
/// already there came from the user's own add or an earlier claim, and a claim is only the
/// listing's best reading. Returns whether anything changed.
fn claim_in_store(store: &mut FavoritesStore, claims: &[(String, FavoriteVolume)]) -> bool {
    let mut changed = false;
    for (id, volume) in claims {
        if let Some(favorite) = store.favorites.iter_mut().find(|f| &f.id == id && f.volume.is_none()) {
            favorite.volume = Some(volume.clone());
            changed = true;
        }
    }
    changed
}

/// Points every favorite on a saved server that moved to its new address
/// (`network/server_move.rs`): a favorite on a moved place takes the place's new volume (id and
/// name), and every root and path spelled under `old_prefix` is respelled under `new_prefix`, by
/// whole segments. A legacy entry with no volume yet moves its path too, so the claim pass finds the
/// place at its new address. The favorite's own id, label, shortcut, and position stay. Returns
/// whether anything changed.
fn follow_server_move_in_store(
    store: &mut FavoritesStore,
    old_prefix: &str,
    new_prefix: &str,
    moved: &[(String, FavoriteVolume)],
) -> bool {
    let mut changed = false;
    for (old_id, place) in moved {
        changed |= letters::follow_volume_id(store, old_id, &place.id);
    }
    for favorite in &mut store.favorites {
        if let Some(path) = rebase(&favorite.path, old_prefix, new_prefix) {
            favorite.path = path;
            changed = true;
        }
        let Some(volume) = favorite.volume.as_mut() else {
            continue;
        };
        if let Some((_, place)) = moved.iter().find(|(old_id, _)| *old_id == volume.id) {
            let root = rebase(&volume.root, old_prefix, new_prefix).unwrap_or_else(|| place.root.clone());
            *volume = FavoriteVolume { root, ..place.clone() };
            changed = true;
        }
    }
    changed
}

/// Points every favorite on the SMB share `old_id` at the share's new volume, once the first mount
/// at its server's new address reported its id (`smb_move_landing`): the volume is replaced, and the
/// path is rebased from the favorite's own root onto the new one. Returns whether anything changed.
///
/// ❗ By volume id, ❌ never by path prefix: a share's paths are OS paths under its mount point, and
/// another server's same-named share may have taken the old mount point meanwhile.
fn follow_share_move_in_store(store: &mut FavoritesStore, old_id: &str, moved: &FavoriteVolume) -> bool {
    let mut changed = letters::follow_volume_id(store, old_id, &moved.id);
    for favorite in &mut store.favorites {
        let Some(volume) = favorite.volume.as_mut().filter(|volume| volume.id == old_id) else {
            continue;
        };
        if let Some(path) = rebase(&favorite.path, &volume.root, &moved.root) {
            favorite.path = path;
        }
        *volume = moved.clone();
        changed = true;
    }
    changed
}

/// Removes a favorite by id. Returns `true` if an entry was removed.
fn remove_from_store(store: &mut FavoritesStore, id: &str) -> bool {
    let before = store.favorites.len();
    store.favorites.retain(|f| f.id != id);
    store.favorites.len() != before
}

/// Renames a favorite by id. Returns `true` if the entry was found.
fn rename_in_store(store: &mut FavoritesStore, id: &str, name: &str) -> bool {
    if let Some(f) = store.favorites.iter_mut().find(|f| f.id == id) {
        f.name = name.to_string();
        true
    } else {
        false
    }
}

/// Reorders the favorites to match `ordered_ids`. Ids not present in the store are ignored; favorites
/// whose ids are missing from `ordered_ids` are appended in their current relative order, so a
/// partial/stale order from the frontend never drops an entry.
fn reorder_store(store: &mut FavoritesStore, ordered_ids: &[String]) {
    let mut remaining: Vec<Favorite> = std::mem::take(&mut store.favorites);
    let mut reordered: Vec<Favorite> = Vec::with_capacity(remaining.len());
    for id in ordered_ids {
        if let Some(pos) = remaining.iter().position(|f| &f.id == id) {
            reordered.push(remaining.remove(pos));
        }
    }
    // Append any favorites not named in `ordered_ids`, preserving their order.
    reordered.extend(remaining);
    store.favorites = reordered;
}

// ---------------------------------------------------------------------------
// Disk I/O (mirrors `go_to_path/history.rs`)
// ---------------------------------------------------------------------------

/// Resolves the favorites file path without an `AppHandle`.
fn favorites_path() -> PathBuf {
    config::standalone_app_data_dir()
        .unwrap_or_default()
        .join(FAVORITES_FILE_NAME)
}

fn cleanup_tmp_file(path: &Path) {
    let tmp = path.with_extension("json.tmp");
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
}

/// Reads the store from disk. Returns `None` when the file is absent (the signal to seed). A file
/// that can't be read or parsed, or carries a schema version this build doesn't know, is set aside
/// (`crate::state_recovery::read_state_file`) and reads as a fresh default store: present is not
/// "first launch", so the defaults stay out. When the set-aside can't happen, the file stays and
/// [`write_store_to_path`] refuses to write over it for the session.
fn read_store_from_path(path: &Path) -> Option<FavoritesStore> {
    cleanup_tmp_file(path);
    let read =
        state_recovery::read_state_file(
            path,
            state_recovery::StateFile::Favorites,
            |bytes| match serde_json::from_slice::<FavoritesStore>(bytes) {
                Ok(store) if store.schema_version == CURRENT_SCHEMA_VERSION => Ok(store),
                Ok(store) => Err(format!(
                    "schema version {}, expected {CURRENT_SCHEMA_VERSION}",
                    store.schema_version
                )),
                Err(e) => Err(e.to_string()),
            },
        );
    match read {
        state_recovery::StateRead::Missing => None,
        read => Some(read.into_value().unwrap_or_default()),
    }
}

/// A write that doesn't land is logged and reaches the person through the unsaved-list notice,
/// with "Try again" (`state_recovery::unsaved`).
fn write_store_to_path(path: &Path, store: &FavoritesStore) -> Result<(), state_recovery::unsaved::UnsavedReason> {
    state_recovery::unsaved::save_list(path, SavedList::Favorites, store)
}

// ---------------------------------------------------------------------------
// Cache + seed-once
// ---------------------------------------------------------------------------

/// Loads the store into the cache if not loaded yet, seeding the four defaults to disk when the file
/// is absent. Returns a clone of the loaded favorites. Holds the disk lock across the read-and-seed
/// so two concurrent first-access callers can't both seed.
fn load_or_seed() -> Vec<Favorite> {
    {
        let guard = cache().lock_ignore_poison();
        if let Some(store) = guard.as_ref() {
            return store.favorites.clone();
        }
    }

    let path = favorites_path();
    let _disk_guard = disk_lock().lock_ignore_poison();

    // Re-check under the disk lock in case another thread seeded while we waited.
    {
        let guard = cache().lock_ignore_poison();
        if let Some(store) = guard.as_ref() {
            return store.favorites.clone();
        }
    }

    let (mut store, seeded) = match read_store_from_path(&path) {
        Some(store) => (store, false),
        // First launch: seed the default favorites.
        None => (
            FavoritesStore {
                favorites: default_favorites(),
                ..FavoritesStore::default()
            },
            true,
        ),
    };
    // Its own step, ❌ not part of the seed: an existing store meets a new set of defaults here
    // once, and only free letters on letterless rows land (`letters.rs`).
    let lettered = letters::apply_default_letters(&mut store, &default_letters());
    if seeded || lettered {
        match state_recovery::unsaved::save_seeded_list(&path, SavedList::Favorites, &store) {
            Err(e) => {
                log::warn!(target: "favorites::store", "Couldn't write the seeded favorites or default letters: {e:?}")
            }
            Ok(()) if seeded => {
                log::info!(target: "favorites::store", "Seeded {} default favorites", store.favorites.len());
            }
            Ok(()) => log::info!(target: "favorites::store", "Offered the default picker letters"),
        }
    }

    let favorites = store.favorites.clone();
    *cache().lock_ignore_poison() = Some(store);
    favorites
}

/// Which favorites gesture a [`StoreChange::Gesture`] is, for analytics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FavoriteAction {
    Added,
    Removed,
    Renamed,
    Reordered,
    ShortcutChanged,
}

impl FavoriteAction {
    fn as_token(self) -> &'static str {
        match self {
            FavoriteAction::Added => "added",
            FavoriteAction::Removed => "removed",
            FavoriteAction::Renamed => "renamed",
            FavoriteAction::Reordered => "reordered",
            FavoriteAction::ShortcutChanged => "shortcut_changed",
        }
    }
}

/// What a [`mutate_and_persist`] call is. A required parameter, so a new mutation can't be added
/// without deciding whether it's something the user did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreChange {
    /// The user changed their list: reported as `favorite_changed`.
    Gesture(FavoriteAction),
    /// The listing filled in a legacy entry's volume (`claim_volumes`): bookkeeping, ❌ not a
    /// gesture, so it reports nothing.
    Claimed,
    /// A saved server moved to a new address and its favorites followed
    /// (`follow_server_move`): the person edited a server, ❌ not their list.
    FollowedServerMove,
    /// A row that isn't a favorite got or lost its picker letter (`set_volume_shortcut`): the
    /// person edited a drive or a server row, ❌ not their favorites.
    VolumeLetter,
}

impl StoreChange {
    /// The `favorite_changed` action this change reports, or `None` for one that reports nothing.
    fn analytics_action(self) -> Option<FavoriteAction> {
        match self {
            Self::Gesture(action) => Some(action),
            Self::Claimed | Self::FollowedServerMove | Self::VolumeLetter => None,
        }
    }
}

/// Applies a mutation to the cached store and persists it. The `mutate` closure runs under the cache
/// lock and returns whether the change is worth persisting (so a no-op skips the disk write).
fn mutate_and_persist<F>(change: StoreChange, mutate: F)
where
    F: FnOnce(&mut FavoritesStore) -> bool,
{
    // Make sure the store is loaded (and seeded) before mutating.
    // allowed-discarded-outcome: called for the seed side effect only; the list itself is read back under the cache lock below.
    load_or_seed();

    let snapshot = {
        let mut guard = cache().lock_ignore_poison();
        let store = guard.get_or_insert_with(FavoritesStore::default);
        store.schema_version = CURRENT_SCHEMA_VERSION;
        if !mutate(store) {
            return; // No-op: skip the disk write.
        }
        store.clone()
    };

    // Reported from here, past the no-op guard, so a remove of an id that isn't
    // there (or a rename to the name it already has) doesn't inflate the count.
    // The list SIZE rides along bucketed, because "do people keep favorites?" is
    // answered by how many they end up with, not by how often they touch the list.
    // Never a path or a label: both are the user's own text.
    if let Some(action) = change.analytics_action() {
        crate::analytics::events::capture(
            "favorite_changed",
            serde_json::json!({
                "action": action.as_token(),
                "favorites": crate::analytics::item_count_bucket(snapshot.favorites.len()),
            }),
        );
    }

    let path = favorites_path();
    let _disk_guard = disk_lock().lock_ignore_poison();
    if let Err(e) = write_store_to_path(&path, &snapshot) {
        log::warn!(target: "favorites::store", "Couldn't write favorites: {e:?}");
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Returns the favorites in order, seeding the defaults on first access if the file is absent.
pub fn list() -> Vec<Favorite> {
    load_or_seed()
}

/// The favorites the in-memory cache already holds, without touching disk and without
/// ever waiting for a lock.
///
/// `None` means there is no answer RIGHT NOW: the cache is still cold, or another
/// thread is inside a mutation. Both are the caller's cue to offer nothing. ❗ Never
/// fall back to [`list`] on a `None`: that seeds the file on a cold cache and takes
/// the disk lock behind it, which is exactly what this exists to avoid.
///
/// Written for the Dock tile menu, which AppKit builds on the main thread while the
/// Dock waits on the answer. Rationale and the rest of that contract:
/// `../dock/menu/DETAILS.md`. That menu is the only caller, and only macOS has a Dock,
/// so this is gated the same way `mod dock` is: without the gate it's dead code on Linux
/// and `-D unused` fails the build there.
#[cfg(target_os = "macos")]
pub fn list_cached() -> Option<Vec<Favorite>> {
    let guard = match cache().try_lock() {
        Ok(guard) => guard,
        // Poisoned: some other thread panicked mid-mutation. The store is a plain value
        // holder, so the list it left behind is still the best answer there is — the
        // same call `lock_ignore_poison` makes everywhere else in this file.
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    guard.as_ref().map(|store| store.favorites.clone())
}

/// Adds a favorite for `path` on `volume` (the add gate's answer), deduping by the same folder on
/// the same volume (a re-add moves the existing entry to the end). When `name` is `None`, the label
/// defaults to the path's filename.
pub fn add(path: &str, name: Option<String>, volume: FavoriteVolume) {
    mutate_and_persist(StoreChange::Gesture(FavoriteAction::Added), |store| {
        // allowed-discarded-outcome: nobody consumes the new id; both callers answer with `()`.
        add_to_store(store, path, name, Some(volume));
        true
    });
}

/// Removes a favorite by id. No-op when the id isn't present.
pub fn remove(id: &str) {
    mutate_and_persist(StoreChange::Gesture(FavoriteAction::Removed), |store| {
        remove_from_store(store, id)
    });
}

/// Renames a favorite by id. No-op when the id isn't present.
pub fn rename(id: &str, name: &str) {
    mutate_and_persist(StoreChange::Gesture(FavoriteAction::Renamed), |store| {
        rename_in_store(store, id, name)
    });
}

/// Sets or clears the picker letter of a row that isn't a favorite, by volume id. Reusing a letter
/// transfers it from its previous owner, favorite or not (`letters.rs`).
pub fn set_volume_shortcut(volume_id: &str, shortcut: Option<&str>) {
    mutate_and_persist(StoreChange::VolumeLetter, |store| {
        letters::set_volume_letter(store, volume_id, shortcut)
    });
}

/// Frees the picker letters of rows gone for good, by volume id: a forgotten saved server's places.
/// ❌ Never for a place that's only disconnected; it keeps its letter (`letters.rs`).
pub fn forget_volume_letters(volume_ids: &[String]) {
    mutate_and_persist(StoreChange::VolumeLetter, |store| {
        letters::forget_volume_letters(store, volume_ids)
    });
}

/// Every picker row's letter, keyed by row id: `fav-<id>` for a favorite, the volume id for the
/// rest. What the listing publishes beside its rows.
pub fn row_shortcuts() -> BTreeMap<String, String> {
    load_or_seed();
    cache()
        .lock_ignore_poison()
        .as_ref()
        .map(letters::row_letters)
        .unwrap_or_default()
}

/// Every picker row's letter (`row_shortcuts`), read off the async runtime: the first read of a
/// session may load `favorites.json`. A read that doesn't finish publishes no letters this once;
/// the next listing carries them.
pub(crate) async fn published_row_shortcuts() -> BTreeMap<String, String> {
    tauri::async_runtime::spawn_blocking(row_shortcuts)
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: "favorites::letters", "Couldn't read the picker letters: {e}");
            BTreeMap::new()
        })
}

/// Sets or clears a favorite's picker letter. Reusing a letter transfers it from its previous
/// owner, favorite or not (`letters.rs`).
pub fn set_shortcut(id: &str, shortcut: Option<&str>) {
    mutate_and_persist(StoreChange::Gesture(FavoriteAction::ShortcutChanged), |store| {
        letters::set_favorite_letter(store, id, shortcut)
    });
}

/// Reorders the favorites to match `ordered_ids`. Unknown ids are ignored; favorites missing from the
/// list are appended in their current order.
pub fn reorder(ordered_ids: &[String]) {
    mutate_and_persist(StoreChange::Gesture(FavoriteAction::Reordered), |store| {
        reorder_store(store, ordered_ids);
        true
    });
}

/// Records which volume each named legacy favorite (`volume: None`) lives on, as the listing's
/// reach pass read it (`super::reach`). Fills `None` only, ❌ never overwrites; reports nothing to
/// analytics and emits no `volumes-changed`, because the published row already shows the claimed
/// facts.
///
/// ❗ Writes a file, so the listing calls it off its own path (`spawn_blocking`).
pub fn claim_volumes(claims: &[(String, FavoriteVolume)]) {
    mutate_and_persist(StoreChange::Claimed, |store| claim_in_store(store, claims));
}

/// Follows a saved server to its new address: every favorite on one of its places (`moved`: the
/// old volume id, and the place's new volume) re-keys, and every path spelled under `old_prefix`
/// is respelled under `new_prefix`. Reports nothing to analytics; the caller emits
/// `volumes-changed` with the rest of the move.
pub fn follow_server_move(old_prefix: &str, new_prefix: &str, moved: &[(String, FavoriteVolume)]) {
    mutate_and_persist(StoreChange::FollowedServerMove, |store| {
        follow_server_move_in_store(store, old_prefix, new_prefix, moved)
    });
}

/// Persists [`follow_share_move_in_store`]: an SMB share whose server moved, at its first mount
/// there. Reports nothing to analytics, like [`follow_server_move`].
pub fn follow_share_move(old_id: &str, moved: &FavoriteVolume) {
    mutate_and_persist(StoreChange::FollowedServerMove, |store| {
        follow_share_move_in_store(store, old_id, moved)
    });
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
