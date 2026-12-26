//! File system module - operations, watchers, volumes, and providers.
//!
//! What a person does with a file beyond copying it (opening, tagging, the cloud's actions) is
//! `crates/cmdr-file-tools`, whose modules read from here as if they were this one's.

pub mod archive_scratch;
pub mod backend_settings;
/// Whether the startup sweep has registered every discovered volume yet.
pub(crate) mod discovery;
pub mod git;
/// The app's `VolumeProvider`: what the index asks about mounted volumes.
pub(crate) mod index_provider;
pub mod restic;
#[cfg(all(test, target_os = "macos"))] // Finder tags are a macOS xattr
mod tags_io_integration_test;
/// The app's side of the file tools: their events, their files, and their one panel.
pub(crate) mod tool_wiring;
pub mod volume;
pub(crate) mod watcher;

use std::sync::atomic::Ordering;

use crate::volume_registry::get_volume_manager;

/// The file tools, each under its own name.
pub(crate) use cmdr_file_tools::*;

// Re-export volume types (some not used externally yet)
#[allow(unused_imports, reason = "Public API re-exports for future use")]
pub use volume::{
    BatchScanResult, CopyScanResult, InMemoryVolume, MutationEvent, ScanConflict, SourceItemInfo, SpaceInfo, Volume,
    VolumeError,
};
// Watcher management - init_watcher_manager must be called from lib.rs
#[cfg(feature = "playwright-e2e")]
pub use watcher::flush_all_watchers;
pub use watcher::{init_watcher_manager, update_debounce_ms};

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
    manager.register(
        &cmdr_fs::volume::root_volume_id(),
        crate::volumes::root_volume(crate::volume_host::host()),
    );
    manager.set_default("root");

    // Attached volumes and cloud drives are discovered and registered OFF the main
    // thread. `init_volume_manager` runs inside the Tauri `setup` closure (the main
    // thread), and volume discovery touches per-mount metadata that can block for
    // many seconds on a hung network mount; doing it synchronously here froze the
    // whole app at launch, past the point where it could even be force-quit. Root
    // is enough for the default pane; the rest register a moment later and the
    // `volumes-changed` re-emit refreshes the switcher (and SMB connection state).
    // See `crates/cmdr-volumes/src/discovery/DETAILS.md` § "Hung mounts".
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
        let attached = crate::volumes::get_attached_volumes(crate::volume_discovery::row_sources());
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

        crate::volume_discovery::cloud_drives()
            .register_found(&crate::volumes::get_cloud_drives(crate::volume_discovery::row_sources()));
    }

    // Register mounted volumes, cloud drives, and network mounts (Linux)
    #[cfg(target_os = "linux")]
    {
        use cmdr_fs::log_private::LogPrivate;

        let locations = crate::volume_discovery::list_locations();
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

#[cfg(all(test, target_os = "macos"))] // The FSEvents half of the watch
mod watcher_fsevents_test;
#[cfg(test)]
mod watcher_incremental_test;
#[cfg(all(test, not(target_os = "macos")))] // The `notify` half, which macOS doesn't build
mod watcher_notify_test;
#[cfg(test)]
mod watcher_test;
