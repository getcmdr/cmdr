//! Volume list broadcast, cross-platform.
//!
//! Provides a single `emit_volumes_changed()` function that computes the full
//! volume list (local + MTP) and emits a `volumes-changed` Tauri event.
//! All volume-list consumers (volume selector, DualPaneExplorer) subscribe to
//! this one event instead of juggling multiple separate events.
//!
//! A 150ms debounce coalesces rapid events (e.g. multiple mounts in quick
//! succession, or MTP connect immediately after USB hotplug).
//!
//! Server rows never wait on local mount discovery: a round whose discovery is
//! late emits the cached local part beside fresh rows first
//! (`discovery_pending: true`), then again when discovery lands. See `round.rs`.

#[cfg(test)]
use crate::ignore_poison::IgnorePoison;
use crate::volume_listing::{self, LocationInfo};
use log::{debug, error};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::AppHandle;
use tauri_specta::Event;

/// Global app handle for emitting events.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Generation counter for debounce. Each call to `emit_volumes_changed()` bumps
/// the counter; the spawned task only emits if its generation is still current.
/// This ensures late-arriving triggers always produce an emission with fresh data.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Debounce window: events within this window are coalesced into one emission.
const DEBOUNCE_MS: u64 = 150;

/// Timeout for listing local volumes. If `list_locations()` takes longer (for example,
/// a hung mount, or a saturated blocking pool the listing can't get a thread from), we
/// emit the LAST GOOD list with `timed_out: true` — see [`round::LocalSnapshot`].
const LIST_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a broadcast waits for local discovery before publishing without it.
///
/// Past this, the round publishes the cached local snapshot beside FRESH server,
/// device, and registry rows (`discovery_pending: true`), then publishes again when
/// discovery lands. A healthy listing beats it, so the common case stays one event.
const PROVISIONAL_AFTER: Duration = Duration::from_millis(100);

/// The one broadcaster every `volumes-changed` goes through.
static BROADCASTER: Broadcaster = Broadcaster::new();

/// Stores the app handle for later use. Call once during app setup.
pub fn init(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
}

/// Has a cloud drive set up or removed from here on publish a fresh list, once the Full Disk Access
/// question is answered. Call whenever it may have become possible; it returns at once.
pub(crate) fn keep_watching_cloud_drives() {
    crate::volumes::cloud_watch::keep_watching(crate::fda_gate::is_fda_pending_runtime(), emit_volumes_changed);
}

/// Schedules a `volumes-changed` event emission with debouncing.
///
/// Can be called from any thread. Multiple rapid calls within the debounce
/// window result in a single emission after the window expires. The last
/// call always wins: a late trigger re-bumps the generation so the pending
/// task emits fresh data.
pub fn emit_volumes_changed() {
    use std::sync::atomic::Ordering;

    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    debug!("volumes-changed requested (generation {})", generation);

    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
        // Only emit if no newer request arrived during the sleep
        if GENERATION.load(Ordering::SeqCst) == generation {
            do_emit().await;
        } else {
            debug!("volumes-changed skipped (generation {} superseded)", generation);
        }
    });
}

/// How many `volumes-changed` broadcasts have been REQUESTED so far.
///
/// Test-only, and a REQUEST count rather than an emission count: the emission
/// needs a running app, and what a cell about a pin or a forget cares about is
/// that the republish was asked for at all. Without it, "the switcher never
/// learns the row left" is a silent regression.
#[cfg(test)]
pub(crate) fn volumes_changed_requests() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

/// The `VolumeUnmounted` events emitted so far, each paired with the
/// `volumes-changed` generation that was current when it went out.
///
/// Test-only, and it records the GENERATION rather than a timestamp because that
/// is what the ordering rule is about: a gone event stamped with the generation
/// from before a forget proves the redirect went out ahead of the republish, and
/// no sleep can make that flaky.
#[cfg(test)]
static VOLUMES_GONE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// The last `VolumeUnmounted` this process emitted, as `(volume_id, generation)`.
#[cfg(test)]
pub(crate) fn last_volume_gone() -> Option<(String, u64)> {
    VOLUMES_GONE.lock_ignore_poison().last().cloned()
}

