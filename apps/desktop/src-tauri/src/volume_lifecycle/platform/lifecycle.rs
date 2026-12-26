//! What a volume's mount, unmount, and rename mean to Cmdr (macOS and Windows).
//!
//! Each arm's `watcher` hears the OS (macOS: the `NSWorkspace` notifications; Windows: the
//! device and Shell notifications, `windows/watcher/`) and hands each volume root here. These
//! handlers register and unregister the volume, stop or move its index, try the SMB upgrade, and
//! tell the frontend. Why a renamed volume moves rather than leaving and arriving (macOS only:
//! a Windows drive's letter doesn't move with its label): `crates/cmdr-volumes/src/registry/DETAILS.md` §
//! "A renamed drive".

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeId;
use log::{debug, error};
use std::sync::OnceLock;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::volume_broadcast::VolumeMounted;
#[cfg(target_os = "macos")]
use crate::volume_broadcast::{RootChangeKind, VolumeRootChanged};
use crate::volume_registry::RootRemoval;
#[cfg(target_os = "macos")]
use cmdr_volumes::RootMove;

/// The target these lines have always had: filters and past reports know it.
const LOG_TARGET: &str = "cmdr_lib::volumes::platform::lifecycle";

/// Global app handle for emitting events from the handlers.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Hand the handlers the app handle they emit through. `false` when one was already set, which
/// is what keeps `start_volume_watcher` idempotent.
pub(super) fn set_app_handle(app: &AppHandle) -> bool {
    APP_HANDLE.set(app.clone()).is_ok()
}

/// Handle a mount notification: register the volume, attempt SMB upgrade,
/// emit the per-volume Tauri event, and broadcast a volume-list refresh.
///
/// Public for tests so the handler logic can be exercised without posting
/// real `NSWorkspace` notifications.
pub(crate) fn handle_volume_mounted(volume_path: &str) {
    // Another account's own mount is nothing this account can open, so it's not
    // news here: no registration, no event, no refresh. The startup sweep and
    // discovery skip the same rows (`mounts::mount_is_private_to_another_user`).
    #[cfg(target_os = "macos")]
    if crate::volumes::is_private_to_another_user(volume_path) {
        debug!(
            target: LOG_TARGET,
            "Another account's mount appeared; leaving it alone: {}",
            LogPrivate::dir_path(volume_path)
        );
        return;
    }

    debug!(target: LOG_TARGET, "Volume mounted: {}", LogPrivate::dir_path(volume_path));

    // Same funnel the startup sweep uses, so a drive that arrives now and one
    // that was already there land under the same ID with the same backend.
    crate::file_system::volume::mount_registration::register_mount_root(volume_path);
    super::note_arrival(volume_path);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    try_upgrade_smb_mount(volume_path);

    // A share's server joins the Servers list the moment it mounts, whoever mounted it.
    // The mount table and the stores only: no network, ❌ no `statfs` on the new mount.
    std::thread::spawn(|| {
        crate::network::manual_servers::remember_mounted_servers(
            crate::network_host::network().data_dir.as_deref(),
            &*crate::network_host::network().live.news,
        )
    });

    if let Some(app) = APP_HANDLE.get() {
        let payload = VolumeMounted {
            volume_path: volume_path.to_string(),
        };
        if let Err(e) = payload.emit(app) {
            error!(target: LOG_TARGET, "Failed to emit volume-mounted event: {}", e);
        }
    }

    crate::volume_broadcast::emit_volumes_changed();
}

/// Handle an unmount notification: drop the gone mount root from the volume that
/// owned it, emit the per-volume Tauri event, and broadcast.
///
/// A volume can be reached through several mounts, so losing one usually means
/// promoting a survivor rather than saying goodbye; only the LAST root going
/// away tears the volume down (`on_unmount`, index stop). The
/// `volume-unmounted` event fires either way, because the PATH really is gone
/// and a pane sitting under it has to move.
///
/// Public for tests so the handler logic can be exercised without posting
/// real `NSWorkspace` notifications.
pub(crate) fn handle_volume_unmounted(volume_path: &str) {
    handle_volume_left(volume_path, None);
}

