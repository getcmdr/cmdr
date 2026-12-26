//! The SFTP, WebDAV, S3, and NFS places the app knows, whatever their protocol: the one list of
//! them, what a saved place is called and where it's rooted, and the one way its session goes.
//!
//! ❗ **The list is cached state only, never the wire.** It's read on every `volumes-changed`, so
//! a probe here would turn a refresh into a round of network traffic. `server_volumes.rs` turns
//! the places into rows of the volume list.

use crate::network::live_volumes::LiveVolumes;
use cmdr_fs::volume::remote_paths::RemoteRoot;
use cmdr_fs::volume::{BackendKind, ConnectionState, VolumeId};
use cmdr_volumes::VolumeManager;

use crate::network::{
    nfs_known_places, nfs_volume_wiring, s3_known_places, s3_volume_wiring, sftp_known_servers, sftp_volume_wiring,
    smb_in_app_only, webdav_known_servers, webdav_volume_wiring,
};
use cmdr_saved_servers::server_fields;

/// One SFTP, WebDAV, S3, or NFS place, from the stores and the registry.
#[derive(Debug, Clone)]
pub(crate) struct ServerPlace {
    /// The volume id, from the same funnel the registry keys on.
    pub id: VolumeId,
    /// What the UI calls it: the stored name, or `username@host` for a server
    /// nobody named (the stores' `label()`).
    pub name: String,
    /// The app-facing root: `<prefix><remote root>`
    /// (`cmdr_fs::volume::remote_paths`).
    pub app_root: String,
    /// Where opening the place lands when that isn't `app_root`, as an app path: the
    /// saved start folder, else, for a CONNECTED SFTP server, the account's home folder
    /// (`server_fields::landing_folder`). `None` when there is neither, when the
    /// root doesn't hold it, and for a live volume nothing saved.
    ///
    /// ❗ The one place a landing is decided. Nothing knows a home before the server
    /// said it, so an SFTP place's landing can appear as it connects.
    pub landing_path: Option<String>,
    /// `"sftp"`, `"webdav"`, `"s3"`, or `"nfs"`. ❗ Load-bearing beyond display: the MCP volumes
    /// resource keys `kind` on it, and the frontend's `volumeKindFor` reads it
    /// AHEAD of the `category === 'network'` arm, so a row without it is an SMB
    /// pane.
    pub fs_type: &'static str,
    /// Whether this place belongs in the volume switcher. ❗ The user's own cap
    /// on how many saved things crowd their disks, so the listing honors it and
    /// the resolver ignores it.
    pub pinned: bool,
    /// How live the session is: `Direct` for a registered volume, `Saved` for a
    /// server that is only remembered.
    pub state: ConnectionState,
}