/// The lock every cell that READS or BUMPS the two recorders above must hold for
/// its whole body.
///
/// ❗ `GENERATION` and `VOLUMES_GONE` are process-global, and the cells about
/// ordering assert on an EXACT generation ("the gone event went out before
/// anything asked for a republish") or on "nothing was announced". A sibling cell
/// forgetting or pinning in parallel bumps one and appends to the other, so under
/// a thread-per-test runner those assertions read a neighbour's work. Same shape
/// as `crates/cmdr-ui-state/src/terminal_ops.rs`'s ring lock.
///
/// ❗ `pnpm check` will never catch a miss here: nextest is process-per-test, so
/// each cell gets its own recorders. A bare `cargo test --lib commands::servers`
/// is the run that fails, a few times in ten.
#[cfg(test)]
pub(crate) fn recorder_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock_ignore_poison()
}

/// Tauri command: triggers a fresh `volumes-changed` broadcast.
/// The result arrives via the event, not as a return value.
/// Used by the frontend retry button when the initial listing timed out.
#[tauri::command]
#[specta::specta]
pub fn refresh_volumes() {
    emit_volumes_changed_now();
}

/// Emits immediately, bypassing debounce. Used for the initial startup emission.
pub fn emit_volumes_changed_now() {
    tauri::async_runtime::spawn(async {
        do_emit().await;
    });
}

/// Typed `volumes-changed` Tauri event. The struct name kebab-cases to the wire
/// event name (`volumes-changed`) via `tauri_specta::Event`. The TS payload type
/// and a typed `events.volumesChanged.listen(...)` helper are generated into
/// `apps/desktop/src/lib/ipc/bindings.ts`.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumesChanged {
    /// The full volume list (local + MTP).
    pub data: Vec<LocationInfo>,
    /// Whether the latest finished local listing timed out, so the local part is
    /// the last complete list standing in (some volumes may be missing).
    pub timed_out: bool,
    /// Whether a local discovery is still running, so the local part is the cached
    /// snapshot and another `volumes-changed` follows. Server, device, and registry
    /// rows are fresh either way.
    ///
    /// ❗ Like `timed_out`, it means "don't retire anything by its absence from the
    /// local part". Unlike it, it's no verdict on the listing: the UI keeps its
    /// "may be missing" state and a pending retry until a non-pending event.
    pub discovery_pending: bool,
    /// The location picker's letters by row id: `fav-<id>` for a favorite, the volume id for
    /// every other row, the Servers row's `network` included (`favorites/letters.rs`). A map
    /// beside the rows, ❌ not a field on them: the Servers row is the frontend's own, and a
    /// saved place keeps its letter while no row stands for it.
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

/// Typed `volume-mounted` Tauri event (per-volume, carries the mount path).
/// Emitted by both the macOS (`NSWorkspace`) and Linux (`/proc/mounts` + GVFS)
/// watchers. The struct name kebab-cases to `volume-mounted`.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeMounted {
    /// The volume path (like "/Volumes/MyDrive").
    pub volume_path: String,
}

/// Typed `volume-unmounted` Tauri event: one volume is gone, go home if you are
/// standing on it. `DualPaneExplorer` listens and redirects both panes.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeUnmounted {
    /// The volume path (like "/Volumes/MyDrive").
    pub volume_path: String,
    /// The volume's id, set only when the volume itself is gone: every pane on it
    /// moves. `None` says only `volume_path` went, so only a pane under it moves:
    /// a promoted volume keeps serving from another mount, and a Windows share
    /// whose mapped letter went keeps its UNC root (#1492). The one exception: another
    /// share is at that letter by now, so the id of the one that left says whose panes move.
    ///
    /// ❗ The id is what the consumer acts on when set, because a "Forget server"
    /// takes the row out of the store and a path lookup would then find nothing.
    pub volume_id: Option<String>,
    /// Why it left. The panes say so only for one that went by itself.
    pub cause: DepartureCause,
}

