//! The resolver over the app's earlier-roots record. The pure resolver's table tests live
//! with it in `cmdr-agent-tools` (`src/place/resolve_tests.rs`).

use super::*;
use crate::location::facts::RootHistory;
use crate::tools::resources::volumes::VolumeKind;
use cmdr_fs::volume::ConnectionState;

const TAILSCALE: &str = "smb-100-64-0-10-445-testshare-test_user_3";
const LAN: &str = "smb-192-168-50-10-445-testshare-test_user_3";

fn volume(id: &str, name: &str, kind: VolumeKind, root: &str, live: bool) -> VolumeFact {
    VolumeFact {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        root: root.to_string(),
        live,
        connection_state: match (kind, live) {
            (VolumeKind::Local, _) => None,
            (_, true) => Some(ConnectionState::OsMount),
            (_, false) => Some(ConnectionState::Saved),
        },
        earlier_roots: Vec::new(),
        index: IndexSources::none(id),
        share: None,
    }
}

/// The boot disk, the NAS saved over Tailscale at its last root `/Volumes/testshare`,
/// and the same NAS live over the LAN at `/Volumes/testshare-1`.
fn facts() -> VolumeFacts {
    VolumeFacts {
        volumes: vec![
            volume("root", "Macintosh HD", VolumeKind::Local, "/", true),
            volume(
                TAILSCALE,
                "testshare on 100.64.0.10",
                VolumeKind::Smb,
                "/Volumes/testshare",
                false,
            ),
            volume(
                LAN,
                "testshare on testnas",
                VolumeKind::Smb,
                "/Volumes/testshare-1",
                true,
            ),
        ],
        mount_areas: vec!["/Volumes".to_string()],
    }
}

fn named(id: &str, path: &str) -> LocationInput {
    LocationInput {
        volume_id: Some(id.to_string()),
        path: path.to_string(),
    }
}

/// The earlier root comes from the facts shell's mount-event record: the share
/// arrived at `/Volumes/testshare-1`, then again at `/Volumes/testshare-2`.
#[test]
fn a_named_live_volume_whose_root_moved_rebases_the_path() {
    let history = RootHistory::default();
    history.record(LAN, "/Volumes/testshare-1");
    history.record(LAN, "/Volumes/testshare-2");
    let mut facts = facts();
    let lan = facts.volumes.iter_mut().find(|v| v.id == LAN).expect("the LAN share");
    lan.root = "/Volumes/testshare-2".to_string();
    lan.earlier_roots = history.earlier_roots(LAN, "/Volumes/testshare-2");

    let resolved = resolve(&facts, &named(LAN, "/Volumes/testshare-1/documents/invoices")).expect("rebased");
    assert_eq!(resolved.location.path, "/Volumes/testshare-2/documents/invoices");
    assert_eq!(
        resolved.rebased_from.as_deref(),
        Some("/Volumes/testshare-1/documents/invoices")
    );
}