/// [`handle_volume_unmounted`], where `share` names the mapped share that left `volume_path`:
/// another may be at that letter already (`VolumeManager::remove_root_where`).
pub(super) fn handle_volume_left(volume_path: &str, share: Option<&VolumeId>) {
    debug!(target: LOG_TARGET, "Volume unmounted: {}", LogPrivate::dir_path(volume_path));

    // Drop the gone mount from the volume that owned it. Look up by root rather
    // than by path-derived ID: by the time the unmount notification fires,
    // `statfs(volume_path)` no longer returns the SMB mount info, so a
    // path-derived ID would miss the SMB volume we care about. See
    // `VolumeManager::remove_root`.
    let manager = crate::volume_registry::get_volume_manager();
    // Named on the event only when the volume itself is gone: then every pane on it moves. With
    // the path alone, only a pane under that path moves, since the volume may still serve from
    // another root (#1492).
    let mut gone_id = None;
    // The volume that was mounted here, whether or not it's gone: what an eject and an operation
    // know it by.
    let mut served = share.map(ToString::to_string);
    let native = crate::volumes::os_mount_path(volume_path);
    let removal = match share {
        Some(share) => manager.remove_root_where(native, |id| id == share),
        None => manager.remove_root(native),
    };
    match removal {
        RootRemoval::Unregistered { id, volume } => {
            gone_id = Some(id.to_string());
            served = gone_id.clone();
            // Before `on_unmount`, which ends the session it reads.
            let asked = crate::volume_broadcast::departures::somebody_asked(&[id.as_str(), volume_path]);
            crate::network::smb_share_back::note_left(&id, volume.as_ref(), volume_path, asked);
            // The last mount of this filesystem is gone, so the volume really is
            // leaving. `on_unmount` lets an `SmbVolume` disconnect its session.
            volume.on_unmount();
            // Cleanup (the volume is ALREADY gone — not wedge-prevention): a
            // LocalExternal drive that unmounts leaves a dangling index instance
            // holding an FSEvents watcher and open SQLite handles on a path that no
            // longer exists. Stop it so those resources are released. The wedge-safe
            // point is BEFORE the unmount (Cmdr's own eject-stop, and the best-effort
            // `WillUnmount` handler); by here the unmount has already happened.
            // SMB/MTP tear their indexes down through their own paths, so this acts
            // only for a `LocalExternal`.
            stop_local_external_index_off_main(id.clone());
            // The frontend retires a slow-connection notice about this share now, so
            // its server's next genuine fallback has to be news again.
            crate::network::os_mount_notice::forget_unmounted_volume(id.as_str());
            debug!(target: LOG_TARGET, "Unregistered volume: {} ({})", id, LogPrivate::dir_path(volume_path));
        }
        RootRemoval::Promoted { id, new_root } => {
            served = Some(id.to_string());
            // ❌ No `on_unmount` and no index stop here: the filesystem is still
            // reachable, just through another mount point.
            log::info!(
                target: "cmdr_lib::volumes",
                "{volume_path} unmounted, but volume {id} is still mounted at {}; promoted it to that root.",
                LogPrivate::dir_path(&new_root),
                volume_path = LogPrivate::dir_path(volume_path),
            );
            // A local drive's index read the gone root itself, so it restarts at the
            // survivor, the same as after a rename. Off this main-thread observer: the
            // restart drains.
            #[cfg(target_os = "macos")]
            std::thread::spawn(move || follow_with_the_index(&id));
            // On Windows the one promotion is a mapped drive's UNC alias taking over its
            // letter's root, a share whose index never read through that root.
            #[cfg(target_os = "windows")]
            drop(id);
        }
        RootRemoval::ActiveRootStranded { id } => {
            served = Some(id.to_string());
            log::warn!(
                target: "cmdr_lib::volumes",
                "{volume_path} unmounted and volume {id} can't move to one of its other mounts, so it stays there. Its own transport decides whether it keeps working.",
                volume_path = LogPrivate::dir_path(volume_path),
            );
        }
        RootRemoval::SiblingDropped { id } => {
            served = Some(id.to_string());
            debug!(
                target: LOG_TARGET,
                "{volume_path} unmounted; volume {id} still serves from its active root",
                volume_path = LogPrivate::dir_path(volume_path),
            );
        }
        // The share had let go of it already, and what the path derives now is another's.
        RootRemoval::Unknown if share.is_some() => {}
        RootRemoval::Unknown => {
            // Nothing knew this root. Fall back to a path-derived ID, which is
            // only unambiguous for a local volume, and is what registration
            // would have used for one.
            unregister_volume_from_manager(volume_path);
        }
    }

    // The letter maps another share by now: only the panes on the one that left move.
    if let Some(share) = share
        && manager.find_by_root(native).is_some()
    {
        gone_id = Some(share.to_string());
    }
    crate::volume_broadcast::emit_volume_left(volume_path, gone_id, served.as_deref());

    crate::volume_broadcast::emit_volumes_changed();
}