/// Typed `volume-root-changed` Tauri event: a volume's root, its start folder, or
/// both moved, and the registry already serves the new root. Two causes, named by
/// [`RootChangeKind`]: saving an edit to a CONNECTED place, or a mounted drive
/// being renamed.
///
/// Every path is an APP path (`sftp://test_user_1@testnas.local:22/srv/data`, `/Volumes/New`),
/// and a landing is where opening the place lands: its start folder, else its root.
/// Emitted only when the root or the landing actually moved. What a pane does with
/// it: `network/DETAILS.md` § "Editing a connected place".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeRootChanged {
    /// The place's volume id, which an edit never changes.
    pub volume_id: String,
    /// The root the place had until this edit.
    pub old_root: String,
    /// The root it has now.
    pub new_root: String,
    /// Where opening the place landed until this edit.
    pub old_landing: String,
    /// Where it lands now.
    pub new_landing: String,
    /// Why it moved, which decides where a path inside the old root goes.
    pub kind: RootChangeKind,
}

/// Why a volume's root moved, which decides where a path inside the old root goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RootChangeKind {
    /// Someone edited a saved place: the new root is a different folder, so a path
    /// inside the old one has no counterpart under it and goes to the new landing.
    Edited,
    /// The same tree is reached at a new root (a renamed drive): a path inside the
    /// old root keeps its place under the new one.
    Moved,
}

/// Typed `server-place-moved` Tauri event: a saved server moved to a new address,
/// so its places have new volume ids and every app path on them a new prefix.
///
/// Emitted once the stores, the secret, and the favorites already name the new
/// address, and BEFORE the old session is dropped, so a pane standing on the old
/// id follows to the new one instead of being sent home. What the panes do with
/// it: `apps/desktop/src/lib/file-explorer/pane/navigate/server-move-follow.ts`. Why it's
/// not a `volume-root-changed`: that event keeps the id, and a move is exactly an
/// id change. The move itself: `server_move.rs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlaceMoved {
    /// The prefix every app path on these places carried until the move
    /// (`sftp://test_user_1@testnas.local:22`).
    pub old_prefix: String,
    /// The prefix they carry now.
    pub new_prefix: String,
    /// Every place that moved: one for SFTP and WebDAV, each of an account's for S3.
    pub places: Vec<MovedPlace>,
}

/// One place of a [`ServerPlaceMoved`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MovedPlace {
    /// The id the place had. May equal `new_volume_id`: a WebDAV URL that moved
    /// only its scheme or path keeps the host, port, and account the id is minted from.
    pub old_volume_id: String,
    /// The id it has now.
    pub new_volume_id: String,
    /// Its root, as an app path under the new prefix.
    pub new_root: String,
    /// Where opening it lands: its start folder, else its root.
    pub new_landing: String,
    /// What it's called now.
    pub name: String,
    /// How live the place is at its new id: `None` for a place the move left `saved`
    /// (an SFTP, WebDAV, or S3 move drops the session, so the pane dials it there).
    /// An SMB share's move completes at its first MOUNT at the new address, so its new
    /// id is already live and a pane following it must not dial it again.
    pub connection_state: Option<cmdr_fs::volume::ConnectionState>,
}

/// The `ServerPlaceMoved` events emitted so far. Test-only.
#[cfg(test)]
static SERVER_PLACES_MOVED: Mutex<Vec<ServerPlaceMoved>> = Mutex::new(Vec::new());

/// Every `ServerPlaceMoved` this process emitted whose old prefix is `old_prefix`.
#[cfg(test)]
pub(crate) fn server_moves_from(old_prefix: &str) -> Vec<ServerPlaceMoved> {
    SERVER_PLACES_MOVED
        .lock_ignore_poison()
        .iter()
        .filter(|moved| moved.old_prefix == old_prefix)
        .cloned()
        .collect()
}

/// Tells the panes a saved server moved, so every tab, remembered path, and
/// history entry on its places follows. Not debounced.
pub fn emit_server_place_moved(moved: ServerPlaceMoved) {
    #[cfg(test)]
    SERVER_PLACES_MOVED.lock_ignore_poison().push(moved.clone());
    let Some(app) = APP_HANDLE.get() else {
        // No app in a unit test; the recording above is what a cell reads.
        return;
    };
    if let Err(e) = moved.emit(app) {
        error!("Failed to emit server-place-moved: {e}");
    }
}

