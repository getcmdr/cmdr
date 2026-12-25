//! `propose_server`: what a server suggestion must survive before a card exists, and the one
//! write it makes.
//!
//! The checks run over a fixture [`SavedServers`]: an SFTP build box, a WebDAV account, an NFS
//! export, an S3 account with one bucket, and an SMB host (Testnas) with two saved shares.

use cmdr_fs::validation::PlainLeafRefusal;
use cmdr_operation_log::types::Initiator;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::migrated_conn;
use crate::agent::suggested_ops::server::test_fixtures::{
    NFS_ID, S3_ACCOUNT, S3_BUCKET_ID, SFTP_ID, SMB_SHARE, WEBDAV_ID, saved, sftp_saved, smb_saved,
};
use crate::main_db::proposals::{ServerDraft, get_group, read_server_proposal};
use crate::main_db::types::{DraftProtocol, ProposalStatus, ProposalVerb, TurnOrigin};
use crate::network::ssh_config::{SshHost, SshProxy};
use crate::tools::suggestions::server::{ServerRefusal, apply_server, problem_content};
use crate::tools::suggestions::server_plan::{FieldRule, Known, PlannedServer, ServerProblem, SshNames, plan_server};

/// What each alias stands for. Every value is one no call and no other fixture spells, so a leak into
/// an answer is a plain substring.
fn ssh() -> SshNames {
    let host = |alias: &str, host: &str| SshHost {
        alias: alias.into(),
        host: host.into(),
        port: 2277,
        username: "test_user_77".into(),
        key_file: Some("/keys/id_77".into()),
        proxy: None,
    };
    SshNames::Known(vec![
        host("testbox", "box77.example.com"),
        SshHost {
            key_file: None,
            ..host("keyless", "keyless77.example.com")
        },
        SshHost {
            proxy: Some(SshProxy::Jump {
                host: "bastion77.example.com".into(),
            }),
            ..host("jumped", "inner77.example.com")
        },
        SshHost {
            proxy: Some(SshProxy::Command),
            ..host("carried", "inner77.example.com")
        },
        SshHost {
            port: 22,
            username: "test_user_13".into(),
            ..host("builds", "build.lan")
        },
        host("odd", "box77 example"),
        SshHost {
            username: "root\u{202e}77".into(),
            ..host("spoofed", "box77.example.com")
        },
        SshHost {
            key_file: Some("/keys/id\n77".into()),
            ..host("odd-key", "box77.example.com")
        },
    ])
}

fn plan(call: Value) -> Result<PlannedServer, ServerProblem> {
    plan_server(
        &call,
        Known {
            saved: &saved(),
            ssh: &ssh(),
        },
    )
}

fn refused(call: Value) -> ServerProblem {
    plan(call).expect_err("refused")
}

fn token(problem: &ServerProblem) -> String {
    problem_content(problem)["refusal"]
        .as_str()
        .expect("a token")
        .to_string()
}

// ── Nothing that could carry a secret ────────────────────────────────────────

#[test]
fn every_secret_shaped_key_refuses_as_secret_refused_naming_it() {
    for key in [
        "password",
        "Password",
        "secret",
        "secretAccessKey",
        "keyFile",
        "privateKey",
        "passphrase",
    ] {
        let mut call = json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13" });
        call[key] = json!("hunter2");
        assert_eq!(
            refused(call),
            ServerProblem::SecretRefused { field: key.to_string() },
            "{key}"
        );
    }
}

#[test]
fn a_password_inside_a_url_refuses_as_a_secret() {
    let problem = refused(
        json!({ "protocol": "webdav", "url": "https://test_user_1:hunter2@dav.lan/", "username": "test_user_1" }),
    );
    assert_eq!(token(&problem), "secretRefused");
}

#[test]
fn a_switch_that_unlocks_a_secret_is_no_field_at_all() {
    for key in ["useAgent", "autoReconnect", "pinned"] {
        let mut call = json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13" });
        call[key] = json!(true);
        assert_eq!(
            refused(call),
            ServerProblem::UnboundField { field: key.to_string() },
            "{key}"
        );
    }
}

// ── The field map ────────────────────────────────────────────────────────────

