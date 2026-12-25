//! What a server card shows, and the saved servers read as plain facts.

use super::test_fixtures::{
    S3_ACCOUNT, SMB_SHARE, from_ssh_box, new_sftp, renamed_sftp, saved, sftp_edit, sftp_saved, smb_saved,
};
use super::*;
use crate::main_db::proposals::{ServerDraft, ServerEdit, ServerProposal};
use crate::main_db::types::DraftProtocol;

// ── The card ─────────────────────────────────────────────────────────────────

fn card_of(draft: ServerDraft, edit: Option<ServerEdit>) -> ServerProposalView {
    server_card(
        &ServerProposal {
            draft,
            edit,
            note: None,
        },
        &saved(),
    )
}

fn row(field: ServerField, value: &str) -> ServerFieldView {
    ServerFieldView {
        field,
        value: Some(value.into()),
        changed: false,
        previous: None,
    }
}

#[test]
fn an_add_card_lists_what_the_click_saves_and_marks_a_host_nothing_saved_is_at() {
    let card = card_of(new_sftp(), None);

    assert_eq!(card.protocol, DraftProtocol::Sftp);
    assert_eq!(
        card.fields,
        [
            row(ServerField::Name, "Render farm"),
            row(ServerField::Address, "render.lan"),
            row(ServerField::Port, "22"),
            row(ServerField::Account, "test_user_13"),
            row(ServerField::Folder, "/"),
        ]
    );
    assert!(card.address_is_new);
    assert_eq!(card.shares_affected, None);

    let beside_the_nas = card_of(
        ServerDraft {
            host: Some("Testnas.local".into()),
            ..new_sftp()
        },
        None,
    );
    assert!(!beside_the_nas.address_is_new, "an SMB host is saved there");
}

#[test]
fn an_edit_card_shows_old_and_new_on_changed_rows_only() {
    let card = card_of(
        ServerDraft {
            remote_root: Some("/srv/builds".into()),
            start_folder: Some("/srv/builds/nightly".into()),
            ..sftp_saved()
        },
        Some(sftp_edit(sftp_saved())),
    );

    assert!(!card.address_is_new);
    let folder = card
        .fields
        .iter()
        .find(|row| row.field == ServerField::Folder)
        .expect("folder");
    assert_eq!(
        folder,
        &ServerFieldView {
            field: ServerField::Folder,
            value: Some("/srv/builds".into()),
            changed: true,
            previous: Some("/srv".into()),
        }
    );
    let start = card
        .fields
        .iter()
        .find(|row| row.field == ServerField::StartFolder)
        .expect("start folder");
    assert!(start.changed);
    assert_eq!(start.previous, None, "nothing was there before");
    let name = card
        .fields
        .iter()
        .find(|row| row.field == ServerField::Name)
        .expect("name");
    assert_eq!(name, &row(ServerField::Name, "Build box"), "unchanged rows read plain");
}

#[test]
fn an_smb_edit_card_counts_the_hosts_shares_now() {
    let card = card_of(
        ServerDraft {
            display_name: Some("NAS".into()),
            shares_affected: Some(9),
            ..smb_saved()
        },
        Some(ServerEdit {
            editing: SMB_SHARE.into(),
            previous: smb_saved(),
        }),
    );

    assert_eq!(card.shares_affected, Some(2), "live, not what the proposal counted");
}

#[test]
fn an_s3_card_names_the_account_as_the_servers_list_does() {
    let card = card_of(
        ServerDraft {
            account_id: Some(S3_ACCOUNT.into()),
            bucket: Some("receipts".into()),
            ..ServerDraft::new(DraftProtocol::S3)
        },
        None,
    );

    assert_eq!(
        card.fields,
        [
            row(ServerField::Account, "AKIAEXAMPLE@s3"),
            row(ServerField::Bucket, "receipts")
        ]
    );
    assert!(!card.address_is_new, "the account is saved");
}

#[test]
fn a_card_by_ssh_name_shows_the_real_address_account_and_key_beside_the_name() {
    let card = card_of(from_ssh_box(), None);
    assert_eq!(card.ssh_host.as_deref(), Some("testbox"));
    assert_eq!(
        card.fields,
        [
            row(ServerField::Address, "box.example.com"),
            row(ServerField::Port, "2222"),
            row(ServerField::Account, "test_user_1"),
            row(ServerField::KeyFile, "/keys/id_test"),
            row(ServerField::Folder, "/"),
        ]
    );
    assert!(!card.asks_how_to_sign_in, "the key is the way in");
}

#[test]
fn only_an_sftp_add_with_no_key_says_cmdr_will_ask_how_to_sign_in() {
    let keyless = ServerDraft {
        key_file: None,
        ..from_ssh_box()
    };
    assert!(card_of(keyless, None).asks_how_to_sign_in);
    assert!(card_of(new_sftp(), None).asks_how_to_sign_in);
    assert!(!card_of(renamed_sftp(), Some(sftp_edit(sftp_saved()))).asks_how_to_sign_in);
    let smb = ServerDraft {
        host: Some("nas2.lan".into()),
        ..ServerDraft::new(DraftProtocol::Smb)
    };
    assert!(!card_of(smb, None).asks_how_to_sign_in);
}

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
    let smb_hosts = crate::saved_servers::smb_hosts::smb_host_groups(manual, known, &[]);
    let sftp = sftp_entry("192.0.2.78", true);
    let sftp_id = cmdr_fs::volume::sftp_volume_id(&sftp.host, sftp.port, &sftp.username).into_unswept();
    let listing = vec![crate::saved_servers::SavedServer {
        id: sftp_id.clone(),
        protocol: crate::saved_servers::ServerProtocol::Sftp,
        display_name: sftp.display_name.clone(),
        name_source: crate::saved_servers::ServerNameSource::User,
        address: String::new(),
        username: None,
        pinned: true,
        last_connected_at: None,
        auto_reconnect: None,
        places: vec![crate::network::saved_listing::SavedPlace {
            volume_id: sftp_id.clone(),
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
    let saved = SavedServers::from_listing(listing, smb_hosts, move |id| {
        (id == sftp_id).then(|| SavedEntry::Sftp(entry.clone()))
    });

    let (_, place) = saved.place("smb-attic-media").expect("the share names its host");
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