/// Typed `server-forgotten` Tauri event: a saved SMB server was forgotten, so the
/// places it had are gone from the panes' memory too.
///
/// Without it, the folder a pane last used on one of its shares outlived Forget: the
/// server added again opened its share deep inside that folder, and Servers reopened
/// its share list. What the panes do with it:
/// `apps/desktop/src/lib/file-explorer/pane/navigate/server-forget-follow.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ServerForgotten {
    /// The server's own id and every saved share's place id.
    pub volume_ids: Vec<String>,
    /// The server's share-list paths on the `network` volume (`smb://testnas`), one per
    /// name it lists under.
    pub share_list_paths: Vec<String>,
}

/// Tells the panes a saved server was forgotten, so their remembered paths on its
/// places go too. Not debounced.
pub fn emit_server_forgotten(forgotten: ServerForgotten) {
    let Some(app) = APP_HANDLE.get() else {
        // No app in a unit test.
        return;
    };
    if let Err(e) = forgotten.emit(app) {
        error!("Failed to emit server-forgotten: {e}");
    }
}

/// The action vocabulary of a volume, server, or favorite row: what the user can
/// pick from its menu.
///
/// Rust emits only `Eject` and `EjectAll`, from the native breadcrumb menu. Every other variant
/// is picked in the frontend, from a row's in-app menu (the volume switcher's and
/// the favorites menu's → submenus, a Servers row's right-click:
/// `apps/desktop/src/lib/file-explorer/navigation/row-menu.ts`), and from the
/// palette. It lives here so the one vocabulary those surfaces and the handlers
/// share is generated, not retyped.
///
/// ❗ A typed enum, ❌ never a free string: the frontend branches on every one of
/// these, and a misspelling would go to the one place a compiler never looks. The
/// wire spelling is kebab-case, which is what the existing consumers already
/// match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum VolumeContextActionKind {
    /// Navigate the focused pane to the row.
    Open,
    /// Unmount a removable disk, or retire a device session.
    Eject,
    /// Take every volume on this row's physical disk down, and the disk.
    EjectAll,
    /// Drop a server's session and leave it as a `saved` row.
    Disconnect,
    /// Put a saved place in the switcher.
    Pin,
    /// Take it back out. ❗ The place stays saved; the Servers list still lists it.
    Unpin,
    /// Open the sign-in sheet on this server's stored fields.
    Edit,
    /// Stop remembering a place's credential, keeping the place.
    ForgetSecret,
    /// Drop the server, its places, and their pins.
    ForgetServer,
    /// Rename a favorite row.
    RenameFavorite,
    /// Assign, change, or clear a row's picker letter (a favorite's or any other row's).
    EditShortcut,
    /// Remove a favorite row.
    RemoveFavorite,
}

/// Typed `volume-context-action` Tauri event. Emitted to the `main` window when
/// the user picks Eject from the native breadcrumb context menu. Window-scoped,
/// so it's emitted via `Event::emit_to`.
#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct VolumeContextAction {
    /// Which item was picked.
    pub action: VolumeContextActionKind,
    /// The target volume's ID.
    pub volume_id: String,
    /// The target volume's display name (for confirmation copy).
    pub volume_name: String,
    /// The volume's root as the menu showed it (`eject_volume`'s `shown_root`).
    pub volume_root: Option<String>,
}

/// Tells the panes that a mount watcher saw `volume_path` leave, and why
/// ([`departures`]). `gone_id` is set only when the volume itself is gone
/// ([`VolumeUnmounted::volume_id`]); `served` names the volume that was there either way.
pub(crate) fn emit_volume_left(volume_path: &str, gone_id: Option<String>, served: Option<&str>) {
    let payload = VolumeUnmounted {
        volume_path: volume_path.to_string(),
        volume_id: gone_id,
        cause: departures::cause_of_leaving(volume_path, served),
    };
    // allowed-log-private: why it left, an enum of our own
    debug!("A volume left: {:?}", payload.cause);
    let Some(app) = APP_HANDLE.get() else {
        return;
    };
    if let Err(e) = payload.emit(app) {
        error!("Failed to emit volume-unmounted event: {e}");
    }
}