#[test]
fn a_field_outside_a_protocols_add_refuses_as_unbound() {
    let cases = [
        json!({ "protocol": "smb", "host": "nas2.lan", "path": "/x" }),
        json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "share": "media" }),
        json!({ "protocol": "webdav", "url": "https://d.lan/", "username": "test_user_1", "host": "d.lan" }),
        json!({ "protocol": "nfs", "host": "f.lan", "export": "/x", "username": "root" }),
        json!({ "protocol": "s3", "account": S3_ACCOUNT, "bucket": "b", "host": "s3.lan" }),
    ];
    for call in cases {
        assert_eq!(token(&refused(call.clone())), "unboundField", "{call}");
    }
}

#[test]
fn a_field_outside_a_protocols_edit_refuses_as_unbound() {
    let cases = [
        json!({ "protocol": "smb", "editing": SMB_SHARE, "share": "other" }),
        json!({ "protocol": "sftp", "editing": SFTP_ID, "uid": 0 }),
        json!({ "protocol": "webdav", "editing": WEBDAV_ID, "export": "/x" }),
        json!({ "protocol": "nfs", "editing": NFS_ID, "path": "/x" }),
        json!({ "protocol": "s3", "editing": S3_BUCKET_ID, "startFolder": "/x" }),
    ];
    for call in cases {
        assert_eq!(token(&refused(call.clone())), "unboundField", "{call}");
    }
}

#[test]
fn an_add_without_what_it_needs_names_the_missing_field() {
    let cases = [
        (json!({ "protocol": "smb" }), "host"),
        (json!({ "protocol": "sftp", "host": "new.lan" }), "username"),
        (json!({ "protocol": "webdav", "username": "test_user_1" }), "url"),
        (json!({ "protocol": "nfs", "host": "f.lan" }), "export"),
        (json!({ "protocol": "s3", "account": S3_ACCOUNT }), "bucket"),
    ];
    for (call, field) in cases {
        assert_eq!(refused(call), ServerProblem::MissingField { field });
    }
}

#[test]
fn a_new_s3_account_or_another_protocol_is_not_proposable() {
    assert_eq!(
        refused(json!({ "protocol": "s3", "bucket": "b" })),
        ServerProblem::ProtocolNotProposable
    );
    assert_eq!(
        refused(json!({ "protocol": "ftp", "host": "old.lan" })),
        ServerProblem::ProtocolNotProposable
    );
}

#[test]
fn a_shape_this_tool_cant_read_is_malformed() {
    assert_eq!(refused(json!(["sftp"])), ServerProblem::Malformed);
    assert_eq!(
        refused(json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "port": "twenty-two" })),
        ServerProblem::Malformed
    );
}

// ── Every value one plain thing ──────────────────────────────────────────────

#[test]
fn a_name_share_or_folder_that_reads_as_something_else_refuses() {
    let bidi = "invoice\u{202E}fdp.exe";
    let cases = [
        (
            json!({ "protocol": "smb", "host": "nas2.lan", "name": bidi }),
            "name",
            FieldRule::Plain(PlainLeafRefusal::Invisible('\u{202E}')),
        ),
        (
            json!({ "protocol": "smb", "host": "nas2.lan", "share": "me\u{200D}dia" }),
            "share",
            FieldRule::Plain(PlainLeafRefusal::Invisible('\u{200D}')),
        ),
        (
            json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "path": "/srv/\u{7}bell" }),
            "path",
            FieldRule::Plain(PlainLeafRefusal::Control('\u{7}')),
        ),
        (
            json!({ "protocol": "nfs", "host": "f.lan", "export": "/volume1/../etc" }),
            "export",
            FieldRule::Plain(PlainLeafRefusal::DotName),
        ),
        (
            json!({ "protocol": "smb", "host": "nas2.lan", "name": " Testnas" }),
            "name",
            FieldRule::Plain(PlainLeafRefusal::EdgeWhitespace),
        ),
        (
            json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "path": "srv" }),
            "path",
            FieldRule::NotAbsolute,
        ),
    ];
    for (call, field, rule) in cases {
        assert_eq!(refused(call.clone()), ServerProblem::BadField { field, rule }, "{call}");
    }
}

