//! Servers behind mounted shares: Cmdr saves the SERVER of every SMB share the kernel
//! has mounted (Finder's, `mount_smbfs`'s, anyone's), so it shows in the Servers list
//! and stays there after the share unmounts. A child of `manual_servers` so it shares
//! that store's lock and file helpers.
//!
//! ❗ **Only the server, ❌ never a share**: only Cmdr's own mounts save a share
//! (`smb_saved_shares.rs`), and a share the person never opened in Cmdr is no history.
//!
//! ❗ **Nothing here touches the network or a mount**: the mount table
//! (`volumes::smb_mounts`, ❌ never a `statfs` per mount, which hangs on a dead share),
//! the two stores, and discovery's memory. The saved entry is `saved_from_mount`, which
//! keeps it out of the discovery list and so out of anything that lists shares unasked
//! (#324), until a mount through Cmdr makes it ordinary (`note_first_connect`).
//!
//! ❗ **Keyed by the mount's own spelling** (`statfs`'s, port included), ❌ never by the
//! address discovery resolves it to: that flips between an IP and a `.local` name with
//! discovery timing, so launches would save one NAS again and again. An mDNS service
//! name (`Testnas._smb._tcp.local`) is keyed by its `.local` hostname, which the
//! Servers list pairs with the discovered host of that name.

use crate::network::live_volumes::VolumeNews;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use log::info;

use super::{
    MANUAL_SERVERS_FILENAME, ManualServerEntry, generate_server_id, get_store_lock, read_store_from_path,
    try_write_store_to_path,
};
use crate::network::NetworkHost;
use crate::network::known_shares::KnownNetworkShare;
use crate::network::server_identity::SmbServer;
use crate::network::server_list_file::UnsavedReason;
use crate::volumes::SmbMountInfo;

/// SMB's port when a share-history row names none.
const SMB_PORT: u16 = 445;

/// The pauses before each new try at a save that didn't land. The person did nothing here, so no
/// notice: a save that never lands waits for the next mount or launch.
const SAVE_RETRY_PAUSES: [Duration; 2] = [Duration::from_millis(100), Duration::from_secs(1)];

/// Saves the server of every SMB share mounted now that no store knows yet, and tells
/// the Servers list when one was. Runs at launch and on every mount event.
///
/// ❗ Blocking (two small file reads, maybe a write): call it off the main thread.
pub fn remember_mounted_servers(data_dir: Option<&Path>, news: &dyn VolumeNews) {
    let Some(path) = data_dir.map(|dir| dir.join(MANUAL_SERVERS_FILENAME)) else {
        return;
    };
    let Some(mounts) = crate::volumes::smb_mounts() else {
        return;
    };
    let mounts: Vec<SmbMountInfo> = mounts.into_iter().map(|(_, info)| info).collect();
    if mounts.is_empty() {
        return;
    }
    let hosts = crate::network::fresh_discovered_hosts();
    let to_save = servers_to_save(
        &mounts,
        &read_store_from_path(&path).servers,
        &crate::network::known_shares::get_all_known_shares(),
        &hosts,
    );
    if to_save.is_empty() {
        return;
    }
    let mut saved = save_at_path(&path, &to_save, &hosts);
    for pause in SAVE_RETRY_PAUSES {
        if saved.is_ok() {
            break;
        }
        std::thread::sleep(pause);
        saved = save_at_path(&path, &to_save, &hosts);
    }
    let Ok(saved) = saved else {
        return; // Logged by the save.
    };
    if saved > 0 {
        info!(target: "cmdr_lib::network::manual_servers::mounted", "Saved {saved} SMB server(s) a share was mounted from, so they stay in the Servers list");
        news.volumes_changed();
    }
}

/// The servers `mounts` come from that neither store lists yet, each once, in mount
/// order. Pure.
pub(super) fn servers_to_save(
    mounts: &[SmbMountInfo],
    entries: &[ManualServerEntry],
    known: &[KnownNetworkShare],
    hosts: &[NetworkHost],
) -> Vec<SmbServer> {
    let mut to_save: Vec<SmbServer> = Vec::new();
    for info in mounts {
        let server = keyed_server(info);
        if is_local_fixture_or_tunnel(&server) {
            continue;
        }
        let saved = is_saved(&server, entries, hosts);
        let in_history = known
            .iter()
            .any(|row| history_names(row).iter().any(|named| named.is(&server, hosts)));
        let queued = to_save.iter().any(|queued| queued.is(&server, hosts));
        if !saved && !in_history && !queued {
            to_save.push(server);
        }
    }
    to_save
}

/// Whether `server` is on this same machine, off SMB's own port: a test fixture or a tunnel, which a
/// mount alone doesn't make a server to keep (#2416). Adding it, or opening it in Cmdr, still does.
fn is_local_fixture_or_tunnel(server: &SmbServer) -> bool {
    let host = server.host().trim_start_matches('[').trim_end_matches(']');
    let on_this_machine =
        host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback());
    on_this_machine && server.port() != SMB_PORT
}

/// Whether an entry already is `server`, under any name discovery pairs it with.
fn is_saved(server: &SmbServer, entries: &[ManualServerEntry], hosts: &[NetworkHost]) -> bool {
    let id = generate_server_id(server.host(), server.port());
    entries
        .iter()
        .any(|entry| entry.id == id || SmbServer::new(&entry.address, entry.port).is(server, hosts))
}

/// The server a mount is from, spelled the way it's saved: the mount's own spelling,
/// except an mDNS service name, which is no hostname and becomes its `.local` one.
fn keyed_server(info: &SmbMountInfo) -> SmbServer {
    if crate::network::smb_server_address::is_service_name(&info.server) {
        let instance = info.server.split("._").next().unwrap_or(&info.server);
        return SmbServer::new(&crate::network::service_name_to_hostname(instance), info.port);
    }
    SmbServer::new(&info.server, info.port)
}

/// The servers a share-history row names: where its mount dialed, on its port, and the
/// name it was filed under (a discovery name, `host:port` off 445).
fn history_names(row: &KnownNetworkShare) -> Vec<SmbServer> {
    let mut names = vec![SmbServer::from_name(&row.server_name)];
    if let Some(address) = &row.address {
        names.push(SmbServer::new(address, row.port.unwrap_or(SMB_PORT)));
    }
    names
}

/// Writes an entry for each of `servers` the store at `path` doesn't hold yet, and answers how
/// many it wrote. ❗ Asked again under the lock, and as [`servers_to_save`] asks it: several passes
/// can run at once, and another may have saved the same server by another of its names meanwhile.
pub(super) fn save_at_path(path: &Path, servers: &[SmbServer], hosts: &[NetworkHost]) -> Result<usize, UnsavedReason> {
    let _guard = get_store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = read_store_from_path(path);
    let mut wrote = 0;
    for server in servers {
        if is_saved(server, &store.servers, hosts) {
            continue;
        }
        store.servers.push(ManualServerEntry {
            id: generate_server_id(server.host(), server.port()),
            display_name: String::new(),
            address: server.host().to_string(),
            port: server.port(),
            added_at: cmdr_fs::timestamps::now_rfc3339(),
            username: None,
            awaiting_first_connect: false,
            saved_from_mount: true,
        });
        wrote += 1;
    }
    if wrote > 0 {
        try_write_store_to_path(path, &store)?;
    }
    Ok(wrote)
}

#[cfg(test)]
#[path = "manual_servers_mounted_test.rs"]
mod tests;
