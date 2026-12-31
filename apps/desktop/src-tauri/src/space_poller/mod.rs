//! Live disk-space poller.
//!
//! Polls `Volume::get_live_space_info()` (on macOS, `volumes::live_volume_space`:
//! Finder's free-space figure at mostly `statfs` cost) for the disks the frontend
//! is actively displaying in panes, and emits `volume-space-changed` only when the readout would draw a
//! different figure (`readout.rs`) and the change passes the user's threshold.
//!
//! Keyed by DISK, not volume (#1392): a pane's watch names its folder, and below a mount inside a
//! local volume (a folder mount of `D:` on `C:`, a share's second mount on the boot disk) the key
//! is that mount's (`disk_key.rs`), read off the filesystem. Everywhere else the key is the volume
//! id, so the common case polls exactly as a per-volume poller did: one poll per distinct disk,
//! shared by every pane on it.
//! While the main window is hidden (`main_window_visibility`), it polls only the
//! boot volume, and only while the low-disk-space warning is on, and emits nothing,
//! then catches up the moment the window shows. Warning off and window hidden: it
//! polls nothing.
//!
//! Poll intervals are per-volume-type via `Volume::space_poll_interval()`:
//! local volumes poll every 2 s, network/MTP every 5 s.
//!
//! Also owns the low-disk-space warning: while it's on, a backend-owned watcher on
//! the boot volume (so the check works even when neither pane shows it) feeds
//! a hysteresis detector that emits a `low-disk-space` event on each edge:
//! `is_low: true` when free space crosses below the user-configured percent
//! threshold, `is_low: false` when it recovers above the re-arm margin (so the
//! frontend auto-dismisses the toast). The live free-space numbers shown while
//! the toast is up ride the separate `volume-space-changed` stream, which the
//! boot-volume watcher feeds whenever the readout would change. The poll loop deduplicates by
//! volume id, so a pane watching the boot volume shares the same single
//! `statfs` per tick with the permanent watcher.
//!
//! The drive index asks "is the disk you live on low?" (`index_storage_low`, through
//! `AppHostPolicy`) against its own threshold (`advanced.indexPauseFreeSpacePercent`):
//! below it every volume's index pauses instead of taking the last free space, and
//! resumes past the same 1-point margin (cmdr-reports#100). That answer is ON DEMAND,
//! so the index costs no polling: it reuses the poll loop's boot-volume reading when
//! that's fresh and takes one itself otherwise (`boot_reading.rs`). Both detectors
//! live in `low_space.rs`.

use cmdr_fs::volume::{VolumeId, root_volume_id, root_volume_id_ref};
use log::{debug, warn};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::file_system::volume::DEFAULT_VOLUME_ID;
use crate::file_system::volume::SpaceInfo;
use crate::ignore_poison::IgnorePoison;
use crate::volume_registry::get_volume_manager;

mod boot_reading;
mod disk_key;
mod low_space;
mod readout;

pub use disk_key::SpaceWatch;
pub use low_space::LowDiskSpacePayload;
pub(crate) use low_space::index_storage_low;
pub use readout::FileSizeFormat;

/// Global app handle for emitting events.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Watchers registered by the frontend: watcher_id → (disk key, volume, path).
///
/// The map key is the watcher_id (typically a pane ID like "left" or "right") so
/// each pane has its own independent entry. The poller deduplicates by DISK key
/// (`disk_key.rs`: the volume id, or a mount inside the volume) to poll each disk
/// once per tick, however many panes show it.
static WATCHED: OnceLock<Mutex<HashMap<String, WatchEntry>>> = OnceLock::new();

/// The freshest reading per volume, for [`cached_space`]. Updated on every successful poll.
static LAST_SPACE: LazyLock<Mutex<HashMap<String, SpaceInfo>>> = LazyLock::new(Mutex::default);

/// The last reading that went OUT per volume, what [`should_emit`] compares against.
static LAST_EMITTED: OnceLock<Mutex<HashMap<String, SpaceInfo>>> = OnceLock::new();

/// `appearance.fileSizeFormat` is SI. The readout's digits roll over at different byte counts per
/// base, so the emit gate has to know which one the frontend draws in. Starts at the setting's
/// default (SI) for the stretch before `apply_saved_settings` runs.
static SIZE_FORMAT_SI: AtomicBool = AtomicBool::new(true);

