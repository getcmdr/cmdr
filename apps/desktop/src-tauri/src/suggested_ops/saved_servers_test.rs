//! The saved servers read as plain facts.

use super::*;
use cmdr_fs::testing::test_volume_id;
use cmdr_saved_servers::SavedPlace;

// ── The saved facts ──────────────────────────────────────────────────────────

#[test]
fn the_saved_facts_draft_each_place_and_its_smb_host() {
    use crate::network::manual_servers::ManualServerEntry;
    use crate::saved_servers::SavedEntry;
    use crate::saved_servers::test_fixtures::{sftp_entry, share_row};

    let manual = vec![ManualServerEntry {
        id: "192.0.2.77".into(),
        display_name: "Attic NAS".into(),
        address: "192.0.2.77".into(),
        port: 445,
        added_at: String::new(),
        username: Some("test_user_3".into()),
        awaiting_first_connect: false,
        saved_from_mount: false,
    }];
    let known = vec![share_row(
        "192.0.2.77",
        "media",
        Some("test_user_3"),
        Some("smb-attic-media"),
    )];
    let smb_hosts = crate::saved_servers::smb_hosts::smb_host_groups(
        crate::network_host::network().live.registry,
        manual,
        known,
        &[],
    );
    let sftp = sftp_entry("192.0.2.78", true);
    let sftp_id = cmdr_fs::volume::sftp_volume_id(&sftp.host, sftp.port, &sftp.username).into_unswept();
    let listing = vec![SavedServer {
        id: sftp_id.clone(),
        protocol: ServerProtocol::Sftp,
        display_name: sftp.display_name.clone(),
        name_source: ServerNameSource::User,
        address: String::new(),
        username: None,
        pinned: true,
        last_connected_at: None,
        auto_reconnect: None,
        places: vec![SavedPlace {
            volume_id: test_volume_id(&sftp_id.clone()),
            name: String::new(),
            pinned: true,
            connected: false,
            app_root: String::new(),
            username: None,
            auto_reconnect: None,
        }],
        awaiting_first_connect: false,
        saved_from_mount: false,
    }];
    let entry = sftp.clone();
    let saved = from_listing(listing, smb_hosts, move |id| {
        (id == sftp_id).then(|| SavedEntry::Sftp(entry.clone()))
    });

    let (_, place) = saved
        .place(&test_volume_id("smb-attic-media"))
        .expect("the share names its host");
    assert_eq!(place.draft.host.as_deref(), Some("192.0.2.77"));
    assert_eq!(place.draft.display_name.as_deref(), Some("Attic NAS"));
    assert_eq!(place.draft.shares_affected, Some(1));
    let (row, place) = saved
        .rows
        .iter()
        .find(|row| row.protocol == DraftProtocol::Sftp)
        .and_then(|row| row.places.first().map(|place| (row, place)))
        .expect("the SFTP place");
    assert_eq!(row.name, sftp.display_name);
    assert_eq!(place.draft.host.as_deref(), Some("192.0.2.78"));
    assert_eq!(place.draft.remote_root.as_deref(), Some("/srv/data"));
}