/// Tells the panes that `volume_id` is gone because the person had Cmdr let go of it
/// (Disconnect, "Forget server"), so a pane standing on it goes home.
///
/// ❗ Call this BEFORE [`emit_volumes_changed`] when the same action also removes
/// the row: `volumes-changed` is debounced and this is not, so the order only
/// holds if it is written this way round.
pub fn emit_volume_gone(volume_id: &str, volume_path: &str) {
    #[cfg(test)]
    VOLUMES_GONE
        .lock_ignore_poison()
        .push((volume_id.to_string(), volumes_changed_requests()));
    // Left for good: an eject's note on it is spent here, or it would speak for a later departure.
    departures::arrived(volume_id);
    let Some(app) = APP_HANDLE.get() else {
        // No app in a unit test; the recording above is what a cell reads.
        return;
    };
    let payload = VolumeUnmounted {
        volume_path: volume_path.to_string(),
        volume_id: Some(volume_id.to_string()),
        cause: DepartureCause::OnPurpose,
    };
    if let Err(e) = payload.emit(app) {
        error!("Failed to emit volume-unmounted for {volume_id}: {e}");
    }
}

/// The `VolumeRootChanged` events emitted so far. Test-only; a cell reads its
/// own through [`volume_root_changes`], by a volume id no other cell uses. macOS only, like the
/// renamed-drive cell that reads it: an edited place's cells read `cmdr_network::testing`'s record.
#[cfg(all(test, target_os = "macos"))]
static VOLUME_ROOTS_CHANGED: Mutex<Vec<VolumeRootChanged>> = Mutex::new(Vec::new());

/// Every `VolumeRootChanged` this process emitted for `volume_id`, in order.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn volume_root_changes(volume_id: &str) -> Vec<VolumeRootChanged> {
    VOLUME_ROOTS_CHANGED
        .lock_ignore_poison()
        .iter()
        .filter(|change| change.volume_id == volume_id)
        .cloned()
        .collect()
}

/// Tells the panes a connected place's root or landing moved, so a pane standing
/// on the old one follows. Not debounced: the registry already serves the new
/// root when this goes out.
pub fn emit_volume_root_changed(change: VolumeRootChanged) {
    #[cfg(all(test, target_os = "macos"))]
    VOLUME_ROOTS_CHANGED.lock_ignore_poison().push(change.clone());
    let Some(app) = APP_HANDLE.get() else {
        // No app in a unit test; the recording above is what a cell reads.
        return;
    };
    if let Err(e) = change.emit(app) {
        error!("Failed to emit volume-root-changed for {}: {e}", change.volume_id);
    }
}

// ============================================================================
// Emission
// ============================================================================

/// The production `complete` of a round: the finished rows, then the picker's letters as they are
/// when the event goes out.
async fn complete_with_letters(local: Vec<LocationInfo>) -> round::Completed {
    round::Completed {
        data: volume_listing::complete(local).await,
        shortcuts: crate::favorites::store::published_row_shortcuts().await,
    }
}

/// Runs one broadcast round: discovers the local volumes and emits the list.
///
/// Discovery gets a timeout of its own here rather than going through
/// `volume_listing::list_with_timeout`, because this caller has somewhere to fall back
/// to: the cached [`round::LocalSnapshot`] takes the place of the empty list a bare timeout
/// would publish. How a round orders its events: [`Broadcaster::round`].
async fn do_emit() {
    let Some(app) = APP_HANDLE.get() else {
        error!("volumes-changed: no app handle (broadcast not initialized)");
        return;
    };

    let discovery = volume_listing::discover_local(LIST_TIMEOUT);
    BROADCASTER
        .round(discovery, complete_with_letters, |payload| {
            debug!(
                "Emitting volumes-changed ({} volumes, timed_out={}, discovery_pending={})",
                payload.data.len(),
                payload.timed_out,
                payload.discovery_pending
            );
            if let Err(e) = payload.emit(app) {
                error!("Failed to emit volumes-changed: {}", e);
            }
        })
        .await;
}

pub(crate) mod departures;
mod round;
pub use departures::DepartureCause;
use round::Broadcaster;

#[cfg(test)]
mod tests;