/// Rate limit for the per-emission debug line (the events themselves are never
/// throttled; only the logging is). Per volume, so a churning boot disk can't
/// swallow a NAS's first line.
static SPACE_EMIT_LOG: cmdr_fs::log_rollup::LogRollup = cmdr_fs::log_rollup::LogRollup::new(Duration::from_secs(60));

/// Change threshold in bytes. Updated at runtime from settings.
static THRESHOLD_BYTES: AtomicU64 = AtomicU64::new(1_000_000); // 1 MB default

/// Volumes a reader just started watching, polled on the next tick whatever their cadence.
static DUE_NOW: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Watcher id for the permanent backend-owned boot-volume entry. Lives in the
/// same `WATCHED` map as the pane watchers so the dedup-by-volume-id logic
/// merges it with a pane that happens to show the boot volume.
const LOW_SPACE_BOOT_WATCHER_ID: &str = "low-space:boot";

/// Default poll interval for volumes not registered in VolumeManager.
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Timeout for a single space-info fetch. Prevents a hung mount from stalling
/// all volume polls in the same tick.
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct WatchEntry {
    /// The disk key: what the caches, the emit gate, and `volume-space-changed` go by.
    key: String,
    /// The volume behind a volume key, asked through its `Volume`; `None` for a mount inside a
    /// volume, read straight off the filesystem at `path`.
    volume_id: Option<VolumeId>,
    /// What the figure is read for when no `Volume` answers: the volume's root or the mount's.
    path: String,
}

/// How long resolving a pane folder's disk may take: an in-memory mount-table read.
const WATCH_RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);

/// The last polled space for a volume, if the poller has any.
///
/// A READ of the poll cache, never a fresh `statfs`. That's the point: the MCP
/// resources and the agent's read tools answer "how full is this drive" without
/// a syscall that a hung NAS could park them on for two minutes
/// (`crates/cmdr-tools/CLAUDE.md`: handlers read stores, never the filesystem).
///
/// A volume has an entry once something has read it: any volume a pane shows, the
/// boot volume while the low-disk-space warning is on, and the boot volume whenever
/// the drive index asks whether its disk is low (`index_storage_low`, which takes a
/// reading of its own when the poller's is stale). An entry stays after its watchers
/// go, so it can be old: current while watched, the last known figure otherwise.
/// Never read ⇒ `None`, which callers render as absent rather than as a guessed
/// zero. Widening this means widening what the poller watches, not reaching for
/// `statfs` here.
pub(crate) fn cached_space(volume_id: &VolumeId) -> Option<SpaceInfo> {
    LAST_SPACE.lock_ignore_poison().get(volume_id.as_str()).copied()
}

/// Typed `volume-space-changed` Tauri event. The struct name kebab-cases to the
/// wire event name (`volume-space-changed`) via `tauri_specta::Event`. Both the
/// TS payload type and a typed `events.volumeSpaceChanged.listen(...)` helper are
/// generated into `apps/desktop/src/lib/ipc/bindings.ts`.
///
/// The whole [`SpaceInfo`] rides along rather than two loose numbers, so a volume
/// with no ceiling stays recognizable all the way to the pane's indicator.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeSpaceChanged {
    /// The disk the figure is for: a volume id, or `mount:<root>` for a mount inside a volume
    /// (`SpaceWatch::key`, what `watch_volume_space` answered the pane).
    pub key: String,
    pub space: SpaceInfo,
}

/// Stores the app handle. Call once during setup.
pub fn init(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
    let _ = WATCHED.set(Mutex::new(HashMap::new()));
    let _ = LAST_EMITTED.set(Mutex::new(HashMap::new()));
}

/// Applies `appearance.fileSizeFormat` (at startup and live from Settings).
pub fn set_size_format(format: FileSizeFormat) {
    SIZE_FORMAT_SI.store(format == FileSizeFormat::Si, Ordering::Relaxed);
}

/// `appearance.fileSizeFormat` as it's applied now.
pub(crate) fn size_format() -> FileSizeFormat {
    if SIZE_FORMAT_SI.load(Ordering::Relaxed) {
        FileSizeFormat::Si
    } else {
        FileSizeFormat::Binary
    }
}

