//! File system module - operations, watchers, volumes, and providers.

pub mod archive_scratch;
pub mod attributes_change;
#[cfg(test)]
mod attributes_change_test;
pub mod attributes_overview;
pub mod backend_settings;
pub mod cloud_actions;
/// Ungated: `open_path` answers with its error type on every platform.
pub mod default_app;
/// Whether the startup sweep has registered every discovered volume yet.
pub(crate) mod discovery;
#[cfg(target_os = "macos")]
pub mod file_provider_actions;
/// A bounded pool of 8 MB-stack OS threads for synchronous macOS framework calls, and on
/// every OS for blocking reads that can hang on a dead mount ("Tell me about this").
pub(crate) mod framework_pool;
// Ungated: `get_info` answers with its error type on every platform.
pub mod get_info;
pub mod git;
pub mod google_drive;
/// The app's `VolumeProvider`: what the index asks about mounted volumes.
pub(crate) mod index_provider;
/// Cmdr's own "open with this app" rules. Ungated: the wire types cross IPC on every platform;
/// only macOS offers rules today.
pub mod open_rules;
/// Enter on a selection: each app started once with its files.
pub mod open_selection;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod open_with;
/// Asking macOS which visible dotted folders are packages.
pub(crate) mod packages;
pub mod restic;
/// "Send to": the apps "Open with" remembers for folders and mixed selections. Ungated, like the
/// open rules: the wire types cross IPC on every platform; only macOS's menu fills it.
pub mod send_to;
#[cfg(target_os = "macos")]
pub mod share;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod sync_status;
/// The tag editor's reads, staged writes, and suggestions (the ⌃T popover).
pub mod tag_editor;
pub mod tags;
#[cfg(target_os = "macos")]
pub mod tags_io;
#[cfg(not(target_os = "macos"))]
#[path = "tags_io_off_macos.rs"]
pub mod tags_io;
#[cfg(all(test, target_os = "macos"))] // Finder tags are a macOS xattr
mod tags_io_integration_test;
/// A tag write's entry in the operation log, so the history can undo it.
#[cfg(target_os = "macos")]
pub mod tags_journal;
/// "Open terminal here": macOS and Windows carry a terminal table; Linux has none yet.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod terminal;
/// Ungated: `open_in_editor` answers with its wire types on every platform.
pub mod text_editor;
pub mod volume;
pub(crate) mod watcher;

use std::sync::atomic::{AtomicBool, Ordering};

use volume::manager::get_volume_manager;

// Re-export volume types (some not used externally yet)
#[allow(unused_imports, reason = "Public API re-exports for future use")]
pub use volume::manager::VolumeManager;
#[allow(unused_imports, reason = "Public API re-exports for future use")]
pub use volume::{
    BatchScanResult, CopyScanResult, InMemoryVolume, MutationEvent, ScanConflict, SourceItemInfo, SpaceInfo, Volume,
    VolumeError,
};
// Watcher management - init_watcher_manager must be called from lib.rs
#[cfg(feature = "playwright-e2e")]
pub use watcher::flush_all_watchers;
pub use watcher::{init_watcher_manager, update_debounce_ms};

/// Whether to auto-upgrade SMB mounts to direct smb2 connections.
/// Set from the `network.directSmbConnection` setting at startup.
static DIRECT_SMB_ENABLED: AtomicBool = AtomicBool::new(true);

/// Whether to filter macOS safe-save artifacts (.sb- files) in the SMB watcher.
/// Concurrent SMB ops per session: the `SmbVolume::max_concurrent_ops()` value.
/// Set from the `network.smbConcurrency` setting at startup. Default 10, clamped
/// to `1..=32` (above 32 exceeds smb2's `MAX_PIPELINE_WINDOW`; below 1 is nonsense).
///
/// ❌ SMB's alone, in name, in help text, and in scope: what one server sustains
/// says nothing about another protocol's. Another backend gets its own setting
/// and its own row in `backend_settings.rs`, never a second reader here.
///
/// `AtomicUsize` because `SmbVolume::max_concurrent_ops()` reads this on every
/// batch-copy dispatch, so lock-free matters.
static SMB_CONCURRENCY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(10);