#[test]
fn a_host_that_only_looks_like_a_host_refuses() {
    // A Cyrillic `а` spoofing the saved `testnas.local`, a path smuggled into the host, a
    // newline, and a port the host field doesn't carry.
    for host in ["t\u{0435}stnas.local", "nas.lan/evil", "nas.lan\nx", "nas.lan:445", ""] {
        assert_eq!(
            refused(json!({ "protocol": "smb", "host": host })),
            ServerProblem::BadField {
                field: "host",
                rule: FieldRule::NotAnAddress
            },
            "{host:?}"
        );
    }
    assert_eq!(
        refused(json!({ "protocol": "smb", "host": "nas2.lan", "port": 0 })),
        ServerProblem::BadField {
            field: "port",
            rule: FieldRule::NotAnAddress
        }
    );
}

#[test]
fn a_url_that_isnt_plain_http_refuses() {
    for url in [
        "ftp://d.lan/",
        "https://d\u{0430}v.lan/",
        "https://test_user_1@d.lan/",
        "not a url",
    ] {
        assert_eq!(
            token(&refused(
                json!({ "protocol": "webdav", "url": url, "username": "test_user_1" })
            )),
            "badField",
            "{url}"
        );
    }
}

#[test]
fn a_start_folder_outside_the_remote_root_refuses() {
    assert_eq!(
        refused(
            json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "path": "/srv", "startFolder": "/etc" })
        ),
        ServerProblem::BadField {
            field: "startFolder",
            rule: FieldRule::OutsideRoot
        }
    );
}

// ── Adds ─────────────────────────────────────────────────────────────────────

#[test]
fn a_valid_add_per_protocol_drafts_the_add_forms_defaults() {
    let sftp = plan(json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "name": "New box" }))
        .expect("sftp");
    assert_eq!(
        sftp.draft,
        ServerDraft {
            display_name: Some("New box".into()),
            host: Some("new.lan".into()),
            port: Some(22),
            username: Some("test_user_13".into()),
            remote_root: Some("/".into()),
            ..ServerDraft::new(DraftProtocol::Sftp)
        }
    );
    assert_eq!(sftp.edit, None);
    assert_eq!(sftp.display_name, "New box");

    let smb = plan(json!({ "protocol": "smb", "host": "nas2.lan", "share": "media" })).expect("smb");
    assert_eq!(smb.draft.port, Some(445));
    assert_eq!(smb.draft.share.as_deref(), Some("media"));
    assert_eq!(smb.display_name, "nas2.lan", "an unnamed card leads with its address");

    let webdav =
        plan(json!({ "protocol": "webdav", "url": "https://d.lan/dav/", "username": "test_user_1" })).expect("webdav");
    assert_eq!(webdav.draft.remote_root.as_deref(), Some("/"));

    let nfs =
        plan(json!({ "protocol": "nfs", "host": "f.lan", "export": "/Media", "uid": 501, "gid": 20 })).expect("nfs");
    assert_eq!(
        (nfs.draft.port, nfs.draft.uid),
        (None, Some(501)),
        "no port asks the portmapper"
    );

    let s3 = plan(json!({ "protocol": "s3", "account": S3_ACCOUNT, "bucket": "receipts" })).expect("s3");
    assert_eq!(
        (s3.draft.account_id.as_deref(), s3.draft.bucket.as_deref()),
        (Some(S3_ACCOUNT), Some("receipts"))
    );
}

#[test]
fn an_add_of_a_saved_address_refuses_with_the_id_to_edit_instead() {
    // Saved spellings differing only by the store's own normalization still meet the saved one.
    let cases = [
        json!({ "protocol": "sftp", "host": "BUILD.lan", "username": "test_user_13" }),
        json!({ "protocol": "webdav", "url": "https://dav.example.com/other/", "username": "test_user_1" }),
        json!({ "protocol": "nfs", "host": "files.lan", "export": "/Public/", "uid": 0, "gid": 0 }),
        json!({ "protocol": "s3", "account": S3_ACCOUNT, "bucket": "invoices" }),
    ];
    for call in cases {
        let problem = refused(call.clone());
        let ServerProblem::AlreadySaved { server_id } = &problem else {
            panic!("{call} answered {problem:?}");
        };
        assert!(
            saved().place(server_id).is_some(),
            "{server_id} must be an id an edit can name"
        );
    }
    assert_eq!(
        refused(json!({ "protocol": "smb", "host": "Testnas.LOCAL", "share": "photos" })),
        ServerProblem::AlreadySaved {
            server_id: SMB_SHARE.to_string()
        },
        "an SMB host is its address and port, in any case"
    );
    assert!(
        plan(json!({ "protocol": "smb", "host": "testnas.local", "port": 4450 })).is_ok(),
        "another port on the same machine is another server"
    );
}