/// Seeds the poller's settings from `settings.json` at startup; live changes arrive through the
/// commands below (the settings live-apply rule).
pub fn apply_saved_settings(settings: &crate::settings::loader::Settings) {
    set_threshold_mb(settings.disk_space_change_threshold_mb.unwrap_or(1));
    set_size_format(FileSizeFormat::from_setting(
        settings.appearance_file_size_format.as_deref(),
    ));
    configure_low_disk_space(
        settings.low_disk_space_enabled(),
        settings.low_disk_space_threshold_percent.unwrap_or(5),
    );
    low_space::configure_index_pause(
        settings
            .index_pause_free_space_percent
            .unwrap_or(low_space::DEFAULT_INDEX_PAUSE_PERCENT),
    );
}

/// Updates the threshold from the Settings UI (value in decimal megabytes, 1 MB = 1,000,000 bytes, as its
/// "(MB)" label says).
pub fn set_threshold_mb(mb: u64) {
    THRESHOLD_BYTES.store(mb.saturating_mul(1_000_000), Ordering::Relaxed);
}

/// Applies the low-disk-space warning config (at startup and live from Settings).
///
/// Watches the boot volume only while the warning is on: the drive index takes its
/// own readings on demand ([`index_storage_low`]), so with the warning off and the
/// window hidden nothing polls. Always re-arms the detector: a changed threshold
/// should re-evaluate against the current free space on the next poll.
pub fn configure_low_disk_space(enabled: bool, threshold_percent: u64) {
    low_space::configure(enabled, threshold_percent);
    if enabled {
        watch(LOW_SPACE_BOOT_WATCHER_ID.to_string(), root_volume_id(), "/".to_string());
    } else {
        unwatch(LOW_SPACE_BOOT_WATCHER_ID);
    }
}

/// Registers (or updates) a watcher for live space updates.
///
/// `watcher_id` is typically a pane ID ("left"/"right"). Multiple watchers
/// can watch the same volume without interfering with each other.
///
/// ❗ A new watcher has seen no figure yet, and the poller emits only on CHANGE.
/// So the volume is polled on the next tick, whatever its cadence, and its last
/// emission is forgotten so that reading goes out even if it hasn't moved. A
/// remote volume has no other route to a pane: `get_volume_space` reads the
/// mount table, which an `sftp://` or `webdav://` path isn't in, so a second
/// pane on a volume the first one already showed stayed blank until the free
/// space moved.
pub fn watch(watcher_id: String, volume_id: VolumeId, path: String) {
    watch_entry(
        watcher_id,
        WatchEntry {
            key: volume_id.to_string(),
            volume_id: Some(volume_id),
            path,
        },
    );
}

/// Registers `entry` for `watcher_id`. Only a watcher whose disk CHANGED (or a new one) is due
/// at once with its last emission forgotten: a pane navigating within one disk re-watches on
/// every folder and has already seen that disk's figure.
fn watch_entry(watcher_id: String, entry: WatchEntry) {
    let mut watched = WATCHED.get_or_init(|| Mutex::new(HashMap::new())).lock_ignore_poison();
    let same_disk = watched.get(&watcher_id).is_some_and(|old| old.key == entry.key);
    if !same_disk {
        if let Some(map) = LAST_EMITTED.get() {
            map.lock_ignore_poison().remove(&entry.key);
        }
        DUE_NOW.lock_ignore_poison().insert(entry.key.clone());
    }
    watched.insert(watcher_id, entry);
}

/// The watch for a pane showing `folder` on `volume_id` (rooted at `volume_root`): below a
/// mount inside a LOCAL volume, that mount's disk; else the volume (`disk_key.rs`, #1392). A
/// share, phone, or server keeps its volume key: its figure comes from its `Volume`, and a mount
/// read here would be the OS's view of it.
fn resolve_watch(volume_id: &VolumeId, volume_root: &str, folder: &str) -> SpaceWatch {
    let local = get_volume_manager()
        .get(volume_id)
        .is_some_and(|volume| crate::volumes::is_local_volume(volume.as_ref()));
    let mounts: Vec<String> = match local {
        true => cmdr_local::mounts::list()
            .unwrap_or_default()
            .iter()
            .filter_map(|native| cmdr_fs::app_path::AppPathBuf::from_native(native).ok())
            .map(|app| app.to_text().into_owned())
            .collect(),
        false => Vec::new(),
    };
    disk_key::watch_for(
        volume_id,
        volume_root,
        folder,
        &mounts,
        !crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
    )
}