/// Sets the direct SMB connection preference. Call from app setup after loading settings.
///
/// ❗ Only stores it. A person's flip goes through `smb_direct_switch::set_direct_connections_enabled`,
/// which also closes the direct connections there are.
pub fn set_direct_smb_enabled(enabled: bool) {
    DIRECT_SMB_ENABLED.store(enabled, Ordering::Relaxed);
}

/// [`set_direct_smb_enabled`], answering what the preference was.
pub(crate) fn replace_direct_smb_enabled(enabled: bool) -> bool {
    DIRECT_SMB_ENABLED.swap(enabled, Ordering::Relaxed)
}

/// Returns whether direct SMB connection is enabled.
pub fn is_direct_smb_enabled() -> bool {
    DIRECT_SMB_ENABLED.load(Ordering::Relaxed)
}

/// Whether Cmdr's own SMB connects stay inside Cmdr: no system mount is made,
/// and the share is served by its direct smb2 session alone (the setting
/// `network.smbInAppOnly`, off by default). Set from the frontend at startup
/// and live, like [`set_direct_smb_enabled`]. Mounts the OS made on its own
/// (Finder, login items) are untouched: this only governs connects Cmdr starts.
static SMB_IN_APP_ONLY: AtomicBool = AtomicBool::new(false);

/// Sets the in-app-only SMB preference. Call from app setup after loading settings.
pub fn set_smb_in_app_only(enabled: bool) {
    SMB_IN_APP_ONLY.store(enabled, Ordering::Relaxed);
}

/// Returns whether SMB shares Cmdr connects to are kept inside Cmdr only.
pub fn smb_in_app_only() -> bool {
    SMB_IN_APP_ONLY.load(Ordering::Relaxed)
}

/// Sets the SMB concurrency value. Call from app setup after loading settings.
/// Clamps the input to `1..=32` defensively: a misconfigured settings file
/// shouldn't be able to starve or overwhelm the copy engine.
pub fn set_smb_concurrency(value: usize) {
    let clamped = value.clamp(1, 32);
    SMB_CONCURRENCY.store(clamped, Ordering::Relaxed);
}

/// Returns the SMB concurrency limit (1..=32). Read on every batch-copy
/// dispatch by `SmbVolume::max_concurrent_ops()`.
pub fn smb_concurrency() -> usize {
    SMB_CONCURRENCY.load(Ordering::Relaxed)
}

/// Initializes the global volume manager with all discovered volumes.
///
/// This should be called during app startup (after init_watcher_manager).
/// Registers:
/// - "root": the host's local volume (`volumes::root_volume`: the entire filesystem at "/", or
///   the system drive on Windows)
/// - Attached volumes (external drives, USB, etc.)
/// - Cloud drives (Dropbox, iCloud, Google Drive, etc.)
pub fn init_volume_manager() {
    let manager = get_volume_manager();
    manager.register(&cmdr_fs::volume::root_volume_id(), crate::volumes::root_volume());
    manager.set_default("root");

    // Attached volumes and cloud drives are discovered and registered OFF the main
    // thread. `init_volume_manager` runs inside the Tauri `setup` closure (the main
    // thread), and volume discovery touches per-mount metadata that can block for
    // many seconds on a hung network mount; doing it synchronously here froze the
    // whole app at launch, past the point where it could even be force-quit. Root
    // is enough for the default pane; the rest register a moment later and the
    // `volumes-changed` re-emit refreshes the switcher (and SMB connection state).
    // See `volumes/DETAILS.md` § "Hung mounts".
    std::thread::Builder::new()
        .name("volume-init".into())
        .spawn(|| {
            register_discovered_volumes();
            discovery::mark_done();
            crate::volume_broadcast::emit_volumes_changed();
        })
        .expect("spawn volume-init thread");
}