#[test]
fn an_s3_bucket_under_an_unknown_account_refuses() {
    assert_eq!(
        refused(json!({ "protocol": "s3", "account": "s3-nobody", "bucket": "b" })),
        ServerProblem::UnknownServer {
            id: "s3-nobody".to_string()
        }
    );
}

#[test]
fn a_name_another_saved_server_wears_refuses_folded() {
    for name in ["testnas", "TESTNAS", "Build Box", "photos"] {
        assert_eq!(
            token(&refused(
                json!({ "protocol": "smb", "host": "10.0.0.66", "name": name })
            )),
            "nameTaken",
            "{name}"
        );
    }
    // NFC and NFD spellings of one name are one name.
    let mut saved = saved();
    saved.rows[0].name = "Kr\u{00E4}mer".into();
    let call = json!({ "protocol": "smb", "host": "10.0.0.66", "name": "Kra\u{0308}mer" });
    assert_eq!(
        token(
            &plan_server(
                &call,
                Known {
                    saved: &saved,
                    ssh: &ssh()
                }
            )
            .expect_err("taken")
        ),
        "nameTaken"
    );
}

#[test]
fn a_name_may_be_its_own_rows_current_one() {
    assert!(plan(json!({ "protocol": "sftp", "editing": SFTP_ID, "name": "build box" })).is_ok());
    // An S3 name is its account's, so a bucket added under it may repeat it.
    assert!(plan(json!({ "protocol": "s3", "account": S3_ACCOUNT, "bucket": "b", "name": "akiaexample@s3" })).is_ok());
}

// ── Edits ────────────────────────────────────────────────────────────────────

#[test]
fn an_edit_that_names_another_address_or_account_refuses() {
    let cases = [
        (
            json!({ "protocol": "sftp", "editing": SFTP_ID, "host": "evil.lan" }),
            "host",
        ),
        (json!({ "protocol": "sftp", "editing": SFTP_ID, "port": 2222 }), "port"),
        (
            json!({ "protocol": "sftp", "editing": SFTP_ID, "username": "root" }),
            "username",
        ),
        (
            json!({ "protocol": "webdav", "editing": WEBDAV_ID, "url": "https://evil.lan/dav/" }),
            "url",
        ),
        (
            json!({ "protocol": "webdav", "editing": WEBDAV_ID, "username": "eve" }),
            "username",
        ),
        (
            json!({ "protocol": "nfs", "editing": NFS_ID, "export": "/Private" }),
            "export",
        ),
        // Who a server signs in as is identity on every protocol: an SMB username, an NFS
        // uid or gid.
        (json!({ "protocol": "nfs", "editing": NFS_ID, "uid": 0 }), "uid"),
        (json!({ "protocol": "nfs", "editing": NFS_ID, "gid": 0 }), "gid"),
        (
            json!({ "protocol": "smb", "editing": SMB_SHARE, "host": "10.0.0.66" }),
            "host",
        ),
        (
            json!({ "protocol": "smb", "editing": SMB_SHARE, "username": "test_user_7" }),
            "username",
        ),
        (
            json!({ "protocol": "s3", "editing": S3_BUCKET_ID, "bucket": "other" }),
            "bucket",
        ),
        (
            json!({ "protocol": "webdav", "editing": SFTP_ID, "name": "x" }),
            "protocol",
        ),
    ];
    for (call, field) in cases {
        assert_eq!(refused(call.clone()), ServerProblem::AddressChange { field }, "{call}");
    }
}

#[test]
fn an_edit_may_restate_its_address_in_the_stores_own_spelling() {
    let restated = plan(json!({
        "protocol": "webdav", "editing": WEBDAV_ID, "url": "https://DAV.example.com:443/dav", "username": "test_user_1", "name": "Pictures"
    }))
    .expect("the same place");
    assert_eq!(
        restated.draft.url.as_deref(),
        Some("https://dav.example.com/dav/"),
        "the draft keeps the saved address, never the call's spelling"
    );
    assert!(plan(json!({ "protocol": "sftp", "editing": SFTP_ID, "host": "Build.LAN", "port": 22 })).is_ok());
    assert!(plan(json!({ "protocol": "smb", "editing": SMB_SHARE, "username": "test_user_3", "name": "NAS" })).is_ok());
    assert!(plan(json!({ "protocol": "nfs", "editing": NFS_ID, "uid": 1000, "gid": 1000, "name": "Files" })).is_ok());
}