/// Stops watching. Only removes this watcher's entry; other watchers on the
/// same volume are unaffected.
pub fn unwatch(watcher_id: &str) {
    if let Some(w) = WATCHED.get() {
        w.lock_ignore_poison().remove(watcher_id);
    }
    // Note: we don't clear LAST_SPACE here. Another watcher may still be on
    // the same volume, and clearing the cache would force a spurious re-emit.
}

/// Starts the background poll loop. Call once from setup.
pub fn start() {
    tauri::async_runtime::spawn(async { poll_loop().await });
}

// ── Tauri commands ──────────────────────────────────────────────────────

/// Registers a watcher for live space monitoring of the disk under `folder`, a pane's folder
/// on `volume_id` (rooted at `volume_root`), and answers which disk that is. A pane re-asks on
/// every folder; within one disk that's one in-memory mount-table read and no new poll.
#[tauri::command]
#[specta::specta]
pub async fn watch_volume_space(
    watcher_id: String,
    volume_id: String,
    volume_root: String,
    folder: String,
) -> SpaceWatch {
    let fallback = SpaceWatch {
        key: volume_id.clone(),
        root: volume_root.clone(),
    };
    let volume_id = VolumeId::from_wire(volume_id);
    let watch = cmdr_fs::deadline::blocking_with_timeout(WATCH_RESOLVE_TIMEOUT, fallback, move || {
        resolve_watch(&volume_id, &volume_root, &folder)
    })
    .await;
    let volume_id = (!disk_key::is_mount_key(&watch.key)).then(|| VolumeId::from_wire(watch.key.as_str()));
    watch_entry(
        watcher_id,
        WatchEntry {
            key: watch.key.clone(),
            volume_id,
            path: watch.root.clone(),
        },
    );
    watch
}

/// Stops monitoring for this watcher.
#[tauri::command]
#[specta::specta]
pub fn unwatch_volume_space(watcher_id: String) {
    unwatch(&watcher_id);
}

/// Updates the change threshold at runtime (from settings).
#[tauri::command]
#[specta::specta]
pub fn set_disk_space_threshold(mb: u64) {
    set_threshold_mb(mb);
}

/// Updates the size format the emit gate rounds in (from settings).
#[tauri::command]
#[specta::specta]
pub fn set_disk_space_size_format(format: FileSizeFormat) {
    set_size_format(format);
}

/// Updates the low-disk-space warning config at runtime (from settings).
#[tauri::command]
#[specta::specta]
pub fn set_low_disk_space_config(enabled: bool, threshold_percent: u64) {
    configure_low_disk_space(enabled, threshold_percent);
}

/// Updates the free-space percent below which the drive index pauses (from settings).
#[tauri::command]
#[specta::specta]
pub fn set_index_pause_free_space_percent(percent: u64) {
    low_space::configure_index_pause(percent);
}