/// Register the attached volumes, cloud drives, and (Linux) network mounts with
/// the `VolumeManager`. Runs on the `volume-init` helper thread so its blocking
/// metadata syscalls never touch the main thread. See `init_volume_manager`.
fn register_discovered_volumes() {
    // Every mount in the kernel's table, because that's exactly the set path
    // resolution can mint an ID for. Registering only the switcher's rows left
    // a mount anywhere else (a cloud client's `~/pCloud Drive`, a hand-mounted
    // share, a disk image attached with `-mountpoint`) resolving to an ID
    // nothing served, so the pane died on "Volume not found".
    // `file_system::volume::mount_registration` carries the full why.
    volume::mount_registration::register_every_mount();

    // Register attached volumes and cloud drives (macOS)
    #[cfg(target_os = "macos")]
    {
        use cmdr_fs::log_private::LogPrivate;

        // The switcher's rows go in with their PRETTY names and their
        // discovery-derived IDs, over the sweep's path-derived names. Same IDs
        // (one funnel), so this replaces nothing: it renames.
        let attached = crate::volumes::get_attached_volumes();
        log::debug!("Registering {} attached volume(s)", attached.len());
        for location in attached {
            let Some(volume) = volume::mount_registration::volume_on_mount(&location.name, &location.path) else {
                continue;
            };
            get_volume_manager().register(&location.id, volume);
            log::debug!(
                "  Registered attached volume: {} -> {}",
                location.id,
                LogPrivate::dir_path(&location.path)
            );
        }

        let cloud = crate::volumes::get_cloud_drives();
        log::debug!("Registering {} cloud drive(s)", cloud.len());
        for location in cloud {
            let Some(volume) = crate::volumes::local_volume_on_mount(
                &location.name,
                crate::volumes::os_mount_path(&location.path),
                cmdr_fs::volume::MountClass::LocalDisk,
            ) else {
                continue;
            };
            get_volume_manager().register(&location.id, volume);
            log::debug!(
                "  Registered cloud drive: {} -> {}",
                location.id,
                LogPrivate::dir_path(&location.path)
            );
        }
    }

    // Register mounted volumes, cloud drives, and network mounts (Linux)
    #[cfg(target_os = "linux")]
    {
        use cmdr_fs::log_private::LogPrivate;

        let locations = crate::volumes::list_locations();
        let non_fav: Vec<_> = locations
            .iter()
            .filter(|l| l.category != crate::volumes::LocationCategory::Favorite)
            .collect();
        log::debug!("Registering {} volume(s)", non_fav.len());
        for location in non_fav {
            let Some(volume) = volume::mount_registration::volume_on_mount(&location.name, &location.path) else {
                continue;
            };
            // A share's direct session may be up before this sweep gets here, and `register` would
            // put the slow mount back over it.
            if location.category == crate::volumes::LocationCategory::Network {
                get_volume_manager().register_if_absent(&location.id, volume);
            } else {
                get_volume_manager().register(&location.id, volume);
            }
            log::debug!(
                "  Registered volume: {} -> {}",
                location.id,
                LogPrivate::dir_path(&location.path)
            );
        }
    }
}