/// Every SFTP and WebDAV place the app knows: one per saved server, marked
/// `Direct` when a volume under its id is registered right now, plus one per
/// registered volume nothing has saved.
///
/// ❗ Includes UNPINNED servers. Pins govern the switcher, not identity, and a
/// tab restored onto an unpinned server still has to find its way home. The
/// listing filters; the resolver does not.
///
/// ❗ The "registered volume nothing has saved" sweep covers a REAL window, ❌
/// not a hypothetical one: `forget_server` removes the store entry first, emits
/// `VolumeUnmounted`, and only THEN disconnects, so between the removal and the
/// disconnect a live session has no saved row. ❌ Don't delete the sweep on the
/// reading that the order makes it unnecessary — it doesn't, and what a volume
/// with no row costs is a pane standing on one the switcher denies exists. The
/// cost of keeping it is one pass over a registry snapshot.
pub(crate) fn server_places(volumes: &VolumeManager) -> Vec<ServerPlace> {
    let registered = |id: &str, kind: BackendKind| {
        volumes
            .get(id)
            .filter(|volume| volume.backend_kind() == kind)
            .map(|volume| volume.connection_state().unwrap_or(ConnectionState::Direct))
    };

    let mut places = Vec::new();
    for server in sftp_known_servers::all() {
        let id = cmdr_fs::volume::sftp_volume_id(&server.host, server.port, &server.username);
        let root = RemoteRoot::new(
            cmdr_fs::volume::sftp_app_root(&server.host, server.port, &server.username),
            std::path::Path::new(&server.remote_root),
        );
        let home = volumes
            .get(&id)
            .and_then(|volume| sftp_volume_wiring::home_folder(volume.as_ref()));
        places.push(ServerPlace {
            state: registered(id.as_str(), BackendKind::Sftp).unwrap_or(ConnectionState::Saved),
            id,
            name: server.label(),
            app_root: root.app_root().wire().into_owned(),
            landing_path: landing_under(
                &root,
                &server.remote_root,
                server.start_folder.as_deref(),
                home.as_deref(),
            ),
            fs_type: "sftp",
            pinned: server.pinned,
        });
    }
    for server in webdav_known_servers::all() {
        let Some((host, port)) = server.endpoint() else {
            // A stored URL that no longer parses names no server. ❌ Not a
            // panic and not a guess: the row simply isn't offered.
            log::warn!(target: "volume", "a saved WebDAV server's address isn't a URL any more; skipping its row");
            continue;
        };
        let id = cmdr_fs::volume::webdav_volume_id(&host, port, &server.username);
        let root = RemoteRoot::new(
            cmdr_fs::volume::webdav_app_root(&host, port, &server.username),
            std::path::Path::new(&server.remote_root),
        );
        places.push(ServerPlace {
            state: registered(id.as_str(), BackendKind::Webdav).unwrap_or(ConnectionState::Saved),
            id,
            name: server.label(),
            app_root: root.app_root().wire().into_owned(),
            landing_path: landing_under(&root, &server.remote_root, server.start_folder.as_deref(), None),
            fs_type: "webdav",
            pinned: server.pinned,
        });
    }

    for entry in s3_known_places::all() {
        let Ok(params) = entry.params() else {
            log::warn!(target: "volume", "a saved S3 place's provider no longer makes an endpoint; skipping its row");
            continue;
        };
        let id = cmdr_saved_servers::s3_place_id(&params);
        let root = RemoteRoot::new(
            cmdr_fs::volume::s3_app_root(params.host(), params.port(), params.access_key_id()),
            std::path::Path::new(&params.remote_root()),
        );
        places.push(ServerPlace {
            state: registered(id.as_str(), BackendKind::S3).unwrap_or(ConnectionState::Saved),
            id,
            // A bucket by its own name, the account root by its account's.
            name: s3_known_places::place_label(&entry),
            app_root: root.app_root().wire().into_owned(),
            // An S3 place has no start folder: a bucket place IS its landing.
            landing_path: None,
            fs_type: "s3",
            pinned: entry.pinned,
        });
    }

    for entry in nfs_known_places::all() {
        let params = entry.params();
        let id = params.volume_id();
        // The export IS the root: an NFS place's paths are export-relative.
        let root = RemoteRoot::new(params.app_root(), std::path::Path::new("/"));
        places.push(ServerPlace {
            state: registered(id.as_str(), BackendKind::Nfs).unwrap_or(ConnectionState::Saved),
            id,
            // An export by its own path, the root export by its server's name.
            name: nfs_known_places::place_label(&entry),
            // ❗ The minted spelling, ❌ not `root.app_root()`'s trailing-slash
            // one: `server-path-utils.ts` mints this exact string.
            app_root: params.app_root(),
            landing_path: landing_under(&root, "/", entry.start_folder.as_deref(), None),
            fs_type: "nfs",
            pinned: entry.pinned,
        });
    }

    // ❗ And every REGISTERED server volume the stores don't know about, so a
    // live session is never a ghost. `forget_server` removes the saved entry
    // before it disconnects, and in that window a volume with no row is one a
    // pane can sit on while the switcher denies it exists.
    for (id, volume) in volumes.list_volumes_with_handles() {
        let fs_type = match volume.backend_kind() {
            BackendKind::Sftp => "sftp",
            BackendKind::Webdav => "webdav",
            BackendKind::S3 => "s3",
            BackendKind::Nfs => "nfs",
            _ => continue,
        };
        if places.iter().any(|place| place.id == id) {
            continue;
        }
        places.push(ServerPlace {
            id,
            name: volume.name().to_string(),
            app_root: volume.root().wire().into_owned(),
            // No saved entry, so no start folder: it lands at its root.
            landing_path: None,
            fs_type,
            // Nothing saved says otherwise, and a live session earns its
            // switcher row through the session rather than through a pin.
            pinned: false,
            state: volume.connection_state().unwrap_or(ConnectionState::Direct),
        });
    }
    places
}

