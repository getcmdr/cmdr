//! Every server the user has saved, across every store, as the Servers list reads them.

mod nfs_servers;
mod s3_accounts;
pub(crate) mod smb_hosts;
mod wire;

use nfs_servers::nfs_servers;
use s3_accounts::s3_accounts;
use smb_hosts::smb_hosts;
pub use wire::{SavedPlace, SavedServer, ServerNameSource, ServerProtocol, ServerTarget};

use crate::network::webdav_known_servers::webdav_params;
use crate::network::{known_shares, manual_servers, sftp_known_servers, webdav_known_servers};
use cmdr_fs::volume::VolumeId;

/// The listing, over a manual-server list the caller supplies.
///
/// ❗ Cached state only, ❌ never the wire: the Servers list re-lists from this on every
/// `volumes-changed`, and a probe here would turn a refresh into a round of
/// network traffic.
///
/// The manual SMB store reads a FILE through an `AppHandle`, and the union itself
/// is a pure fold that a cell can drive: the share store and the discovery list
/// come in as arguments too, so a cell never races another over the
/// process-global copies.
pub(crate) fn listing(
    manual: Vec<manual_servers::ManualServerEntry>,
    known: Vec<known_shares::KnownNetworkShare>,
    hosts: &[crate::network::NetworkHost],
) -> Vec<SavedServer> {
    let manager = crate::file_system::volume::manager::get_volume_manager();
    // The app roots, from the module that mints them for the volume listing, so
    // the Servers list's rows and the switcher's rows spell one prefix.
    let app_roots: std::collections::HashMap<VolumeId, String> = crate::server_volumes::server_places()
        .into_iter()
        .map(|place| (place.id, place.app_root))
        .collect();
    let mut servers = Vec::new();

    for entry in sftp_known_servers::all() {
        let volume_id = cmdr_fs::volume::sftp_volume_id(&entry.host, entry.port, &entry.username);
        let Some(app_root) = app_roots.get(&volume_id).cloned() else {
            log::warn!(target: "volume", "a saved SFTP server has no place in the volume listing; leaving it out");
            continue;
        };
        let place = SavedPlace {
            connected: manager.get(volume_id.as_str()).is_some(),
            volume_id: volume_id.into_unswept(),
            name: entry.label(),
            pinned: entry.pinned,
            app_root,
            username: Some(entry.username),
            auto_reconnect: Some(entry.auto_reconnect),
        };
        let name_source = ServerNameSource::of_account(&entry.display_name);
        servers.push(server_of_only_place(
            place,
            ServerProtocol::Sftp,
            name_source,
            format!("{}:{}", entry.host, entry.port),
            entry.last_connected_at,
        ));
    }

    for entry in webdav_known_servers::all() {
        let Some(params) = webdav_params(&entry.url, &entry.username, "/") else {
            log::warn!(target: "volume", "a saved WebDAV server's address isn't a URL any more; leaving it out of the listing");
            continue;
        };
        let volume_id = cmdr_fs::volume::webdav_volume_id(params.host(), params.port(), &entry.username);
        let Some(app_root) = app_roots.get(&volume_id).cloned() else {
            log::warn!(target: "volume", "a saved WebDAV server has no place in the volume listing; leaving it out");
            continue;
        };
        let place = SavedPlace {
            connected: manager.get(volume_id.as_str()).is_some(),
            volume_id: volume_id.into_unswept(),
            name: entry.label(),
            pinned: entry.pinned,
            app_root,
            username: Some(entry.username),
            auto_reconnect: Some(entry.auto_reconnect),
        };
        let name_source = ServerNameSource::of_account(&entry.display_name);
        servers.push(server_of_only_place(
            place,
            ServerProtocol::Webdav,
            name_source,
            entry.url,
            entry.last_connected_at,
        ));
    }

    servers.extend(s3_accounts(manager, &app_roots));
    servers.extend(nfs_servers(manager, &app_roots));
    servers.extend(smb_hosts(manual, known, hosts));
    servers
}

/// The server row of an account that is one place (SFTP, WebDAV): the two are one saved
/// entry, so the row takes its id, name, pin, and switch from the place.
fn server_of_only_place(
    place: SavedPlace,
    protocol: ServerProtocol,
    name_source: ServerNameSource,
    address: String,
    last_connected_at: String,
) -> SavedServer {
    SavedServer {
        id: place.volume_id.clone(),
        protocol,
        display_name: place.name.clone(),
        name_source,
        address,
        username: place.username.clone(),
        pinned: place.pinned,
        last_connected_at: Some(last_connected_at),
        auto_reconnect: place.auto_reconnect,
        awaiting_first_connect: false,
        saved_from_mount: false,
        places: vec![place],
    }
}

/// Every saved server as the Servers list reads it, plus each SMB host with the store rows
/// behind it (its address and port live there, not on the row), read from the
/// stores as they are now. For a caller that CHECKS against what's saved (Ask
/// Cmdr's server proposals) rather than showing it.
///
/// ❗ Cached state only, like [`listing`].
pub(crate) fn saved_now<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> (Vec<SavedServer>, Vec<smb_hosts::SmbHostGroup>) {
    let manual = manual_servers::all(app);
    let known = known_shares::get_all_known_shares();
    let hosts = crate::network::fresh_discovered_hosts();
    let smb = smb_hosts::smb_host_groups(manual.clone(), known.clone(), &hosts);
    (listing(manual, known, &hosts), smb)
}

#[cfg(test)]
#[path = "listing_test.rs"]
mod listing_test;