/// Upgrades all existing SMB mounts to direct smb2 connections (background task).
///
/// Reads the kernel's mount table for SMB shares no `SmbVolume` serves yet
/// ([`os_mounted_smb_shares`]), and tries to establish a parallel smb2 session for
/// each. Non-blocking: failures are logged and skipped.
///
/// If any SMB mounts are found, holds the mDNS browse for the pass so the
/// upgrade's credential lookup (keyed by hostname, not IP) can find a password this
/// session already read. ❗ Memory only (`CredentialLookup::SessionOnly`): this pass
/// never reads the Keychain, so a share whose password nobody read yet stays on the
/// macOS mount until a pane opens it (#1515).
/// This mirrors the manual "Connect directly" and mount-time auto-upgrade paths,
/// so existing OS-mounted SMB shares get the same treatment as new ones — see
/// "SMB upgrade waits briefly for mDNS to warm" in `network/DETAILS.md`.
/// Starting the browse will pop the macOS Local Network prompt
/// once per app on first launch; that's the trade-off for not requiring users
/// to click "Connect directly" on every relaunch when they have direct-SMB on
/// and an existing mount.
///
/// Returns silently when:
/// - the run may not adopt pre-existing network mounts (an E2E run: the only
///   mounts here are the developer's own — see
///   `test_mode::may_adopt_preexisting_network_mounts`),
/// - direct-SMB is disabled (`network.directSmbConnection`),
/// - or the mount table lists no SMB share left to upgrade (no scan cost, no prompt),
///   counting a share this pass already tried this run as done: each gets one try
///   from here per run (`smb_upgrade::AdopterTries`).
pub fn upgrade_existing_smb_mounts() {
    use crate::ignore_poison::IgnorePoison;
    use crate::network::smb_upgrade::UpgradePass;

    // Before the scan, not after: an E2E run must not so much as look at what the
    // developer has mounted, let alone connect to it or speak about it.
    if !crate::test_mode::may_adopt_preexisting_network_mounts() {
        log::debug!("Under an E2E run; not adopting the machine's pre-existing SMB mounts");
        return;
    }

    if !is_direct_smb_enabled() {
        log::debug!("Direct SMB connections disabled, skipping startup upgrade");
        return;
    }

    // Cheap gate only: is there anything here at all? Kicking off mDNS pops the
    // macOS Local Network prompt, so a machine with no SMB mounts must not reach
    // it. The list this returns is NOT what we act on (see below).
    //
    // Only shares this pass hasn't tried yet this run (`smb_upgrade::AdopterTries`):
    // the pass runs on every Servers visit, and re-dialing a share whose try failed
    // costs a dial each time. The pane-open upgrade owns the retries.
    let tries = &crate::network::smb_upgrade::ADOPTER_TRIES;
    let mounted = os_mounted_smb_shares();
    if tries.lock_ignore_poison().untried(mounted).is_empty() {
        log::debug!("No SMB mounts left for the adopter pass to try");
        return;
    }

    // One pass at a time. `note_network_action` calls us on every
    // user networking action, and each pass then sits in `wait_for_mdns_ready`
    // for up to 15 s: two clicks nine seconds apart used to stack two passes
    // that both fired blind, replacing an already-healthy volume twice.
    let Some(pass) = UpgradePass::begin() else {
        log::debug!("An SMB upgrade pass is already in flight; not starting another");
        return;
    };

    // Hold the mDNS browse for the whole pass so the per-volume hostname resolution
    // can find the host. Without it, the credential lookup misses on auth-required
    // shares (creds are keyed by hostname like `smb://testnas/share`, not by IP).
    // Each volume's own `discover_server` holds it too; this one covers the wait
    // below. `None` with networking off, and the pass goes ahead on IPs alone.
    let browse = crate::network::is_network_enabled().then(crate::network::discovery_gate::hold);

    // Use tauri's runtime spawn (this runs during setup() before Tokio is fully available).
    // Wait for mDNS discovery to reach Active state (initial burst complete) so hostname
    // resolution is available for the credential lookup.
    tauri::async_runtime::spawn(async move {
        let _pass = pass; // released when this task ends, whatever the outcome
        let _browse = browse;
        if _browse.is_some() {
            wait_for_mdns_ready().await;
        }

        // Scan AFTER the wait, never before. The wait is up to 15 s long, and in
        // that window another path (a manual "Connect directly", the FSEvents
        // mount-time upgrade) can have made these volumes direct already, while
        // a share mounted during the wait wouldn't be in a pre-scan at all. Both
        // halves of that were real: acting on a 15-second-old list is what
        // replaced a healthy volume out from under a running copy.
        let mounted = os_mounted_smb_shares();
        let volumes_to_upgrade = tries.lock_ignore_poison().claim(mounted);
        if volumes_to_upgrade.is_empty() {
            log::debug!("Nothing left to upgrade once mDNS settled");
            return;
        }

        log::info!(
            "Upgrading {} SMB mount(s) to direct connections",
            volumes_to_upgrade.len()
        );

        for (mount_path, info) in volumes_to_upgrade {
            // Shared with the mount-time auto-upgrade path. Uses the mDNS
            // host-cache wait so creds keyed by hostname (the common case) are
            // found instead of falling back to guest. Re-checks freshness once
            // more just before connecting (`smb_upgrade::is_already_direct`),
            // since each volume's own 1.5 s mDNS wait reopens the window.
            //
            // Quiet: nobody asked about these shares, and a notice arriving
            // unprompted at launch reads as something going wrong. The yellow dot
            // still marks a share left on the kernel mount.
            crate::network::smb_upgrade::resolve_and_register_smb_volume(
                &info.server,
                &info.share,
                &mount_path,
                info.port,
                info.username.as_deref(),
                crate::network::os_mount_notice::FallbackNotice::StayQuiet,
                crate::network::smb_server_address::CredentialLookup::SessionOnly,
            )
            .await;
        }

        // Notify frontend to refresh volume list so indicators update from yellow to green
        crate::volume_broadcast::emit_volumes_changed();
    });
}