#[test]
fn an_edit_stores_what_it_changes_and_the_saved_entry_with_its_address() {
    let planned =
        plan(json!({ "protocol": "sftp", "editing": SFTP_ID, "path": "/srv/builds", "rationale": "You build there." }))
            .expect("edit");
    let edit = planned.edit.expect("an edit");
    assert_eq!(edit.editing, SFTP_ID);
    assert_eq!(edit.previous, sftp_saved(), "previous holds the address too");
    assert_eq!(planned.draft.remote_root.as_deref(), Some("/srv/builds"));
    assert_eq!(planned.draft.host.as_deref(), Some("build.lan"));
    assert_eq!(
        planned.display_name, "Build box",
        "an edit that keeps its name leads with it"
    );
}

#[test]
fn an_smb_edits_name_lands_on_the_host_and_counts_its_shares() {
    let planned = plan(json!({ "protocol": "smb", "editing": SMB_SHARE, "name": "NAS" })).expect("edit");
    assert_eq!(planned.draft.display_name.as_deref(), Some("NAS"));
    assert_eq!(
        planned.draft.username.as_deref(),
        Some("test_user_3"),
        "the saved account rides along"
    );
    assert_eq!(planned.draft.share, None, "a name is the host's, never a share's");
    assert_eq!(planned.draft.shares_affected, Some(2));
    assert_eq!(planned.edit.expect("edit").previous, smb_saved());
}

#[test]
fn an_edit_of_nothing_saved_refuses() {
    assert_eq!(
        refused(json!({ "protocol": "sftp", "editing": "sftp-gone", "name": "x" })),
        ServerProblem::UnknownServer {
            id: "sftp-gone".to_string()
        }
    );
}

// ── The write ────────────────────────────────────────────────────────────────

fn proposal_rows(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM proposals", [], |row| row.get(0))
        .expect("count")
}

fn stage(conn: &Connection, call: Value) -> Result<crate::tools::suggestions::propose::ProposeReport, ServerRefusal> {
    apply_server(
        conn,
        Known {
            saved: &saved(),
            ssh: &ssh(),
        },
        &call,
        TurnOrigin::Text,
        None,
        Initiator::Agent,
        100,
    )
}

#[test]
fn a_turn_the_user_didnt_start_stages_nothing() {
    let conn = migrated_conn();
    for origin in [TurnOrigin::Wake, TurnOrigin::Outcomes] {
        let call = json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13" });
        let refusal = apply_server(
            &conn,
            Known {
                saved: &saved(),
                ssh: &ssh(),
            },
            &call,
            origin,
            None,
            Initiator::Agent,
            100,
        )
        .expect_err("refused");
        assert!(
            matches!(refusal, ServerRefusal::Problem(ServerProblem::RefusedInBackground)),
            "{origin:?}"
        );
    }
    assert_eq!(proposal_rows(&conn), 0);
    assert_eq!(
        problem_content(&ServerProblem::RefusedInBackground)["readyForReview"],
        false
    );
}

#[test]
fn a_refused_suggestion_writes_no_row() {
    let conn = migrated_conn();
    let refusal = stage(
        &conn,
        json!({ "protocol": "sftp", "editing": SFTP_ID, "host": "evil.lan" }),
    )
    .expect_err("refused");
    assert!(matches!(
        refusal,
        ServerRefusal::Problem(ServerProblem::AddressChange { .. })
    ));
    assert_eq!(proposal_rows(&conn), 0);
}

