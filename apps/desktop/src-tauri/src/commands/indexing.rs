//! IPC commands for drive indexing.
//!
//! Thin wrappers around `indexing` module functions, exposed to the frontend via Tauri commands.

use cmdr_fs::volume::{VolumeId, root_volume_id};

use crate::drive_indexing::{self, start_drive_index_as};
use crate::index_host::index;
use cmdr_drives::drive_release::StartKind;
use cmdr_index::{
    EnableIndexingOutcome, IndexDebugStatusResponse, IndexStatusResponse, VolumeIndexStatus, store::DirStats,
};

// These path-based IPC commands act on the local-disk `root` index: the
// index-status, scan, and clear commands resolve the volume internally (here,
// the constant `root`), so the frontend and `bindings.ts` stay path-based. The
// per-drive (volume-carrying) commands live further down.

#[tauri::command]
#[specta::specta]
pub async fn start_drive_index() -> Result<(), String> {
    // Already running: force a fresh full scan (for example, from the debug
    // "Start scan" button). Not running: the first scan IS the rescan.
    index()
        .rescan_volume(&root_volume_id())
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_index_status() -> Result<IndexStatusResponse, String> {
    index().status(&root_volume_id()).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_dir_stats(path: String) -> Result<Option<DirStats>, String> {
    index()
        .dir_stats(&index().volume_id_for_path(&path), &path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_dir_stats_batch(paths: Vec<String>) -> Result<Vec<Option<DirStats>>, String> {
    // One directory's children, so they share a volume: the first path names it.
    let volume_id = paths
        .first()
        .map_or_else(root_volume_id, |path| index().volume_id_for_path(path));
    index().dir_stats_batch(&volume_id, &paths).map_err(|e| e.to_string())
}

/// How much disk every drive's index takes up, in bytes, WAL sidecars included.
///
/// Deliberately not `get_index_status().db_file_size`, which reports the boot
/// disk's live instance and therefore reports nothing at all on a machine where
/// drive indexing is off — the machine most likely to have accumulated index
/// databases it never asked for, since a search walks whatever folder it's
/// pointed at. `0` means there's nothing on disk to clear.
#[tauri::command]
#[specta::specta]
pub async fn get_index_disk_usage() -> Result<u64, String> {
    Ok(index().disk_footprint())
}

/// Delete every drive's index (the settings screen's "Clear index").
///
/// Every volume, not just `root`: a search walks the drive it's pointed at, so
/// the disk this reclaims can belong to a share or an external drive the user
/// never turned indexing on for. Per-drive clearing has its own action
/// ([`forget_drive_index`], from the drive's badge menu). Which folders the user opened
/// stays: that's their data, and an index is a cache.
#[tauri::command]
#[specta::specta]
pub async fn clear_drive_index() -> Result<(), String> {
    // Draining a running volume's writer blocks for up to five seconds each, so
    // it goes on a blocking thread rather than the IPC handler's.
    tauri::async_runtime::spawn_blocking(|| index().forget_all_volumes().map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("Clearing the index didn't finish: {e}"))??;
    crate::search::drop_all_indices();
    Ok(())
}

/// Extended debug status for the debug window (dev only).
#[tauri::command]
#[specta::specta]
pub async fn get_index_debug_status() -> Result<IndexDebugStatusResponse, String> {
    index().debug_status(&root_volume_id()).map_err(|e| e.to_string())
}

/// Per-volume index status keyed by volume id (the per-drive badge surface).
///
/// The dropdown renders one badge per drive ROW, and the FE identifies drives by
/// `volume.id` (`"root"`, `smb-…`, `mtp-…`), not by a path. A not-indexed volume
/// reports `enabled: false`, `freshness: None` (gray).
#[tauri::command]
#[specta::specta]
pub async fn get_volume_index_status_by_id(volume_id: String) -> Result<VolumeIndexStatus, String> {
    Ok(index().volume_status(&VolumeId::from_wire(volume_id)))
}

/// Apply the master drive-indexing switch (`indexing.enabled`), live.
///
/// The master switch gates EVERY drive, not only the boot disk: off stops every
/// running index (an SMB/MTP/local-external one included) and blocks every later
/// start, including the autonomous SMB reconnect resume. On restores the drives
/// whose PER-DRIVE intent says they should index, and only those: a drive the user
/// never turned on, or explicitly turned off, stays off. Neither direction writes
/// per-drive intent, so the choice survives any number of master toggles.
#[tauri::command]
#[specta::specta]
pub async fn set_indexing_enabled(enabled: bool) -> Result<(), String> {
    // Move the gate FIRST in both directions: on, so the starts below pass it; off,
    // so a concurrent reconnect resume can't slip in behind the stop sweep.
    index().set_indexing_enabled(enabled);
    if enabled {
        for volume_id in index().drives_to_resume() {
            // Each drive routes through the normal per-drive enable, so its own gate
            // (the direct-smb2 upgrade, MTP device presence) still applies. A refusal
            // is expected here (a share that's offline right now) and only logged;
            // the reconnect resume picks it up when the drive comes back. A drive
            // that's leaving is skipped at once rather than waited out.
            match start_drive_index_as(volume_id.clone(), StartKind::MasterResume).await {
                Ok(EnableIndexingOutcome::Started) => {}
                Ok(other) => log::info!("set_indexing_enabled: '{volume_id}' not resumed: {other:?}"),
                Err(e) => log::warn!("set_indexing_enabled: resuming '{volume_id}' failed: {e}"),
            }
        }
    }
    Ok(())
}

/// Apply the user's FDA decision: clear the gate, start the cloud drive and MTP
/// watchers (deferred at launch, MTP's to avoid the MacDroid File Provider prompt
/// during onboarding), and start the indexer.
///
/// Four things happen at the gate boundary:
/// 1. Clear the FDA-pending atomic (`crate::fda_gate::open`) so subsequent code
///    paths can run normally. The deny path runs in the same process; the allow path restarts the
///    app, which re-enters `setup()` and sets the atomic via the OS probe.
/// 2. Start watching for cloud drives (`volumes/cloud_watch.rs`). It takes note of the ones there
///    are and asks for no volume list, for the reason below.
/// 3. Start the MTP hotplug watcher. MTP is opt-in per device; the watcher itself doesn't trigger
///    TCC.
/// 4. Start the drive indexer. On the Deny path this is what surfaces the "individual Allow/Deny
///    prompts" the user signed up for by denying FDA: the scan walks protected folders, macOS fires
///    one TCC popup per folder, the user grants or denies each. Folders that get denied stay
///    unindexed (size shows as `<dir>`); the rest get indexed normally.
///
/// A gate that was closed also skipped launch's cloud drives, so opening it registers them
/// (`volume_discovery::open_disk_access_gate`).
///
/// **No proactive `volumes-changed` re-emission without the grant.** Emitting here would
/// refire every per-folder TCC prompt at once via NSWorkspace icon
/// resolution, on TOP of the per-folder prompts the indexer is already
/// generating. The sidebar keeps the icon-less favorites it got during
/// onboarding; the next listing-driven flow refreshes them naturally. With the grant (macOS
/// answered after launch had gone on without it) no prompt can come, so the list is published
/// again, now with the cloud drives.
///
/// At app launch the gate is closed whenever the OS reports FDA as not granted and the
/// user hasn't answered Deny (`crate::fda_gate::is_fda_pending`), which skips indexing
/// (see `should_auto_start_indexing`) among the rest.
///
/// Two frontend callers, both meaning "nobody is being asked about FDA right now":
/// step 1's Deny button, so the indexer starts within the same session, and
/// `routes/(main)/startup-gates.ts` on a launch that reaches the explorer without
/// showing the wizard at all. The "Allow" path needs neither: the user restarts the
/// app, and the launch-time gate passes via the OS check.
///
/// Idempotent: a no-op when indexing is already running or initializing, and the MTP
/// watcher starts at most once per process.
#[tauri::command]
#[specta::specta]
pub async fn start_indexing_after_fda_decision() -> Result<(), String> {
    // Its own task: an indexer start never waits for a wedged cloud folder.
    drop(crate::volume_discovery::open_disk_access_gate(|| {
        // Only with the grant: see "No proactive `volumes-changed`" above. macOS may still not have
        // answered: the frontend goes on without it after a few seconds.
        crate::permissions::once_full_disk_access_is_granted(crate::volume_broadcast::emit_volumes_changed);
    }));
    crate::volume_broadcast::keep_watching_cloud_drives();
    // Disk access is the wake loop's second gate, and it caches the answer.
    cmdr_agent::wake::refresh_readiness();

    crate::mtp::start_mtp_watcher();

    index()
        .start_volume(&root_volume_id())
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ── Per-drive enable / disable / rescan (the per-drive badge menu) ───
//
// These are the typed, per-volume controls the freshness UX drives: "Turn on
// indexing for this drive", "Turn off indexing for this drive", and "Rescan
// now". Thin pass-throughs to `crate::drive_indexing`, which the `indexing` tool
// calls too (smart backend / thin frontend). SMB enable is FDA-independent by design (network paths aren't
// TCC-protected) and triggers the direct-smb2 upgrade when needed, surfacing a
// TYPED `DriveIndexRefusal` on refusal.

/// Turn on indexing for a specific drive.
///
/// - `root` (local disk): starts the local indexer (same as `start_drive_index`,
///   FDA-gated at launch elsewhere; an explicit user enable here is honored).
/// - An SMB volume: gates on a direct smb2 connection, upgrading from `os_mount`
///   if needed, then scans over the `Volume` trait. A refusal (upgrade failed,
///   credentials needed, disconnected) returns `Refused { reason }` so the UI
///   classifies it by typed variant. FDA-independent.
///
/// Idempotent: a no-op (`Started`) if the drive's index is already active.
///
/// Through the drive-release gate: while an unmount of the drive is pending or
/// Cmdr's eject of it is in flight, the enable waits it out, and answers
/// `DriveLeaving` if the drive leaves or the wait runs out.
#[tauri::command]
#[specta::specta]
pub async fn enable_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    let volume_id = VolumeId::from_wire(volume_id);
    drive_indexing::enable_drive_index(volume_id).await
}

/// Turn off indexing for a specific drive.
///
/// Stops the scan and watcher and removes the volume's registry instance (so its
/// badge goes gray / not-indexed), but PRESERVES the DB on disk, so re-enabling
/// can resume rather than rescan from scratch. Also persists a sticky
/// `user_disabled` marker so a later SMB reconnect doesn't auto-resume what the
/// user turned off (`disable_drive_index_persist_intent`); re-enabling clears it,
/// "Forget this drive" deletes the whole DB. Local `root` disable/enable still
/// works (don't break it). A no-op if the drive isn't indexed.
///
/// Through the drive-release gate, so it has the last word: it runs once a start
/// in flight returns, and no resume recorded before it brings the drive back.
#[tauri::command]
#[specta::specta]
pub async fn disable_drive_index(volume_id: String) -> Result<(), String> {
    let volume_id = VolumeId::from_wire(volume_id);
    drive_indexing::disable_drive_index(volume_id).await
}

/// Forget a drive's index entirely: stop it, DELETE its index DB and the
/// folder-importance DB that scores it (each with its WAL/SHM sidecars), and
/// drop its registry instance, so its badge goes gray and a future enable does a
/// clean fresh scan rather than resuming a stale DB. How often the user opened its
/// folders goes too, since this is the user forgetting the drive. The media index stays.
///
/// This is the per-volume sibling of `clear_drive_index` (which clears every volume):
/// the user-facing "forget this drive" action for an external (SMB/MTP) index
/// that's accumulating on disk. Unlike `disable_drive_index` (which preserves the
/// DB for a fast resume), forget reclaims the disk. A no-op if not indexed. Since
/// removal drops the instance, a Stale badge transitions to gray (not a dangling
/// Stale) automatically — `get_freshness` returns `None` once the key is gone.
#[tauri::command]
#[specta::specta]
pub async fn forget_drive_index(volume_id: String) -> Result<(), String> {
    let volume_id = VolumeId::from_wire(volume_id);
    drive_indexing::forget_drive(volume_id).await
}

/// Force a fresh full rescan of a drive (the menu's "Rescan now").
///
/// - An ALREADY-active drive: kicks off a fresh full scan (Stale ⇒ Scanning ⇒
///   Fresh on clean completion), truncating and rebuilding its index.
/// - A drive that's NOT active (e.g. a persisted Stale index loaded on launch but
///   never re-enabled this session): start it, then the same scan
///   (`Index::rescan_volume`). Returns the typed refusal if a start's gate blocks it.
#[tauri::command]
#[specta::specta]
pub async fn rescan_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    let volume_id = VolumeId::from_wire(volume_id);
    drive_indexing::rescan_drive_index(volume_id).await
}
