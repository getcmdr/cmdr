//! Tauri commands for volume operations.
//!
//! One module for every OS. Everything genuinely per-platform lives a layer down in the
//! `volumes` seam; what's left up here is the same everywhere.

use serde::Serialize;
use tokio::time::Duration;

use crate::location::path_volume::{
    PathVolumeResolution, VOLUME_TIMEOUT, resolve_path_to_volume, resolve_path_volume_with_timeout,
};
use crate::location::{Location, ResolveLocationResult};
use crate::volume_listing;
use crate::volumes::{DEFAULT_VOLUME_ID, VolumeInfo};
use cmdr_fs::deadline::{TimedOut, blocking_with_timeout_flag};

use crate::file_system::volume::SpaceInfo;

/// The volume list as `list_volumes` answers it: the rows, whether the local listing timed out
/// (`TimedOut`'s meaning), and every picker row's letter, as `volumes-changed` carries them.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VolumeList {
    pub data: Vec<VolumeInfo>,
    pub timed_out: bool,
    /// The location picker's letters by row id (`favorites/letters.rs`).
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

/// Lists all mounted volumes, including connected MTP devices, each enriched
/// with what its registered backend can do, plus the picker's letters.
#[tauri::command]
#[specta::specta]
pub async fn list_volumes() -> VolumeList {
    let (data, timed_out) = volume_listing::list_with_timeout(VOLUME_TIMEOUT).await;
    let shortcuts = crate::favorites::store::published_row_shortcuts().await;
    VolumeList {
        data,
        timed_out,
        shortcuts,
    }
}

/// Gets the default volume ID (root filesystem).
#[tauri::command]
#[specta::specta]
pub fn get_default_volume_id() -> String {
    DEFAULT_VOLUME_ID.to_string()
}

/// Gets space information for the disk holding `path`, read at its nearest existing folder
/// (`get_volume_space_at_nearest_folder`, #1392).
///
/// A mounted filesystem and a device storage both have a size, so everything
/// this command can answer is [`SpaceInfo::Bounded`]. Storage with no ceiling
/// reaches the frontend through the poller's `volume-space-changed` instead,
/// which asks the registered `Volume` rather than the mount table.
///
/// For device paths (`mtp://`, `adb://`), asks the device provider instead of
/// the filesystem.
#[tauri::command]
#[specta::specta]
pub async fn get_volume_space(path: String) -> TimedOut<Option<SpaceInfo>> {
    if let Some((total_bytes, available_bytes)) = crate::device_volumes::device_space_for_path(&path).await {
        return TimedOut {
            data: Some(SpaceInfo::bounded(total_bytes, available_bytes)),
            timed_out: false,
        };
    }
    blocking_with_timeout_flag(VOLUME_TIMEOUT, None, move || {
        crate::volumes::get_volume_space_at_nearest_folder(&path)
    })
    .await
}

/// Where a restored tab recorded on volume `volume_id` at `path` opens: as stored, on the
/// volume's live root when that root moved (a drive back on another letter), or "not ready"
/// when the startup sweep hasn't registered the volume yet, so the tab keeps its stored id.
/// In-memory reads plus a bounded wait for the sweep, off the IPC thread.
/// `crate::location::last_roots::restored_tab_path` has the rule.
#[tauri::command]
#[specta::specta]
pub async fn live_volume_path(volume_id: String, path: String) -> crate::location::last_roots::RestoredTabPath {
    use crate::location::last_roots::{RestoredTabPath, restored_tab_path};
    cmdr_fs::deadline::blocking_with_timeout(RESTORED_TAB_TIMEOUT, RestoredTabPath::NotReady, move || {
        restored_tab_path(&volume_id, &path)
    })
    .await
}

/// The backend bound on [`live_volume_path`]: the sweep wait (5 s) plus headroom.
const RESTORED_TAB_TIMEOUT: Duration = Duration::from_secs(6);