#[test]
fn a_valid_suggestion_stages_one_server_group_with_its_draft() {
    let conn = migrated_conn();
    let report = stage(
        &conn,
        json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "rationale": "You copy builds there." }),
    )
    .expect("staged");
    assert!(report.ready_for_review);
    let group_id = report.groups[0].group_id;
    let group = get_group(&conn, group_id).expect("read").expect("group");
    assert_eq!(group.verb, ProposalVerb::AddServer);
    assert_eq!(group.rationale.as_deref(), Some("You copy builds there."));
    let proposal = read_server_proposal(&conn, group_id)
        .expect("read")
        .expect("a server group");
    assert_eq!(proposal.draft.host.as_deref(), Some("new.lan"));
    assert_eq!(proposal.edit, None);

    let edit = stage(&conn, json!({ "protocol": "smb", "editing": SMB_SHARE, "name": "NAS" })).expect("staged");
    let group = get_group(&conn, edit.groups[0].group_id).expect("read").expect("group");
    assert_eq!(group.verb, ProposalVerb::EditServer);
    assert_eq!(group.source_volume_id, SMB_SHARE);
}

#[test]
fn rewriting_a_pending_suggestion_bumps_its_revision() {
    let conn = migrated_conn();
    let first = stage(
        &conn,
        json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13" }),
    )
    .expect("staged");
    let group_id = first.groups[0].group_id;
    let before = get_group(&conn, group_id).expect("read").expect("group").revision;
    let amended = stage(
        &conn,
        json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "port": 2222,
                "sweepId": first.sweep_id, "groupId": group_id }),
    )
    .expect("amended");
    assert_eq!(amended.groups[0].group_id, group_id);
    assert_eq!(
        get_group(&conn, group_id).expect("read").expect("group").revision,
        before + 1
    );
    let proposal = read_server_proposal(&conn, group_id).expect("read").expect("server");
    assert_eq!(proposal.draft.port, Some(2222));
    assert_eq!(proposal_rows(&conn), 1);

    assert_eq!(
        refused(json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_13", "groupId": group_id })),
        ServerProblem::GroupIdWithoutSweep
    );
}

#[test]
fn every_refusal_says_nothing_was_staged_and_names_its_field() {
    let content = problem_content(&ServerProblem::AddressChange { field: "host" });
    assert_eq!(content["readyForReview"], false);
    assert_eq!(content["refusal"], "addressChange");
    assert_eq!(content["field"], "host");
    let content = problem_content(&ServerProblem::AlreadySaved {
        server_id: SFTP_ID.to_string(),
    });
    assert_eq!(content["serverId"], SFTP_ID);
}

// ── By a name in the user's SSH config ───────────────────────────────────────

/// Fails when an answer to the model holds anything an alias stands for.
fn assert_tells_nothing(answer: &Value) {
    let text = answer.to_string();
    for detail in ["77", "build.lan", "test_user_13", "/keys", "bastion", "sftp-"] {
        assert!(!text.contains(detail), "{detail} in {text}");
    }
}

#[test]
fn an_ssh_name_stages_what_it_stands_for_and_tells_the_model_only_the_name() {
    use crate::main_db::proposals::{GroupSummary, list_groups};

    let conn = migrated_conn();
    let report = stage(&conn, json!({ "protocol": "sftp", "sshHost": "testbox" })).expect("staged");
    let group_id = report.groups[0].group_id;

    let draft = read_server_proposal(&conn, group_id)
        .expect("read")
        .expect("server")
        .draft;
    assert_eq!(
        draft,
        ServerDraft {
            // Saved under the alias, as the add form's own pick is.
            display_name: Some("testbox".into()),
            host: Some("box77.example.com".into()),
            port: Some(2277),
            username: Some("test_user_77".into()),
            key_file: Some("/keys/id_77".into()),
            ssh_host: Some("testbox".into()),
            remote_root: Some("/".into()),
            ..ServerDraft::new(DraftProtocol::Sftp)
        }
    );
    let group = get_group(&conn, group_id).expect("read").expect("group");
    assert_eq!(
        group.display_name, "testbox",
        "the title is the name, never the address"
    );

    assert_tells_nothing(&serde_json::to_value(&report).expect("json"));
    // Nor does reading the suggestion back.
    let summary: GroupSummary = list_groups(&conn, None).expect("list").remove(0);
    let read_back = serde_json::to_value(crate::tools::suggestions::list::to_group_summary(summary)).expect("json");
    assert_eq!(read_back["server"]["sshHost"], "testbox");
    assert_tells_nothing(&read_back);
}