/// The core loop. Ticks every second; each volume is polled at its own cadence.
///
/// While the main window is hidden (`main_window_visibility`), nothing is drawn, so the loop polls
/// only what the low-disk-space warning needs (nothing while it's off) and emits nothing. The moment the window shows, it
/// wakes, polls every watched volume at once, and emits whatever the readout would draw differently
/// from the last reading that went out.
async fn poll_loop() {
    let mut tick: u64 = 0;
    let mut visibility = crate::main_window_visibility::subscribe();
    let mut was_visible = crate::main_window_visibility::is_visible();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => tick += 1,
            // A closed channel can't happen (the sender is a static); if it did, fall back to ticking.
            changed = visibility.changed() => if changed.is_err() { tokio::time::sleep(Duration::from_secs(1)).await },
        }
        let visible = crate::main_window_visibility::is_visible();
        let catching_up = visible && !was_visible;
        was_visible = visible;

        // Snapshot the watch list and deduplicate by disk key.
        // Multiple panes on the same disk produce one poll.
        let unique_disks: HashMap<String, (Option<VolumeId>, String)> =
            match WATCHED.get().map(|w| w.lock_ignore_poison()) {
                Some(map) => {
                    let mut deduped = HashMap::new();
                    for entry in map.values() {
                        deduped
                            .entry(entry.key.clone())
                            .or_insert_with(|| (entry.volume_id.clone(), entry.path.clone()));
                    }
                    deduped
                }
                None => continue,
            };

        let manager = get_volume_manager();
        let threshold = THRESHOLD_BYTES.load(Ordering::Relaxed);
        let format = size_format();

        for (key, (volume_id, path)) in unique_disks {
            // Hidden: only the boot volume's low-space warning still has a reader (it's
            // watched only while the warning is on, so an off warning polls nothing).
            if !visible && key != DEFAULT_VOLUME_ID {
                continue;
            }
            // A mount inside a volume has no `Volume` of its own: it's read off the filesystem
            // at the local cadence.
            let volume = volume_id.and_then(|id| manager.get(&id));

            // Determine poll interval from the Volume trait (elegant per-type cadence).
            let interval = volume
                .as_ref()
                .and_then(|v| v.space_poll_interval())
                .unwrap_or(DEFAULT_POLL_INTERVAL);

            let interval_secs = interval.as_secs().max(1);
            let due_now = take_due_now(&key);
            if !catching_up && !due_now && !tick.is_multiple_of(interval_secs) {
                continue;
            }

            // Fetch space with a timeout so a hung mount doesn't stall the entire poll loop.
            // The path read runs on a blocking thread: a `statfs` parked in the kernel inside
            // this future would hold the loop past any timeout.
            let vol_clone = volume.clone();
            let path_clone = path.clone();
            let fetch = async move {
                if let Some(vol) = vol_clone
                    && let Ok(info) = vol.get_live_space_info().await
                {
                    return Some(info);
                }
                tokio::task::spawn_blocking(move || fetch_space_for_path(&path_clone))
                    .await
                    .ok()
                    .flatten()
            };
            let space = match tokio::time::timeout(FETCH_TIMEOUT, fetch).await {
                Ok(Some(s)) => s,
                _ => continue, // timeout or no data: skip this tick
            };

            update_cache(&key, &space);

            // The low-space check sees every fetch, not just the ones that
            // pass the emit gate below: a slow leak smaller than the readout's
            // last digit must still trip the warning. The index's on-demand check
            // reuses the reading instead of taking its own.
            if key == DEFAULT_VOLUME_ID {
                boot_reading::BOOT_READING.record(space, std::time::Instant::now());
                low_space::check_low_space(root_volume_id_ref(), &space);
            }

            // The toast shows the boot volume's free percent to a tenth while the warning is up.
            let toast_up = key == DEFAULT_VOLUME_ID && low_space::toast_up();
            if visible && should_emit(last_emitted(&key).as_ref(), &space, threshold, format, toast_up) {
                record_emitted(&key, &space);
                emit(&key, &space);
            }
        }
    }
}

/// Fetches space info for a filesystem path using the platform API.
/// Used as a fallback when the volume is not registered in VolumeManager.
///
/// Always [`SpaceInfo::Bounded`]: a mounted filesystem has a size.
fn fetch_space_for_path(path: &str) -> Option<SpaceInfo> {
    crate::volumes::live_volume_space(path)
}

/// The one number a reader watches move on this volume, and the number the emit
/// threshold is measured on.
///
/// A bounded volume's story is how much room is LEFT; an unbounded one has no
/// such number, so its story is how much is stored. Both move by the same amount
/// on a write, so one threshold serves both.
fn moving_figure(space: &SpaceInfo) -> u64 {
    space.available_bytes().unwrap_or_else(|| space.used_bytes())
}

/// [`moving_figure`] with the word that says which figure it is, for the log.
fn log_figure(space: &SpaceInfo) -> String {
    match space.available_bytes() {
        Some(available) => format!("{available} avail"),
        None => format!("{} used, no ceiling", space.used_bytes()),
    }
}