/// Resolves a path to its containing volume without enumerating all volumes.
/// Reads the mount table for filesystem paths (`statfs` on macOS,
/// `/proc/self/mountinfo` on Linux; <1ms for local disks) and dispatches on
/// protocol for MTP/SMB paths. Returns `timed_out: true` if the filesystem
/// didn't respond within 2s.
#[tauri::command]
#[specta::specta]
pub async fn resolve_path_volume(path: String) -> PathVolumeResolution {
    resolve_path_volume_with_timeout(path, VOLUME_TIMEOUT).await
}

/// Resolves a path to a `Location` (`volume_id` + the path itself), the
/// canonical path→volume resolver for navigation edges. Shares the full
/// protocol dispatch with `resolve_path_volume`, so `mtp://` / `smb://` virtual
/// paths resolve correctly (calling `resolve_path_volume_fast` alone would
/// return `None` for them). `location: None` means no volume contains the path;
/// `timed_out: true` means the filesystem didn't respond. A `~/…` path comes back
/// absolute, and any other path as asked.
#[tauri::command]
#[specta::specta]
pub async fn resolve_location(path: String) -> ResolveLocationResult {
    resolve_location_inner(path, VOLUME_TIMEOUT).await
}

/// Shared body of [`resolve_location`] with an injectable filesystem timeout.
/// Production passes `VOLUME_TIMEOUT`; tests pass a generous timeout so a
/// CPU-saturated box can't trip `timed_out` before the (sub-millisecond) mount-table
/// closure is even scheduled onto the blocking pool — the flake source.
async fn resolve_location_inner(path: String, fs_timeout: Duration) -> ResolveLocationResult {
    // ❗ A pane checks its path against its volume's root as text, and `~/…` is under no root: its
    // landing counted as foreign, so Escape during the next load skipped back past that folder.
    let path = cmdr_fs::tilde::expand_tilde(&path);
    let (volume, timed_out) = resolve_path_to_volume(path.clone(), fs_timeout).await;
    ResolveLocationResult {
        location: volume.map(|v| Location {
            volume_id: v.id.into_unswept(),
            path,
        }),
        timed_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volumes::{LocationCategory, NETWORK_FS_TYPE};

    /// A generous filesystem timeout for the resolve tests: the local mount-table read
    /// completes in well under a millisecond, but the production 2 s `VOLUME_TIMEOUT`
    /// can elapse before the blocking closure is scheduled on a CPU-saturated box,
    /// flaking the `timed_out` assertion. An hour is deterministic for this work.
    const TEST_FS_TIMEOUT: Duration = Duration::from_secs(3600);

    #[tokio::test]
    async fn resolve_location_local_dir_returns_root_volume() {
        let dir = crate::test_support::TestDir::on_system_drive("resolve_location");
        let path = dir.to_string_lossy().to_string();

        let result = resolve_location_inner(path.clone(), TEST_FS_TIMEOUT).await;

        assert!(!result.timed_out);
        let location = result.location.expect("local dir should resolve to a volume");
        // A scratch folder on the system drive, which is the boot volume (`root`) on every OS.
        assert_eq!(location.volume_id, DEFAULT_VOLUME_ID);
        // The resolved path is the input path (the dir the caller wants to land on).
        assert_eq!(location.path, path);
    }

    #[tokio::test]
    async fn resolve_location_local_file_returns_root_volume() {
        let dir = crate::test_support::TestDir::on_system_drive("resolve_location");
        let file_path = dir.join("file.txt");
        std::fs::write(&file_path, b"hi").expect("write temp file");
        let path = file_path.to_string_lossy().to_string();

        let result = resolve_location_inner(path.clone(), TEST_FS_TIMEOUT).await;

        assert!(!result.timed_out);
        let location = result.location.expect("local file should resolve to a volume");
        assert_eq!(location.volume_id, DEFAULT_VOLUME_ID);
        assert_eq!(location.path, path);
    }

    /// A search result's folder reads `~/…` (`home_relative_parent`), and its path pills send that
    /// back. macOS's `statfs` finds no `~`, so there it resolved to no volume at all.
    #[tokio::test]
    async fn resolve_location_of_the_home_shorthand_names_the_folder_and_its_drive() {
        let home = cmdr_fs::tilde::expand_tilde("~");
        let direct = resolve_location_inner(home.clone(), TEST_FS_TIMEOUT).await;

        let result = resolve_location_inner("~".to_string(), TEST_FS_TIMEOUT).await;

        let location = result.location.expect("the home folder is on a volume");
        assert_eq!(
            Some(location.volume_id),
            direct.location.map(|location| location.volume_id)
        );
        assert_eq!(location.path, home);
    }

    #[tokio::test]
    async fn resolve_location_inside_an_archive_returns_the_parent_drive() {
        // A path INSIDE a `.zip` resolves to the parent drive (display semantics),
        // not `None` — so restoring a pane deep-linked inside an archive works. On
        // macOS this only works by resolving the `.zip`'s real location first; Linux
        // reaches the same answer through its prefix-matched mount table. The test
        // runs on both so neither platform can lose the behavior on its own.
        let dir = crate::test_support::TestDir::on_system_drive("resolve_location");
        let zip = dir.join("bundle.zip");
        std::fs::write(&zip, b"PK\x03\x04rest").expect("write zip magic");
        let inner = zip.join("docs/readme.txt");
        let path = inner.to_string_lossy().to_string();

        let result = resolve_location_inner(path.clone(), TEST_FS_TIMEOUT).await;

        assert!(!result.timed_out);
        let location = result
            .location
            .expect("archive-inner path should resolve to the parent drive");
        assert_eq!(location.volume_id, DEFAULT_VOLUME_ID);
        // The returned path is the full inner path the caller wants to land on.
        assert_eq!(location.path, path);
    }

    #[tokio::test]
    async fn resolve_location_unresolvable_mtp_path_returns_none() {
        // No MTP device is connected in tests, so the protocol-dispatch branch
        // finds no matching storage and yields `location: None` (proving
        // `resolve_location` runs the full dispatch, not just the local helper).
        let result = resolve_location("mtp://no-such-device/1/folder".to_string()).await;

        assert!(!result.timed_out);
        assert!(result.location.is_none());
    }

    #[tokio::test]
    async fn resolve_location_smb_path_returns_the_network_volume() {
        // An `smb://` path has no mount table entry to find, so it resolves by protocol
        // dispatch to the synthetic `network` volume rather than to nothing.
        let result = resolve_path_volume("smb://server/share/file.txt".to_string()).await;

        assert!(!result.timed_out);
        let volume = result.volume.expect("an smb:// path resolves to the network volume");
        assert_eq!(volume.id.as_str(), "network");
        assert_eq!(volume.category, LocationCategory::Network);
        // The OS's own name for an SMB mount, so the fs-type predicates recognize it.
        assert_eq!(volume.fs_type.as_deref(), Some(NETWORK_FS_TYPE));
        assert!(!volume.supports_trash, "a network share has no trash");
    }

    /// An in-app-only path with no registered volume resolves to nothing:
    /// ❌ not the `network` volume (its scheme is its own, so a restored tab
    /// on a disconnected in-app share cannot land on the Servers list by
    /// prefix) and ❌ not the boot disk (the mount table never sees it).
    /// Resolution never dials: the registered case is the registry root
    /// match `mount_id_for_path` already pins.
    #[tokio::test]
    async fn resolve_location_unregistered_in_app_path_returns_none() {
        let result = resolve_path_volume("smb-in-app://192.0.2.21:445/public/docs".to_string()).await;

        assert!(!result.timed_out);
        assert!(result.volume.is_none());
    }

    /// ❗ A remote path resolves to its own server, ❌ never to the boot disk.
    ///
    /// Without the scheme the mount table answers the LOCAL root for any
    /// absolute path it doesn't know, on both platforms, which is what would
    /// send a restored tab, a favorite, a drag, or an MCP row to `/`.
    #[tokio::test]
    async fn resolve_location_sftp_path_returns_the_saved_server_without_dialing() {
        // Routed nowhere (RFC 5737), so a dial would hang rather than reach a
        // stranger's machine: the answer coming back at all is the assertion.
        let host = "192.0.2.21";
        crate::network::sftp_known_servers::remember(crate::network::sftp_known_servers::KnownSftpServer {
            host: host.to_string(),
            port: 2222,
            username: "test_user_1".to_string(),
            display_name: "Nowhere".to_string(),
            remote_root: "/srv/data".to_string(),
            start_folder: None,
            key_file: None,
            use_agent: false,
            auto_reconnect: true,
            pinned: true,
            last_connected_at: "2026-09-06T00:00:00Z".to_string(),
        });

        let result = resolve_location_inner(
            format!("sftp://test_user_1@{host}:2222/srv/data/photos"),
            TEST_FS_TIMEOUT,
        )
        .await;

        assert!(!result.timed_out);
        let location = result.location.expect("a saved server's path resolves to that server");
        assert_eq!(
            location.volume_id,
            cmdr_fs::volume::sftp_volume_id(host, 2222, "test_user_1").into_unswept(),
            "❗ the id a `saved` row carries is the id the dial will register, so a tab survives the dial"
        );
        assert_ne!(location.volume_id, DEFAULT_VOLUME_ID, "❌ never the boot disk");
    }

    /// A remote path nothing saved matches is `None`, ❌ never the boot disk.
    #[tokio::test]
    async fn resolve_location_unknown_server_path_returns_none() {
        let result = resolve_location_inner("webdav://nobody@192.0.2.99:8080/dav/x".to_string(), TEST_FS_TIMEOUT).await;

        assert!(!result.timed_out);
        assert!(result.location.is_none());
    }

    /// ❗ An `adb://` path resolves to the LISTED phone, ❌ never by dialing it.
    ///
    /// Resolution runs for a restored tab, Go to path, a drag, and every lap of a
    /// frontend loop on a failing listing, so a resolver that dials turns such a
    /// loop into hundreds of failed dials a second against the ADB server. The
    /// pane is the one dialer (`device-connect.svelte.ts`).
    #[tokio::test]
    async fn resolve_location_adb_path_returns_the_listed_phone_without_dialing() {
        const SERIAL: &str = "R58M-Resolve-Cell";
        let fake = cmdr_adb::testing::FakeAdbServer::start(cmdr_adb::testing::FakeTree::new()).await;
        let phone = cmdr_adb::AdbDevice {
            serial: SERIAL.to_string(),
            ..cmdr_adb::testing::fake_device()
        };
        fake.push_devices(vec![phone.clone()]);
        // Aimed at the fake, so a resolver that dials is SEEN dialing rather than
        // reaching whatever `adb` this machine runs.
        // SAFETY: `std::env::set_var` is unsound only under concurrent env access. Each nextest test
        // runs in its own process, and this current-thread test sets the var before anything in it
        // reads the variable, so no other thread can be touching the environment here.
        unsafe {
            std::env::set_var("ANDROID_ADB_SERVER_PORT", fake.addr().port().to_string());
        }
        crate::adb::volume_wiring::install_device_provider();
        crate::adb::device_provider::apply_device_list(vec![phone]);

        let result = resolve_location_inner(format!("adb://{SERIAL}/sdcard"), TEST_FS_TIMEOUT).await;

        assert!(!result.timed_out);
        let location = result.location.expect("a listed phone's path resolves to its row");
        assert_eq!(
            location.volume_id,
            cmdr_fs::volume::adb_volume_id(SERIAL).into_unswept()
        );
        assert!(
            fake.requests().is_empty(),
            "❌ resolution never dials; the server saw {:?}",
            fake.requests()
        );
        crate::adb::device_provider::apply_device_list(Vec::new());
    }
}
