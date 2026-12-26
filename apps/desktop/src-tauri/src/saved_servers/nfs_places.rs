//! The saved entry an NFS target describes, the identity it asks as, and its dial.

use super::{ServerConnectOutcome, outcome_from_nfs};
use crate::network::nfs_known_places::KnownNfsPlace;
use crate::network::nfs_volume_wiring;
use cmdr_saved_servers::ServerTarget;

/// The saved entry an NFS target describes, and the SERVER's name it carried,
/// or `None` for a target of another protocol. ❗ `pinned: true` is only ever
/// read for a NEW entry (`nfs_known_places::remember` keeps a stored pin). The
/// name is the server's, so it travels beside the entry, ❌ never in it.
pub(super) fn nfs_place(target: ServerTarget) -> Option<(KnownNfsPlace, String)> {
    let ServerTarget::Nfs {
        display_name,
        host,
        port,
        export,
        uid,
        gid,
        other_gids,
        start_folder,
        auto_reconnect,
    } = target
    else {
        return None;
    };
    let place = KnownNfsPlace {
        host: host.trim().to_string(),
        port,
        export: export.trim().to_string(),
        uid,
        gid,
        other_gids,
        start_folder: start_folder.filter(|folder| !folder.trim().is_empty()),
        auto_reconnect,
        pinned: true,
        last_connected_at: String::new(),
    };
    Some((place, display_name))
}

/// This process's own uid and groups: the identity the add form falls back to when it can't read
/// who owns an export, and the one an NFS server saved without contact takes. On Windows, which
/// has no uid, that's `nobody` (`cmdr-nfs`' `dial/platform/windows.rs`).
pub(crate) fn this_mac_identity() -> cmdr_nfs::NfsIdentity {
    let process = cmdr_nfs::NfsIdentity::of_this_process();
    cmdr_nfs::NfsIdentity {
        other_gids: other_groups(process.gid, &process.other_gids),
        ..process
    }
}

/// The groups worth offering beside the primary `gid`: each once, in the OS's order, and
/// ❌ never group 0, which no guess claims (`cmdr_nfs::guess_identity`'s rule for the export's
/// files too).
fn other_groups(gid: u32, groups: &[u32]) -> Vec<u32> {
    let mut others = Vec::new();
    for group in groups {
        if *group != 0 && *group != gid && !others.contains(group) {
            others.push(*group);
        }
    }
    others
}

/// Dials an NFS target the user just typed (`connect_server`'s NFS arm).
pub(crate) async fn connect(target: ServerTarget, attempt_id: &str) -> ServerConnectOutcome {
    let Some((place, server_name)) = nfs_place(target) else {
        return ServerConnectOutcome::Unreachable;
    };
    outcome_from_nfs(
        nfs_volume_wiring::connect_and_register(crate::network_host::network(), &server_name, place, attempt_id).await,
    )
}

#[cfg(test)]
#[path = "nfs_places_test.rs"]
mod nfs_places_test;