/// The OS-mounted SMB shares that don't have a Cmdr smb2 session yet, as
/// `(mount_path, mount_info)`.
///
/// Read off the kernel's mount table (`getfsstat(MNT_NOWAIT)` / `/proc/mounts`), ❌
/// never the volume registry: that fills on a background thread that `statfs`es
/// every mount, so at launch it lags the kernel by seconds, and asking it is how
/// the launch pass read "no SMB mounts" with four of them up (issue #123). The
/// table is non-blocking and local, so the cheap gate can't stall on a hung share
/// or reach the network.
///
/// A share an `SmbVolume` serves (whatever its connection state) is excluded: it
/// already has a session, and a `Disconnected` one owns its own recovery through
/// `attempt_reconnect` rather than through a replacement. An unreadable table
/// reads as nothing to do: the next pass asks again.
fn os_mounted_smb_shares() -> Vec<(String, crate::volumes::SmbMountInfo)> {
    use crate::volumes::smb_mounts;

    let Some(kernel_smb_mounts) = smb_mounts() else {
        log::debug!("The mount table wouldn't answer; no SMB mounts to upgrade this pass");
        return Vec::new();
    };
    let manager = get_volume_manager();
    crate::network::smb_upgrade::shares_to_adopt(kernel_smb_mounts, |volume_id| {
        manager
            .get(volume_id)
            .is_some_and(|v| v.backend_kind() == cmdr_fs::volume::BackendKind::Smb)
    })
}

/// Waits until mDNS discovery reaches the `Active` state (initial burst complete).
///
/// Polls every 500ms for up to 15 seconds. If discovery never reaches Active,
/// proceeds anyway: the upgrade will try without hostname resolution and may
/// fall back to guest access.
async fn wait_for_mdns_ready() {
    use crate::network::{DiscoveryState, get_discovery_state_value};

    for _ in 0..30 {
        match get_discovery_state_value() {
            DiscoveryState::Active => {
                log::debug!("mDNS discovery is Active, proceeding with SMB upgrades");
                return;
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
    log::debug!("mDNS discovery didn't reach Active within 15s, proceeding anyway");
}

#[cfg(all(test, target_os = "macos"))] // The FSEvents half of the watch
mod watcher_fsevents_test;
#[cfg(test)]
mod watcher_incremental_test;
#[cfg(all(test, not(target_os = "macos")))] // The `notify` half, which macOS doesn't build
mod watcher_notify_test;
#[cfg(test)]
mod watcher_test;