/// Where a place lands (`server_fields::landing_folder`) as the app path a pane
/// opens, or `None` for the root.
///
/// ❗ Silent where `server_fields::start_folder_for_root` logs: the list is
/// rebuilt on every `volumes-changed`, so a start folder the root no longer holds
/// would log once per refresh. It lands at the root either way.
fn landing_under(
    root: &RemoteRoot,
    remote_root: &str,
    start_folder: Option<&str>,
    home: Option<&str>,
) -> Option<String> {
    server_fields::landing_folder(remote_root, start_folder, home)
        .and_then(|folder| root.to_app_path(&folder))
        .map(|landing| landing.to_string_lossy().into_owned())
}

/// What a saved SMB share is called while unmounted: the mount row's own spelling
/// (`crates/cmdr-volumes/src/discovery/platform/macos/mounts.rs::network_name`), so a share reads the same greyed as it does mounted.
pub(crate) fn saved_share_name(share: &crate::network::known_shares::KnownNetworkShare) -> String {
    crate::network::smb_share_label::saved(share)
}

/// The switcher's name for a SAVED place nobody has connected (an SFTP, WebDAV, S3, or NFS
/// place, or a saved SMB share), from cached state only. `None` for any other id: a
/// registered volume names itself (`Volume::name`). Never dials.
pub(crate) fn saved_place_name(volumes: &VolumeManager, volume_id: &str) -> Option<String> {
    if let Some(place) = server_places(volumes)
        .into_iter()
        .find(|place| place.id.as_str() == volume_id)
    {
        return Some(place.name);
    }
    crate::network::known_shares::share_by_volume_id(volume_id).map(|share| saved_share_name(&share))
}

/// Where opening the place `volume_id` lands right now, as an app path, or `None` for its
/// root (`ServerPlace::landing_path`). Cached state, like the list.
pub(crate) fn landing_of(volumes: &VolumeManager, volume_id: &str) -> Option<String> {
    server_places(volumes)
        .into_iter()
        .find(|place| place.id.as_str() == volume_id)
        .and_then(|place| place.landing_path)
}

/// The app-facing root of the place `volume_id` names, for an event payload that
/// wants to say WHERE as well as which.
pub(crate) fn place_root(volumes: &VolumeManager, volume_id: &str) -> Option<String> {
    server_places(volumes)
        .into_iter()
        .find(|place| place.id.as_str() == volume_id)
        .map(|place| place.app_root)
}

/// The body of `commands::servers::disconnect_place`, so the eject path and this
/// module can drop a place's session without going through IPC.
///
/// ❗ The ONE way a place's session is dropped. Calling either wiring's
/// `disconnect` directly skips the `VolumeUnmounted` event, which is what sends a
/// pane standing on the place home.
pub(crate) async fn disconnect_place_inner(live: &LiveVolumes, volume_id: &str) -> bool {
    let root = place_root(live.registry, volume_id);
    let dropped = sftp_volume_wiring::disconnect(live, volume_id).await
        || webdav_volume_wiring::disconnect(live, volume_id).await
        || s3_volume_wiring::disconnect(live, volume_id).await
        || nfs_volume_wiring::disconnect(live, volume_id).await
        // An in-app-only SMB share: no system mount to unmount, so its
        // session drop is the disconnect (the wiring answers false for every
        // SMB volume served beside a mount).
        || smb_in_app_only::disconnect_volume(live, volume_id).await;
    if dropped {
        live.news.volume_gone(volume_id, root.as_deref().unwrap_or_default());
    }
    dropped
}