/// Handle a **pre-unmount** notification: best-effort stop of a `LocalExternal`
/// index BEFORE the volume actually unmounts.
///
/// This is the earliest hook macOS offers for an OS/Finder-initiated eject. It's
/// RACY — the OS doesn't wait for our observer, so the unmount can proceed
/// concurrently — which is why Cmdr's own eject command (which stops the index
/// synchronously before `diskutil`) is the RELIABLE wedge-safe path. Still worth
/// doing: releasing the FSEvents watcher + SQLite handles before the unmount is the
/// only thing that can keep an open stream/handle from wedging a FSKit (`msdos`)
/// unmount. Acts only for a `LocalExternal` index (SMB/MTP have their own teardown).
///
/// Public for tests so the handler logic can be exercised without posting real
/// `NSWorkspace` notifications.
#[cfg(target_os = "macos")]
pub(crate) fn handle_volume_will_unmount(volume_path: &str) {
    debug!(target: LOG_TARGET, "Volume will unmount: {}", LogPrivate::dir_path(volume_path));
    crate::volume_broadcast::departures::system_asked(volume_path);
    crate::network::smb_share_back::let_go_of(volume_path);
    // The volume is still mounted here, so look it up by root the same way the
    // post-unmount path does (robust to SMB/case-folded ids). `find_by_root`
    // also matches a FALLBACK root, and a volume losing one of its spare mounts
    // keeps working — stopping its index then would be a wedge risk traded for a
    // needless rescan — so act only when the ACTIVE root is the one going away.
    if let Some((id, volume)) =
        crate::volume_registry::get_volume_manager().find_by_root(crate::volumes::os_mount_path(volume_path))
        && volume
            .root()
            .to_native()
            .is_ok_and(|root| root == crate::volumes::os_mount_path(volume_path))
    {
        stop_local_external_index_off_main(id);
    }
}