/// Whether a fresh reading should reach the frontend, given the last one that did.
///
/// Only when the readout would draw something different ([`readout`]), AND the moving figure
/// moved by the user's `advanced.diskSpaceChangeThreshold`. The readout resolves a drive into
/// about 1,000 steps, so a busy 1 TB disk emits once per gigabyte, not once per 10 MB: a reading
/// below its last digit repaints both status bars for nothing, which was most of the GPU process's
/// idle work. `toast_up`: the low-space toast's tenth-of-a-percent counts too.
///
/// A volume that changed SHAPE (a quota added or lifted between polls) always emits: the two
/// figures aren't comparable, and the pane has a different thing to draw.
fn should_emit(
    last_emitted: Option<&SpaceInfo>,
    new: &SpaceInfo,
    threshold: u64,
    format: FileSizeFormat,
    toast_up: bool,
) -> bool {
    let Some(old) = last_emitted else { return true };
    if old.available_bytes().is_some() != new.available_bytes().is_some() {
        return true;
    }
    if readout::displayed_space(old, format, toast_up) == readout::displayed_space(new, format, toast_up) {
        return false;
    }
    (moving_figure(old) as i64 - moving_figure(new) as i64).unsigned_abs() >= threshold
}

/// The last reading that went out for `key`.
fn last_emitted(key: &str) -> Option<SpaceInfo> {
    LAST_EMITTED.get()?.lock_ignore_poison().get(key).copied()
}

/// Whether a reader is waiting on `key`'s first figure, answered once.
fn take_due_now(key: &str) -> bool {
    DUE_NOW.lock_ignore_poison().remove(key)
}

fn record_emitted(key: &str, space: &SpaceInfo) {
    if let Some(map) = LAST_EMITTED.get() {
        map.lock_ignore_poison().insert(key.to_string(), *space);
    }
}

fn update_cache(key: &str, space: &SpaceInfo) {
    LAST_SPACE.lock_ignore_poison().insert(key.to_string(), *space);
}