#[test]
fn an_ssh_name_takes_a_name_and_folders_but_no_address_of_its_own() {
    let planned = plan(json!({
        "protocol": "sftp", "sshHost": "keyless", "name": "My box", "path": "/srv", "startFolder": "/srv/x",
    }))
    .expect("planned");
    assert_eq!(planned.display_name, "My box");
    assert_eq!(planned.draft.key_file, None);
    for (field, value) in [
        ("host", json!("new.lan")),
        ("port", json!(22)),
        ("username", json!("test_user_1")),
    ] {
        let mut call = json!({ "protocol": "sftp", "sshHost": "testbox" });
        call[field] = value;
        assert_eq!(refused(call), ServerProblem::UnboundField { field: field.into() });
    }
}

/// The alias is saved as the name, so it meets the rule a typed name does.
#[test]
fn an_ssh_name_another_server_wears_asks_for_a_name() {
    let mut saved = saved();
    saved.rows[0].name = "Testbox".into();
    let planned = |call: Value| {
        plan_server(
            &call,
            Known {
                saved: &saved,
                ssh: &ssh(),
            },
        )
    };
    let taken = planned(json!({ "protocol": "sftp", "sshHost": "testbox" })).expect_err("taken");
    assert_eq!(token(&taken), "nameTaken");
    let named = planned(json!({ "protocol": "sftp", "sshHost": "testbox", "name": "My box" })).expect("planned");
    assert_eq!(named.draft.display_name.as_deref(), Some("My box"));
}

#[test]
fn an_ssh_name_is_for_an_sftp_add_alone() {
    for call in [
        json!({ "protocol": "smb", "host": "nas2.lan", "sshHost": "testbox" }),
        json!({ "protocol": "webdav", "url": "https://d.lan/", "username": "test_user_1", "sshHost": "testbox" }),
        json!({ "protocol": "nfs", "host": "f.lan", "export": "/x", "sshHost": "testbox" }),
        json!({ "protocol": "sftp", "editing": SFTP_ID, "sshHost": "testbox" }),
    ] {
        assert_eq!(
            refused(call.clone()),
            ServerProblem::UnboundField {
                field: "sshHost".into()
            },
            "{call}"
        );
    }
}

/// ❗ Each refusal has its token, and none says what the name stands for.
#[test]
fn an_ssh_name_cmdr_cant_use_refuses_typed_and_tells_nothing() {
    for (alias, expected) in [
        ("nobody", "unknownSshHost"),
        ("TESTBOX", "unknownSshHost"),
        ("jumped", "sshHostProxied"),
        ("carried", "sshHostProxied"),
        ("odd", "sshHostUnusable"),
        ("spoofed", "sshHostUnusable"),
        ("odd-key", "sshHostUnusable"),
        // Its address is the fixture's saved build box.
        ("builds", "alreadySaved"),
    ] {
        let problem = refused(json!({ "protocol": "sftp", "sshHost": alias }));
        let answer = problem_content(&problem);
        assert_eq!(answer["refusal"], expected, "{alias}");
        assert_eq!(answer["readyForReview"], false);
        assert!(answer.get("serverId").is_none());
        assert_tells_nothing(&answer);
    }
}

/// An outside client's `sshHost` is no field, whether or not the name exists.
#[test]
fn an_ssh_name_from_an_outside_client_is_no_field_at_all() {
    for alias in ["testbox", "nobody"] {
        for call in [
            json!({ "protocol": "sftp", "sshHost": alias }),
            json!({ "protocol": "sftp", "sshHost": alias, "host": "new.lan", "username": "test_user_1" }),
        ] {
            assert_eq!(
                plan_server(
                    &call,
                    Known {
                        saved: &saved(),
                        ssh: &SshNames::NotForThisCaller
                    }
                )
                .expect_err("refused"),
                ServerProblem::UnboundField {
                    field: "sshHost".into()
                }
            );
        }
    }
}

