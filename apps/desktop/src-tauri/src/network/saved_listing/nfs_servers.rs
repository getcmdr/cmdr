//! The NFS half of the saved-server listing: a server's saved exports grouped into
//! one server.

use super::wire::{SavedPlace, SavedServer, ServerNameSource, ServerProtocol};
use crate::network::nfs_known_places::{self, KnownNfsPlace};
use cmdr_fs::volume::VolumeId;

/// Every saved NFS place, grouped under its SERVER: one [`SavedServer`] per host
/// plus port, its places the saved exports, each with its own id, pin, and
/// switch.
///
/// ❗ The server's id is its ROOT export's place id
/// (`nfs_known_places::server_id`), which names the server whether or not that
/// export is saved, the way an S3 account's id is its root place's. The server
/// row carries no pin of its own: its places do.
///
/// ❗ The server row carries the NAME (the one a person typed, else the host),
/// and each export reads as its own path (`nfs_known_places::place_label`).
pub(super) fn nfs_servers(
    manager: &crate::file_system::volume::manager::VolumeManager,
    app_roots: &std::collections::HashMap<VolumeId, String>,
) -> Vec<SavedServer> {
    let mut servers: Vec<SavedServer> = Vec::new();
    for entry in nfs_known_places::all() {
        let volume_id = entry.volume_id();
        let Some(app_root) = app_roots.get(&volume_id).cloned() else {
            log::warn!(target: "volume", "a saved NFS place has no place in the volume listing; leaving it out");
            continue;
        };
        let server_id = entry.server_id();
        let place = SavedPlace {
            connected: manager.get(volume_id.as_str()).is_some(),
            volume_id: volume_id.into_unswept(),
            name: nfs_known_places::place_label(&entry),
            pinned: entry.pinned,
            app_root,
            // ❗ No account: the uid is a setting of the place, ❌ not who it's
            // opened as in the sense a password would mean.
            username: None,
            auto_reconnect: Some(entry.auto_reconnect),
        };
        match servers.iter_mut().find(|server| server.id == server_id.as_str()) {
            Some(server) => {
                server.places.push(place);
                if server.last_connected_at.as_deref() < Some(entry.last_connected_at.as_str()) {
                    server.last_connected_at = Some(entry.last_connected_at.clone());
                }
            }
            None => servers.push(SavedServer {
                id: server_id.into_unswept(),
                protocol: ServerProtocol::Nfs,
                display_name: nfs_known_places::server_label(&entry),
                name_source: ServerNameSource::of_account(&nfs_known_places::server_name(&entry)),
                address: address(&entry),
                username: None,
                pinned: false,
                last_connected_at: Some(entry.last_connected_at.clone()),
                auto_reconnect: Some(entry.auto_reconnect),
                places: vec![place],
                awaiting_first_connect: false,
                saved_from_mount: false,
            }),
        }
    }
    servers
}

/// What the Servers list shows as an NFS server's address: the host, and the port only
/// when the address named one. An IPv6 literal goes in brackets before a port.
fn address(entry: &KnownNfsPlace) -> String {
    match entry.port {
        None => entry.host.clone(),
        Some(port) if entry.host.contains(':') => format!("[{}]:{port}", entry.host),
        Some(port) => format!("{}:{port}", entry.host),
    }
}
