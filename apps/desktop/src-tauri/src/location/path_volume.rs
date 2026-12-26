//! Which volume a path is on, for text the frontend, a tool, or a menu sent.
//!
//! The one path→volume resolver ([`resolve_path_to_volume`]): protocol arms first, from cached
//! state, the mount table otherwise. The commands that answer it are `commands/volumes.rs`, and the
//! favorites add gate (`favorite_gate.rs`) asks it too.

use serde::Serialize;
use tokio::time::Duration;

use crate::volume_listing;
use crate::volumes::{LocationCategory, NETWORK_FS_TYPE, VolumeInfo};
use crate::wire_path::app_path;
use cmdr_fs::deadline::blocking_with_timeout_flag;

pub(crate) const VOLUME_TIMEOUT: Duration = Duration::from_secs(2);

/// Result of resolving a path to its containing volume.
/// Unlike `TimedOut<Option<VolumeInfo>>`, `timed_out: true` means "the filesystem
/// didn't respond, we genuinely don't know" (not "here's a fallback").
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathVolumeResolution {
    pub volume: Option<VolumeInfo>,
    pub timed_out: bool,
}

/// Whether a ROUTE serves the wire path `text` (inside an archive, a repo's `.git` trees, a
/// snapshot), asked of its app path. Text that's no app path, or holds a `..`, routes nowhere:
/// no route serves a place no app path names.
pub(crate) fn routes_over_its_parent(text: &str) -> bool {
    matches!(app_path(text), Ok(Some(path)) if crate::volume_registry::app_path_routes_over_its_parent(&path))
}

/// Shared body of `resolve_path_volume` with an injectable filesystem timeout.
/// Production passes [`VOLUME_TIMEOUT`]; tests that exercise resolver correctness use a generous
/// timeout so blocking-pool scheduling contention cannot masquerade as a missing volume.
pub(crate) async fn resolve_path_volume_with_timeout(path: String, fs_timeout: Duration) -> PathVolumeResolution {
    let (volume, timed_out) = resolve_path_to_volume(path, fs_timeout).await;
    PathVolumeResolution { volume, timed_out }
}