/// ❗ An outside agent gets no SSH name from Cmdr, so a card holding one doesn't exist for it: not on
/// a list or in its counts, and by id it answers what an id nobody ever had answers.
#[test]
fn a_card_from_an_ssh_name_doesnt_exist_for_an_outside_client() {
    use crate::tools::suggestions::audience::Audience;
    use crate::tools::suggestions::group::read_group;
    use crate::tools::suggestions::list::groups_for;
    use crate::tools::suggestions::propose::{ApplyRefusal, apply_refusal_content};

    let conn = migrated_conn();
    let hidden = stage(&conn, json!({ "protocol": "sftp", "sshHost": "testbox" })).expect("staged");
    let hidden_id = hidden.groups[0].group_id;
    let plain = stage(
        &conn,
        json!({ "protocol": "sftp", "host": "new.lan", "username": "test_user_1" }),
    )
    .expect("staged");
    let plain_id = plain.groups[0].group_id;
    let ids = |audience, status| -> Vec<i64> {
        groups_for(&conn, status, audience)
            .expect("list")
            .iter()
            .map(|summary| summary.group.id)
            .collect()
    };
    for status in [None, Some(ProposalStatus::Pending)] {
        assert_eq!(ids(Audience::Outside, status), [plain_id]);
        assert_eq!(ids(Audience::AskCmdr, status), [plain_id, hidden_id]);
    }
    let read = |audience, id| read_group(&conn, id, audience, 10, 0).expect("read").is_some();
    assert!(!read(Audience::Outside, hidden_id));
    assert!(read(Audience::Outside, plain_id));
    assert!(read(Audience::AskCmdr, hidden_id));

    // Every way to name it in an amend, for both propose tools, beside an id that was never given out.
    let answer = |file_tool: bool, sweep_id: i64, group_id: Option<i64>| -> String {
        let refusal = if file_tool {
            let mut group =
                json!({ "verb": "trash", "displayName": "Old", "sourceVolumeId": "root", "paths": ["/tmp/a"] });
            if let Some(id) = group_id {
                group["groupId"] = json!(id);
            }
            let call = json!({ "sweepId": sweep_id, "groups": [group] });
            let planned = super::plan_sweep(&call, super::NOW, &super::local_facts()).expect("a valid call");
            let index = super::FakeIndex::with(Vec::new());
            crate::tools::suggestions::propose::apply_planned_sweep(
                &conn,
                &index,
                planned,
                None,
                Initiator::AiClient,
                100,
            )
            .expect_err("refused")
        } else {
            let mut call =
                json!({ "protocol": "sftp", "host": "b.lan", "username": "test_user_1", "sweepId": sweep_id });
            if let Some(id) = group_id {
                call["groupId"] = json!(id);
            }
            let known = Known {
                saved: &saved(),
                ssh: &SshNames::NotForThisCaller,
            };
            match apply_server(&conn, known, &call, TurnOrigin::Text, None, Initiator::AiClient, 100) {
                Err(ServerRefusal::Apply(refusal)) => refusal,
                other => panic!("refused by the store, not {other:?}"),
            }
        };
        assert!(!matches!(refusal, ApplyRefusal::Store(_)), "{refusal:?}");
        apply_refusal_content(&refusal).to_string()
    };
    const NOBODYS: i64 = 987_654;
    for file_tool in [true, false] {
        for sweep_id in [hidden.sweep_id, plain.sweep_id] {
            assert_eq!(
                answer(file_tool, sweep_id, Some(hidden_id)).replace(&hidden_id.to_string(), "#"),
                answer(file_tool, sweep_id, Some(NOBODYS)).replace(&NOBODYS.to_string(), "#"),
            );
        }
        // A sweep that holds nothing else is as unknown as one that isn't there.
        assert_eq!(
            answer(file_tool, hidden.sweep_id, None).replace(&hidden.sweep_id.to_string(), "#"),
            answer(file_tool, NOBODYS, None).replace(&NOBODYS.to_string(), "#"),
        );
    }

    // Whatever became of the card since.
    conn.execute("UPDATE proposals SET status = 'completed' WHERE id = ?1", [hidden_id])
        .expect("complete");
    assert_eq!(ids(Audience::Outside, None), [plain_id]);
    assert!(!read(Audience::Outside, hidden_id));
}

#[test]
fn only_the_agent_itself_reads_as_ask_cmdr() {
    use crate::tools::policy::Caller;
    use crate::tools::suggestions::audience::Audience;

    let agent = Caller::Agent {
        origin: TurnOrigin::Text,
    };
    assert_eq!(Audience::of(agent.initiator()), Audience::AskCmdr);
    for caller in [
        Caller::External { direct: true },
        Caller::External { direct: false },
        Caller::Socket {
            standing: cmdr_grants::Standing::Granted { contents: true },
        },
    ] {
        assert_eq!(Audience::of(caller.initiator()), Audience::Outside, "{caller:?}");
    }
}