/// How long an unmount hook's stop waits for a drive's index to let go of it.
///
/// Nobody waits on the answer: the OS unmounts on its own schedule, so this only
/// decides when the stopping thread gives up and says so in the log. The same tier
/// as the eject's own index-stop deadline, so both paths call a stop "still
/// releasing" by one clock.
const INDEX_RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Stop a registered `LocalExternal` index for `volume_id`, releasing its FSEvents
/// watcher and SQLite handles, and wait up to [`INDEX_RELEASE_WAIT`] for it to let
/// go of the drive. `NothingToStop` for a non-`LocalExternal` or unindexed volume:
/// SMB and MTP indexes tear down through their own disconnect paths, and stopping
/// them here would fight those.
///
/// Through the drive-release gate, like every stop Cmdr decides on: it waits for a
/// start in flight to return, and moves the volume's epoch so no resume recorded
/// before it brings the index back.
///
/// Synchronous. The `NSWorkspace` observer blocks run on the MAIN THREAD and
/// `stop_indexing`'s drain can take a few seconds, so the observer callers wrap this
/// via [`stop_local_external_index_off_main`]; tests call it directly for a
/// deterministic result.
fn stop_local_external_index(volume_id: &VolumeId) -> cmdr_index::RemovableStop {
    use crate::volume_lifecycle::drive_release::{self, VolumeRelease};
    use cmdr_index::RemovableStop;

    let release = drive_release::gate().release(
        &[volume_id.to_string()],
        std::time::Instant::now() + INDEX_RELEASE_WAIT,
        |id| crate::index_host::index().stop_removable_volume(&VolumeId::from_wire(id), INDEX_RELEASE_WAIT),
        |late| {
            debug!(
                target: LOG_TARGET,
                "The index for {} answered its unmount stop late: {:?}",
                late.volume_id, late.outcome
            )
        },
    );
    match release.outcome(volume_id.as_str()) {
        Some(VolumeRelease::Released { .. }) => RemovableStop::Released,
        Some(VolumeRelease::StillReleasing) => RemovableStop::StillReleasing,
        Some(VolumeRelease::NothingToStop) | None => RemovableStop::NothingToStop,
    }
}

/// Run [`stop_local_external_index`] off the main thread. The `NSWorkspace` observer
/// blocks fire on the main thread and `stop_indexing` blocks for the drain (up to a
/// few seconds), so it must never run inline or the UI would hang mid-unmount.
///
/// Neither hook can refuse anything, so the answer goes to the log. A drive that
/// unmounts while its index is still letting go of it is the shape the FSKit wedge
/// needs, so that one is a `warn`: it's the line to find after a hung unmount.
fn stop_local_external_index_off_main(volume_id: VolumeId) {
    // With the DiskArbitration approver installed, a drive that went away is stopped by the cause
    // machine that also knows WHY it went (`unmount_approver/causes.rs`), so this hook would only
    // race it to the same stop and log half the story. It stays the whole cleanup on a Mac where the
    // approver couldn't install, which is also where the `WillUnmount` fallback lives.
    #[cfg(target_os = "macos")]
    if super::unmount_approver::is_installed() {
        return;
    }
    // Skip the thread spawn entirely for the common non-LocalExternal case (root,
    // SMB, MTP): the kind check is a cheap registry lock.
    if crate::index_host::index().volume_kind(&volume_id) != Some(cmdr_index::IndexVolumeKind::LocalExternal) {
        return;
    }
    std::thread::spawn(move || match stop_local_external_index(&volume_id) {
        cmdr_index::RemovableStop::StillReleasing => log::warn!(
            target: "cmdr_lib::volumes",
            "{volume_id} unmounted while its index was still letting go of it ({} s wait ran out)",
            INDEX_RELEASE_WAIT.as_secs()
        ),
        outcome @ (cmdr_index::RemovableStop::Released | cmdr_index::RemovableStop::NothingToStop) => {
            debug!(target: LOG_TARGET, "Index stop for unmounting volume {volume_id}: {outcome:?}");
        }
    });
}

/// Unregister a volume no registration claimed by root, by deriving its ID from
/// the path.
///
/// The last-resort arm of the unmount path. Only safe for a local volume, where
/// `volume_id_for_mount` is unambiguous; for a gone SMB mount it derives the
/// WRONG id (`statfs` can no longer recover the share), which is exactly why the
/// root-keyed lookup runs first.
fn unregister_volume_from_manager(volume_path: &str) {
    use crate::volume_registry::get_volume_manager;

    let volume_id = crate::volumes::volume_id_for_mount(volume_path);
    get_volume_manager().unregister(volume_id.as_str());
    debug!(
        target: LOG_TARGET,
        "Unregistered volume: {} ({})",
        volume_id,
        LogPrivate::dir_path(volume_path)
    );
}