fn emit(key: &str, space: &SpaceInfo) {
    let Some(app) = APP_HANDLE.get() else { return };
    let payload = VolumeSpaceChanged {
        key: key.to_string(),
        space: *space,
    };
    // A machine that's building writes past the 1 MB threshold on most 2 s ticks,
    // so this was ~1,000 lines an hour of "the number moved again". Rolled up per
    // volume: the first emission logs at once, then one line a minute carrying how
    // many emissions it stands for and the latest value. What a reader needs from
    // this line is that the stream is flowing and roughly how fast, and the rolled
    // up form says both.
    let moved = log_figure(space);
    // A mount key holds a folder path, which stays out of the log.
    let volume_id = if disk_key::is_mount_key(key) {
        "a mount inside a volume"
    } else {
        key
    };
    if let Some(batch) = SPACE_EMIT_LOG.record(volume_id) {
        if batch.is_rolled_up() {
            debug!(
                "volume-space-changed: {} ×{} in {}s (now {})",
                volume_id,
                batch.count,
                batch.elapsed.as_secs(),
                moved
            );
        } else {
            debug!("volume-space-changed: {} ({})", volume_id, moved);
        }
    }
    if let Err(e) = payload.emit(app) {
        warn!("Failed to emit volume-space-changed: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_emit_gate_rounds_in_si_until_settings_load() {
        assert_eq!(size_format(), FileSizeFormat::Si);
    }

    fn boot_watched() -> bool {
        WATCHED
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock_ignore_poison()
            .contains_key(LOW_SPACE_BOOT_WATCHER_ID)
    }

    /// The index takes its own readings, so an off warning polls nothing (getcmdr/cmdr#1002).
    #[test]
    fn the_boot_volume_is_watched_only_while_the_warning_is_on() {
        configure_low_disk_space(false, 5);
        assert!(!boot_watched(), "warning off: nothing to poll the boot volume for");
        configure_low_disk_space(true, 5);
        assert!(boot_watched(), "warning on: the poller feeds its detector");
        configure_low_disk_space(false, 5);
        assert!(!boot_watched(), "turned off again: unwatched");
    }
}

#[cfg(test)]
mod emit_tests {
    use super::*;
    use cmdr_fs::testing::test_volume_id;

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    const ONE_MB_THRESHOLD: u64 = 1_000_000;

    fn free(available: u64) -> SpaceInfo {
        SpaceInfo::bounded(926 * GIB, available)
    }

    #[test]
    fn a_new_watcher_gets_its_volume_polled_on_the_next_tick_once() {
        let volume = "test:a-new-watcher-is-due";
        assert!(!take_due_now(volume));
        watch("test:pane".to_string(), test_volume_id(volume), "/x".to_string());
        assert!(
            take_due_now(volume),
            "a 60 s cadence would leave the new pane blank for a minute"
        );
        assert!(!take_due_now(volume), "once: after that the volume's own cadence");
    }

    #[test]
    fn a_new_watcher_gets_the_figure_even_when_it_has_not_moved() {
        // ❗ The poller emits on CHANGE, and a second pane on a volume the first one
        // already showed would otherwise wait until the free space moves.
        LAST_EMITTED.get_or_init(|| Mutex::new(HashMap::new()));
        let volume = "test:a-new-watcher-forgets-the-last-emission";
        record_emitted(volume, &free(100 * GIB));
        watch("test:other-pane".to_string(), test_volume_id(volume), "/x".to_string());
        assert_eq!(last_emitted(volume), None);
    }

    fn emits(last: Option<&SpaceInfo>, new: &SpaceInfo, threshold: u64) -> bool {
        should_emit(last, new, threshold, FileSizeFormat::Binary, false)
    }

    /// #1392: a pane re-watches on every folder. Within one disk it has seen the figure, so no
    /// re-poll and no re-emit; moving to another disk is a new watch.
    #[test]
    fn a_rewatch_on_the_same_disk_is_not_a_new_watcher() {
        LAST_EMITTED.get_or_init(|| Mutex::new(HashMap::new()));
        let entry = |key: &str| WatchEntry {
            key: key.to_string(),
            volume_id: None,
            path: "/x".to_string(),
        };
        let pane = "test:rewatch-pane".to_string();
        watch_entry(pane.clone(), entry("mount:/test-rewatch-a"));
        assert!(take_due_now("mount:/test-rewatch-a"));
        record_emitted("mount:/test-rewatch-a", &free(100 * GIB));

        watch_entry(pane.clone(), entry("mount:/test-rewatch-a"));
        assert!(!take_due_now("mount:/test-rewatch-a"), "same disk: its own cadence");
        assert!(last_emitted("mount:/test-rewatch-a").is_some());

        watch_entry(pane, entry("mount:/test-rewatch-b"));
        assert!(take_due_now("mount:/test-rewatch-b"), "another disk: polled at once");
    }

    #[test]
    fn the_first_reading_always_goes_out() {
        assert!(emits(None, &free(261 * GIB), ONE_MB_THRESHOLD));
    }

    #[test]
    fn a_change_the_readout_cannot_show_stays_home() {
        // 261 GB of 926 GB, moving by 300 MiB: past the 1 MB setting, but both read 261 GB, 28%.
        let last = free(261 * GIB + 100 * MIB);
        let new = free(261 * GIB + 400 * MIB);
        assert!(!emits(Some(&last), &new, ONE_MB_THRESHOLD));
    }

    #[test]
    fn a_change_the_readout_shows_goes_out() {
        let last = free(261 * GIB + 205 * MIB);
        let new = free(260 * GIB + 100 * MIB);
        assert!(emits(Some(&last), &new, ONE_MB_THRESHOLD));
    }

    #[test]
    fn the_user_threshold_still_applies_on_top() {
        // The digits move, but the user asked to hear only about 2,000 MB or more.
        let last = free(261 * GIB + 205 * MIB);
        let new = free(260 * GIB + 100 * MIB);
        assert!(!emits(Some(&last), &new, 2000 * ONE_MB_THRESHOLD));
    }

    #[test]
    fn a_volume_that_changed_shape_always_goes_out() {
        let last = SpaceInfo::Unbounded { used_bytes: 64 * MIB };
        let new = SpaceInfo::bounded(GIB, GIB - 64 * MIB);
        assert!(emits(Some(&last), &new, ONE_MB_THRESHOLD));
    }
}