/// Shared body for `resolve_path_volume` and `resolve_location`: resolves a path
/// to its containing volume via protocol dispatch (`mtp://` → matching connected
/// storage, `smb://` → the virtual `network` volume) or, for filesystem paths,
/// the mount table under `fs_timeout`. Returns the volume (if any) and whether it
/// timed out.
pub(crate) async fn resolve_path_to_volume(path: String, fs_timeout: Duration) -> (Option<VolumeInfo>, bool) {
    // Device protocol dispatch (`mtp://`, `adb://`): whichever provider's
    // storage the path falls under, from its CACHED list. ❗ This NEVER dials:
    // resolution runs for a restored tab, Go to path, a drag, and every lap of a
    // frontend retry, so a dial here turns a loop on a failing listing into
    // hundreds of failed dials a second. An ADB phone is listed before it's
    // dialed, and the pane standing on it is the one dialer
    // (`src/lib/file-explorer/pane/connect/device-connect.svelte.ts`).
    if path.starts_with("mtp://") || path.starts_with("adb://") {
        return (crate::device_volumes::device_volume_for_path(&path).await, false);
    }

    // SFTP, WebDAV, S3, and NFS paths → the registered volume, or the saved place whose
    // prefix they carry. ❗ This arm NEVER dials either: a restored tab resolves
    // at launch, and four servers connecting there is
    // four Keychain reads and four network waits nobody asked for. Activating
    // the row is what brings it to life.
    if ["sftp://", "webdav://", "s3://", "nfs://"]
        .iter()
        .any(|scheme| path.starts_with(scheme))
    {
        return (crate::server_volumes::server_volume_for_path(&path), false);
    }

    // In-app-only SMB paths (`smb-in-app://…`) → the registered direct volume
    // serving that root. ❗ Before the `smb://` arm and matched by the
    // registry's own root set, never by parsing the root back into a server:
    // the registered root is the truth, and an unregistered one (the share
    // disconnected, a restored tab) answers `None` here rather than dialing.
    if crate::network::smb_in_app_only::is_in_app_root(&path) {
        let manager = crate::volume_registry::get_volume_manager();
        let volume = manager
            .mount_id_for_path(&path)
            .and_then(|id| manager.get(&id).map(|volume| (id, volume)));
        return (
            volume.map(|(id, volume)| VolumeInfo {
                id,
                name: volume.name().to_string(),
                path: volume.root().wire().into_owned(),
                category: LocationCategory::Network,
                icon: None,
                is_ejectable: false,
                fs_type: Some("smbfs".to_string()),
                supports_trash: false,
                mount_is_read_only: false,
                is_disk_image: false,
                shares_disk_with_others: false,
                is_cloud_mount: false,
                case_sensitive: crate::volumes::SMB_SHARE_CASE_SENSITIVE,
                connection_state: volume.connection_state(),
                pinned: None,
                landing_path: None,
                device_readiness: None,
                usb_speed: None,
                capabilities: None,
                favorite_target: None,
                root_label: None,
                mount_account: None,
                alias_roots: Vec::new(),
            }),
            false,
        );
    }

    // SMB/network protocol paths → return the virtual network volume
    if path.starts_with("smb://") {
        return (
            Some(VolumeInfo {
                id: cmdr_fs::volume::network_volume_id(),
                name: volume_listing::SERVERS_VOLUME_NAME.to_string(),
                path: "smb://".to_string(),
                category: LocationCategory::Network,
                icon: None,
                is_ejectable: false,
                fs_type: Some(NETWORK_FS_TYPE.to_string()),
                supports_trash: false,
                mount_is_read_only: false,
                is_disk_image: false,
                shares_disk_with_others: false,
                is_cloud_mount: false,
                case_sensitive: crate::volumes::SMB_SHARE_CASE_SENSITIVE,
                connection_state: None,
                pinned: None,
                landing_path: None,
                device_readiness: None,
                usb_speed: None,
                capabilities: None,
                favorite_target: None,
                root_label: None,
                mount_account: None,
                alias_roots: Vec::new(),
            }),
            false,
        );
    }

    // `~/…`, a home folder as the app writes it (a search result's folder), means nothing to the OS:
    // macOS's `statfs` finds no such path, and Linux's prefix match lands on `/` wherever home is.
    let path = cmdr_fs::tilde::expand_tilde(&path);
    // Filesystem paths: resolve via the mount table with a timeout. A path INSIDE an
    // archive resolves to the PARENT drive (display semantics — the FE holds the parent
    // drive id, never a per-archive id), so read the `.zip`'s real location, not the
    // inner path (which isn't a real FS path). The boundary check runs inside the
    // timeout-wrapped closure so its stat can't block IPC on a hung mount.
    //
    // Only macOS strictly needs the check: its `resolve_path_volume_fast` goes through
    // `statfs`, which fails on the inner path and would answer `None`. Linux's is a
    // longest-prefix match over `/proc/mounts` that never fails, so it lands on the same
    // drive either way. Shared regardless, so the contract is stated rather than
    // inherited from one resolver's failure mode — a stat-based fast path on Linux would
    // otherwise start returning `None` here with nothing to catch it.
    let confirmer = crate::volume_registry::get_volume_manager().archive_confirmer();
    let share_label = crate::network::smb_share_label::mounted;
    let result = blocking_with_timeout_flag(fs_timeout, None, move || {
        // The archive's own file, read as the OS spells it; text that's no app path (or
        // holds a `..`) has no archive to split off and goes as sent.
        let archive_file = crate::wire_path::read_on_volume(&path)
            .ok()
            .and_then(|app_path| confirmer.confirm_on_disk(&app_path))
            .and_then(|(zip_path, _inner, _format)| crate::app_text::native(&zip_path.to_text()));
        match archive_file {
            Some(zip_path) => crate::volumes::resolve_path_volume_fast(&zip_path.to_string_lossy(), share_label),
            None => crate::volumes::resolve_path_volume_fast(&path, share_label),
        }
    })
    .await;
    (result.data, result.timed_out)
}