/// Tries to upgrade an SMB mount to a direct smb2 connection in the background.
///
/// Best-effort: if the upgrade fails, the volume stays as a `LocalPosixVolume`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn try_upgrade_smb_mount(volume_path: &str) {
    use crate::network::smb_switches::is_direct_smb_enabled;
    use crate::volumes::get_smb_mount_info;

    if !is_direct_smb_enabled() {
        return;
    }

    let Some(info) = get_smb_mount_info(volume_path) else {
        return;
    };

    // The upgrade holds the mDNS browse for its own hostname resolution
    // (`network::smb_server_address::discover_server`).
    let mount_path = volume_path.to_string();
    // A share that mounts while the app runs is usually one someone mounted in
    // Finder a moment ago, so they're watching: a failure is worth saying. But a
    // watcher event is no request to sign in, so the lookup stays in memory
    // (`SessionOnly`, #1515): no Keychain prompt rides on a mount event.
    tauri::async_runtime::spawn(async move {
        crate::network::smb_upgrade::resolve_and_register_smb_volume(
            crate::network_host::network(),
            &info,
            &mount_path,
            crate::network::os_mount_notice::FallbackNotice::Announce,
            crate::network::smb_server_address::CredentialLookup::SessionOnly,
            super::let_go_if_unmounted,
        )
        .await;
    });
}

/// Handle a rename notification: a mounted volume's mount point moved from `old_path` to
/// `new_path`, and the filesystem never left (macOS posts no unmount or mount around it).
///
/// The volume keeps its id, so the registry moves the root (`VolumeManager::move_root`), the
/// panes follow it (`volume-root-changed`, kind `Moved`, so a pane deep inside keeps its place),
/// and the drive's index restarts at the new root through the drive-release gate, like every
/// non-root start. ❌ Never model it as unmount + mount: that stops the index and sends every pane
/// on the drive home.
///
/// A volume whose id doesn't survive the rename (no UUID, so it keys on its path) IS a different
/// id afterwards, and for that one unmount + mount is the honest model.
///
/// Blocking (an NSURL read for the id, then the index's drain): the observer runs it on a thread
/// of its own. Public for tests so the handler logic can be exercised without posting real
/// `NSWorkspace` notifications.
#[cfg(target_os = "macos")]
pub(crate) fn handle_volume_renamed(old_path: &str, new_path: &str) {
    debug!(
        target: LOG_TARGET,
        "Volume renamed: {old_path} -> {new_path}",
        old_path = LogPrivate::dir_path(old_path),
        new_path = LogPrivate::dir_path(new_path),
    );
    let manager = crate::volume_registry::get_volume_manager();
    let keeps_its_id = manager
        .find_by_root(crate::volumes::os_mount_path(old_path))
        .is_some_and(|(id, _)| crate::volumes::volume_id_for_mount(new_path) == id);
    if !keeps_its_id {
        // Renamed, so it didn't go anywhere by itself.
        crate::volume_broadcast::departures::system_asked(old_path);
        handle_volume_unmounted(old_path);
        handle_volume_mounted(new_path);
        return;
    }

    match manager.move_root(
        crate::volumes::os_mount_path(old_path),
        crate::volumes::os_mount_path(new_path),
    ) {
        RootMove::Moved { id } => {
            crate::volume_broadcast::emit_volume_root_changed(VolumeRootChanged {
                volume_id: id.to_string(),
                old_root: old_path.to_string(),
                new_root: new_path.to_string(),
                old_landing: old_path.to_string(),
                new_landing: new_path.to_string(),
                kind: RootChangeKind::Moved,
            });
            follow_with_the_index(&id);
        }
        RootMove::SiblingMoved { id } => debug!(
            target: LOG_TARGET,
            "{old_path} renamed; volume {id} still serves from its active root",
            old_path = LogPrivate::dir_path(old_path),
        ),
        RootMove::BackendCantReroot { id } => log::warn!(
            target: "cmdr_lib::volumes",
            "{old_path} was renamed to {new_path}, and volume {id} can't move with it, so it stays on the old root",
            old_path = LogPrivate::dir_path(old_path),
            new_path = LogPrivate::dir_path(new_path),
        ),
        // Checked a moment ago, so only a concurrent unmount gets here: it's gone either way.
        RootMove::Unknown => handle_volume_mounted(new_path),
    }
    crate::volume_broadcast::emit_volumes_changed();
}

