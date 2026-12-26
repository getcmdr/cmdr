//! An approved server card through the real stores.

use cmdr_agent::store::create_conversation;
use cmdr_agent::suggestion_answers::server::{
    SaveResult, ServerApprovalOutcome, ServerSave, ServerSaver, approve_server,
};
use cmdr_fs::testing::test_volume_id;
use cmdr_main_db::proposals::{
    GroupIntent, NewGroup, NewSweep, ServerDraft, ServerEdit, create_group, create_sweep, get_group,
};
use cmdr_main_db::types::{DraftProtocol, ProposalStatus};
use cmdr_main_db::{MIGRATIONS, run_migrations};
use cmdr_saved_servers::ServerTarget;
use cmdr_saved_servers::SshHost;
use cmdr_suggested_ops::server::SavedServers;
use futures_util::future::BoxFuture;
use rusqlite::Connection;

fn migrated_conn() -> Connection {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    run_migrations(&conn, MIGRATIONS).expect("migrate");
    conn
}

/// Stage a server group in a sweep of a fresh thread; answers the group and the thread.
fn stage(conn: &Connection, draft: ServerDraft, edit: Option<ServerEdit>) -> (i64, i64) {
    let conversation_id = create_conversation(conn, "Servers", 50, None).expect("thread");
    let sweep = NewSweep {
        conversation_id: Some(conversation_id),
        ..NewSweep::default()
    };
    let set_id = create_sweep(conn, &sweep, 100).expect("sweep");
    let group = NewGroup {
        proposer: cmdr_operation_log::types::Initiator::Agent,
        intent: GroupIntent::SaveServer { draft, edit },
        source_volume_id: test_volume_id(""),
        display_name: "a server".into(),
        rationale: None,
        selector: None,
    };
    (create_group(conn, set_id, &group, 100).expect("group"), conversation_id)
}

fn status(conn: &Connection, group_id: i64) -> ProposalStatus {
    get_group(conn, group_id).expect("read").expect("exists").status
}

/// The real stores and the server sheets' own cores, minus SMB, whose store is a file under the app's
/// data dir (its contact-free save is pinned in `network/manual_servers_contact_test.rs`).
struct CoreSaver;

impl ServerSaver for CoreSaver {
    fn saved(&self) -> SavedServers {
        let listing = crate::saved_servers::listing(
            crate::network_host::network().live.registry,
            Vec::new(),
            Vec::new(),
            &[],
        );
        crate::suggested_ops::from_listing(listing, Vec::new(), crate::saved_servers::saved_by_id)
    }

    fn ssh_host(&self, _alias: &str) -> Option<SshHost> {
        None
    }

    fn save(&self, save: ServerSave) -> BoxFuture<'static, SaveResult> {
        Box::pin(async move {
            match save {
                ServerSave::Add(target) => SaveResult::of_outcome(crate::saved_servers::save_target(target).await),
                ServerSave::Edit { id, edit } => {
                    SaveResult::of_outcome(crate::saved_servers::save_place_edit(&id, edit).await)
                }
                smb @ (ServerSave::SmbAdd { .. } | ServerSave::SmbHostEdit { .. }) => {
                    panic!("no SMB store here: {smb:?}")
                }
            }
        })
    }
}

/// ❗ **An approved card is saved exactly as the servers list then shows it, and contacts
/// nothing**: per protocol, an add read back through the Servers list's own saved listing, with no dial filed
/// and no volume registered. The addresses are documentation blocks (RFC 5737), so a dial that
/// slipped through would show as a filed attempt, never as a quiet success.
#[tokio::test]
async fn each_protocol_saves_through_the_real_stores_lists_back_and_dials_nothing() {
    use cmdr_saved_servers::S3ProviderChoice;

    let _secrets = crate::test_support::isolate_secrets();
    let conn = migrated_conn();
    let dials = crate::network::connect_wiring::dials_filed();
    let manager = crate::volume_registry::get_volume_manager();
    // An S3 bucket is proposed under an account the user saved: save one the way the Add server sheet does.
    crate::saved_servers::save_target(ServerTarget::S3 {
        display_name: "Archive".into(),
        provider: S3ProviderChoice::Wasabi {
            region: "eu-central-1".into(),
        },
        access_key_id: "AKIAROUNDTRIP".into(),
        bucket: Some("archive".into()),
        auto_reconnect: true,
    })
    .await;
    let account = CoreSaver
        .saved()
        .rows
        .iter()
        .find(|row| row.protocol == DraftProtocol::S3)
        .map(|row| row.id.clone())
        .expect("the account is listed");

    let drafts = [
        ServerDraft {
            host: Some("192.0.2.91".into()),
            port: Some(22),
            username: Some("test_user_1".into()),
            remote_root: Some("/srv".into()),
            ..ServerDraft::new(DraftProtocol::Sftp)
        },
        ServerDraft {
            url: Some("https://192.0.2.92:5006/dav".into()),
            username: Some("test_user_1".into()),
            remote_root: Some("/".into()),
            ..ServerDraft::new(DraftProtocol::Webdav)
        },
        ServerDraft {
            host: Some("192.0.2.93".into()),
            export: Some("/export/media".into()),
            uid: Some(501),
            gid: Some(20),
            ..ServerDraft::new(DraftProtocol::Nfs)
        },
        ServerDraft {
            account_id: Some(account),
            bucket: Some("receipts".into()),
            ..ServerDraft::new(DraftProtocol::S3)
        },
    ];
    for draft in drafts {
        let protocol = draft.protocol;
        let (group_id, _) = stage(&conn, draft, None);

        let outcome = approve_server(&conn, group_id, 0, &CoreSaver, 200, None)
            .await
            .expect("the store answers");

        let ServerApprovalOutcome::Saved { volume_id: Some(id) } = outcome else {
            panic!("{protocol:?} saved with an id, got {outcome:?}");
        };
        assert!(
            CoreSaver.saved().place(&id).is_some(),
            "{protocol:?} lists back as {id}"
        );
        assert!(manager.get(&id).is_none(), "{protocol:?} registered nothing");
        assert_eq!(status(&conn, group_id), ProposalStatus::Completed);
    }

    // An edit through the same stores: only the name moves, every switch stays as stored.
    let sftp_id = cmdr_fs::volume::sftp_volume_id("192.0.2.91", 22, "test_user_1").into_unswept();
    let previous = CoreSaver
        .saved()
        .place(&test_volume_id(&sftp_id))
        .expect("saved")
        .1
        .draft
        .clone();
    let (group_id, _) = stage(
        &conn,
        ServerDraft {
            display_name: Some("Build box".into()),
            ..previous.clone()
        },
        Some(ServerEdit {
            editing: sftp_id.clone(),
            previous,
        }),
    );
    let before = crate::network::sftp_known_servers::find("192.0.2.91", 22, "test_user_1").expect("saved");
    assert!(matches!(
        approve_server(&conn, group_id, 0, &CoreSaver, 200, None).await,
        Ok(ServerApprovalOutcome::Saved { .. })
    ));
    let after = crate::network::sftp_known_servers::find("192.0.2.91", 22, "test_user_1").expect("saved");
    assert_eq!(after.display_name, "Build box");
    assert_eq!(
        (after.key_file, after.use_agent, after.auto_reconnect, after.pinned),
        (before.key_file, before.use_agent, before.auto_reconnect, before.pinned)
    );

    assert_eq!(
        crate::network::connect_wiring::dials_filed(),
        dials,
        "no dial was filed"
    );
}