#[cfg(target_os = "macos")]
/// Restart a renamed drive's index at its new root, through the drive-release gate: an eject
/// landing beside the rename must not find a watcher this restart stood up behind its stop.
fn follow_with_the_index(volume_id: &VolumeId) {
    use crate::volume_lifecycle::drive_release::{self, Gated, StartKind};

    let gated = drive_release::gate().start_blocking(volume_id.as_str(), StartKind::DriveRenamed, || {
        crate::index_host::index().follow_volume_move(volume_id)
    });
    match gated {
        Gated::Ran(true) => log::info!(target: "cmdr_lib::volumes", "{volume_id}'s index follows it to its new name"),
        Gated::Ran(false) => debug!(target: LOG_TARGET, "{volume_id} was renamed with no index to follow it"),
        Gated::Skipped(reason) => {
            log::info!(target: "cmdr_lib::volumes", "{volume_id} was renamed but its index didn't follow: {reason:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::test_volume_id;

    #[test]
    fn payload_serializes_with_camel_case_key() {
        let payload = VolumeMounted {
            volume_path: "/Volumes/MyDrive".to_string(),
        };
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("volumePath"), "expected camelCase 'volumePath' in {json}");
        assert!(json.contains("/Volumes/MyDrive"));
    }

    // A macOS mount path; the Windows arm's own cells inject drive roots
    // (`windows/watcher/tests.rs`).
    #[cfg(target_os = "macos")]
    #[test]
    fn handle_volume_mounted_registers_with_volume_manager() {
        use crate::volume_registry::get_volume_manager;

        // Unique path so this test doesn't collide with parallel tests.
        let volume_path = "/Volumes/cmdr-test-mount-register";
        let volume_id = crate::volumes::volume_id_for_mount(volume_path);

        // Make sure we start clean.
        get_volume_manager().unregister(volume_id.as_str());
        assert!(
            get_volume_manager().get(volume_id.as_str()).is_none(),
            "precondition: volume should not be registered"
        );

        handle_volume_mounted(volume_path);

        assert!(
            get_volume_manager().get(volume_id.as_str()).is_some(),
            "expected volume registered after mount handler"
        );

        get_volume_manager().unregister(volume_id.as_str());
    }

    // A macOS mount path; the Windows arm's own cells inject drive roots
    // (`windows/watcher/tests.rs`).
    #[cfg(target_os = "macos")]
    #[test]
    fn handle_volume_unmounted_unregisters_from_volume_manager() {
        use crate::volume_registry::get_volume_manager;
        use cmdr_local::LocalVolume;
        use std::sync::Arc;

        let volume_path = "/Volumes/cmdr-test-mount-unregister";
        let volume_id = crate::volumes::volume_id_for_mount(volume_path);

        // Pre-register so the unmount handler has something to remove.
        let volume = Arc::new(LocalVolume::local_folder(
            "cmdr-test",
            volume_path,
            crate::volume_host::host(),
        ));
        get_volume_manager().register_if_absent(&volume_id, volume);
        assert!(
            get_volume_manager().get(volume_id.as_str()).is_some(),
            "precondition: volume should be registered"
        );

        handle_volume_unmounted(volume_path);

        assert!(
            get_volume_manager().get(volume_id.as_str()).is_none(),
            "expected volume unregistered after unmount handler"
        );
    }

    // A macOS mount path; the Windows arm's own cells inject drive roots
    // (`windows/watcher/tests.rs`).
    #[cfg(target_os = "macos")]
    #[test]
    fn unmounting_the_active_root_promotes_a_surviving_sibling() {
        use crate::volume_registry::get_volume_manager;
        use cmdr_local::LocalVolume;
        use std::sync::Arc;

        // One share, two mount points: macOS suffixes the later mount. Both
        // derive the same volume ID, so ejecting the first must hand the ID to
        // the mount that's still live rather than dropping the share until the
        // app restarts (discovery only runs at launch).
        let first = "/Volumes/cmdr-test-promote";
        let second = "/Volumes/cmdr-test-promote-1";
        let volume_id = "cmdr-test-promote-share";
        let manager = get_volume_manager();
        manager.unregister(volume_id);

        manager.register(
            &test_volume_id(volume_id),
            Arc::new(LocalVolume::local_folder("share", first, crate::volume_host::host())),
        );
        // The second mount event: the incumbent keeps the ID, the new root is
        // recorded as a fallback.
        manager.register_if_absent(
            &test_volume_id(volume_id),
            Arc::new(LocalVolume::local_folder("share", second, crate::volume_host::host())),
        );

        handle_volume_unmounted(first);

        let promoted = manager
            .get(volume_id)
            .expect("a live sibling mount keeps the volume registered");
        assert_eq!(
            promoted.root(),
            cmdr_fs::app_path::AppPath::from_normalized(second).expect("a canonical root"),
            "the surviving mount becomes the active root"
        );

        // The last root going away still unregisters.
        handle_volume_unmounted(second);
        assert!(manager.get(volume_id).is_none(), "the last root gone means gone");
    }

    // A macOS mount path; the Windows arm's own cells inject drive roots
    // (`windows/watcher/tests.rs`).
    #[cfg(target_os = "macos")]
    #[test]
    fn mount_then_unmount_round_trip_leaves_no_registration() {
        use crate::volume_registry::get_volume_manager;

        let volume_path = "/Volumes/cmdr-test-roundtrip";
        let volume_id = crate::volumes::volume_id_for_mount(volume_path);
        get_volume_manager().unregister(volume_id.as_str());

        handle_volume_mounted(volume_path);
        assert!(get_volume_manager().get(volume_id.as_str()).is_some());

        handle_volume_unmounted(volume_path);
        assert!(get_volume_manager().get(volume_id.as_str()).is_none());
    }

    #[test]
    fn stopping_a_registered_local_external_index_removes_its_instance() {
        use cmdr_index::IndexVolumeKind;
        use cmdr_index::testing::{is_index_active, reserve_initializing_index_for_test};

        // A LocalExternal drive whose volume unmounts: the cleanup must stop the
        // index so its dangling FSEvents watcher + SQLite handles are released.
        // Pre-fix this would have passed wrongly: the unmount path never touched
        // indexing, so the instance survived (a leaked watcher/handles on a gone volume).
        let vid = test_volume_id("volumes-cmdr-test-unmount-cleanup");
        let _tmp = reserve_initializing_index_for_test(&vid, IndexVolumeKind::LocalExternal);
        assert!(is_index_active(&vid), "precondition: the index is active");

        assert_eq!(
            stop_local_external_index(&vid),
            cmdr_index::RemovableStop::Released,
            "a registered LocalExternal index must be stopped on unmount"
        );
        assert!(!is_index_active(&vid), "the instance must be removed after the stop");
    }

    #[test]
    fn unmount_cleanup_leaves_a_non_local_external_index_alone() {
        use cmdr_index::IndexVolumeKind;
        use cmdr_index::testing::{is_index_active, reserve_initializing_index_for_test};

        // SMB/MTP indexes tear down through their own disconnect paths; the local
        // unmount cleanup must never stop one (it would fight that teardown).
        let vid = test_volume_id("volumes-cmdr-test-unmount-smb-like");
        let _tmp = reserve_initializing_index_for_test(&vid, IndexVolumeKind::Smb);
        assert!(is_index_active(&vid), "precondition: the SMB index is active");

        assert_eq!(
            stop_local_external_index(&vid),
            cmdr_index::RemovableStop::NothingToStop,
            "the local-external unmount cleanup must not stop an SMB index"
        );
        assert!(is_index_active(&vid), "the SMB instance must be left intact");

        // Cleanup so the shared registry doesn't carry this test's instance.
        let _ = crate::index_host::index().forget_volume(&vid);
    }
}
