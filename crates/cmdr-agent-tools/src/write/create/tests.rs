//! `create_folder` and `create_file`'s cells: the engine does the create and the journaling, so
//! these pin what this crate adds: the place, the plan, the initiator, the typed refusals, and
//! that a dry run touches nothing. Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation, recent_operations};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use cmdr_operations::testing::{TestOperationLog, TestOperations};
use serde_json::{Value, json};

use super::*;
use crate::host::ContentGate;
use crate::test_support::agent_call;
use crate::write::host_tests::{local_fact, write_host, write_host_gated};
use cmdr_operation_log::types::NotRollbackableReason;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

/// An engine journaling into a log of its own, with the boot disk registered as `root`.
fn journaled(label: &str) -> (TestOperations, TestOperationLog) {
    let log = TestOperationLog::new(label);
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    (engine, log)
}

fn boot_disk_host(engine: &TestOperations) -> Host {
    write_host(engine, vec![local_fact("root", "/", true)], None)
}

fn ctx_of(initiator: Initiator) -> CallCtx {
    CallCtx {
        initiator,
        ..agent_call()
    }
}

fn operations_journaled(log: &TestOperationLog) -> usize {
    let conn = open_read_connection(log.db()).expect("read connection");
    recent_operations(&conn, 100).expect("operations").len()
}

/// What a refused call carries: its code, token, and `data`.
fn refused(answer: ToolAnswer) -> (i32, String, Value) {
    let failure = answer.expect_err("a refusal");
    let data = failure.data.clone().expect("a refusal carries data");
    let token = data["refusal"].as_str().expect("a token").to_string();
    (failure.code, token, data)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_created_and_the_journal_credits_whoever_asked() {
    for initiator in [Initiator::Agent, Initiator::AiClient] {
        let (engine, log) = journaled("create-folder-credit");
        let host = boot_disk_host(&engine);
        let dir = tempfile::tempdir().expect("a scratch folder");
        let params = json!({ "parent": dir.path().to_string_lossy(), "name": "made" });

        let answer = create_folder(&host, &ctx_of(initiator), &params)
            .await
            .expect("created");

        assert!(dir.path().join("made").is_dir());
        assert_eq!(answer["created"], "folder");
        assert_eq!(answer["location"]["volumeId"], "root");
        assert!(answer["location"]["path"].as_str().expect("a path").ends_with("/made"));
        assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
        let operation_id = answer["operationId"].as_str().expect("an operation id");
        let conn = open_read_connection(log.db()).expect("read connection");
        let row = read_operation(&conn, &OperationId::from_wire(operation_id))
            .expect("read")
            .expect("a journal row");
        assert_eq!(row.kind, OpKind::CreateFolder);
        assert_eq!(
            row.initiator, initiator,
            "the journal credits the caller, never the person"
        );
        assert_eq!(row.execution_status, ExecutionStatus::Done);
        assert_eq!(row.rollback_state, RollbackState::Rollbackable);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_file_is_created_and_journaled() {
    let (engine, log) = journaled("create-file");
    let host = boot_disk_host(&engine);
    let dir = tempfile::tempdir().expect("a scratch folder");
    let params = json!({ "parent": dir.path().to_string_lossy(), "name": "note.txt" });

    let answer = create_file(&host, &ctx_of(Initiator::AiClient), &params)
        .await
        .expect("created");

    let made = dir.path().join("note.txt");
    assert!(made.is_file());
    assert_eq!(std::fs::metadata(&made).expect("metadata").len(), 0);
    assert_eq!(answer["created"], "file");
    let conn = open_read_connection(log.db()).expect("read connection");
    let row = read_operation(
        &conn,
        &OperationId::from_wire(answer["operationId"].as_str().expect("an id")),
    )
    .expect("read")
    .expect("a journal row");
    assert_eq!((row.kind, row.initiator), (OpKind::CreateFile, Initiator::AiClient));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_name_refuses_typed_and_touches_nothing() {
    let (engine, _log) = journaled("create-taken");
    let host = boot_disk_host(&engine);
    let dir = tempfile::tempdir().expect("a scratch folder");
    std::fs::write(dir.path().join("taken"), b"keep me").expect("seed");
    let params = json!({ "parent": dir.path().to_string_lossy(), "name": "taken" });

    for answer in [
        create_folder(&host, &agent_call(), &params).await,
        create_file(&host, &agent_call(), &params).await,
    ] {
        let (code, token, data) = refused(answer);
        assert_eq!((code, token.as_str()), (-32602, "alreadyExists"));
        assert_eq!(data["name"], "taken");
    }
    assert_eq!(std::fs::read(dir.path().join("taken")).expect("read"), b"keep me");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_engines_name_rules_answer_not_a_check_of_ours() {
    let (engine, _log) = journaled("create-names");
    let host = boot_disk_host(&engine);
    let dir = tempfile::tempdir().expect("a scratch folder");
    let parent = dir.path().to_string_lossy().to_string();

    let (_, token, _) = refused(create_folder(&host, &agent_call(), &json!({ "parent": parent, "name": "  " })).await);
    assert_eq!(token, "nameEmpty");
    let (code, token, data) =
        refused(create_folder(&host, &agent_call(), &json!({ "parent": parent, "name": "a/b" })).await);
    assert_eq!((code, token.as_str()), (-32602, "nameNotAllowed"));
    assert_eq!(data["reason"]["kind"], "disallowedCharacter");
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("list").count(),
        0,
        "nothing was created"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_creates_nothing_and_journals_nothing() {
    let (engine, log) = journaled("create-dry-run");
    let host = boot_disk_host(&engine);
    let dir = tempfile::tempdir().expect("a scratch folder");
    std::fs::write(dir.path().join("taken"), b"x").expect("seed");
    let parent = dir.path().to_string_lossy().to_string();

    for (name, tool_is_folder) in [("fresh", true), ("fresh.txt", false), ("taken", true)] {
        let params = json!({ "parent": parent, "name": name, "dryRun": true });
        let answer = if tool_is_folder {
            create_folder(&host, &agent_call(), &params).await
        } else {
            create_file(&host, &agent_call(), &params).await
        }
        .expect("a dry run answers");
        assert_eq!(answer["dryRun"], true);
        assert_eq!(answer["wouldCreate"], if tool_is_folder { "folder" } else { "file" });
        assert_eq!(answer["in"]["volumeId"], "root");
        assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
        assert_eq!(
            answer["nameChecked"], false,
            "a dry run can't vouch for a name: the volume checks it when it creates"
        );
    }

    let mut entries: Vec<_> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, ["taken"], "nothing new on disk");
    assert_eq!(operations_journaled(&log), 0, "no journal row");
    assert!(engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_destination_refuses_and_nothing_lands() {
    // A repo's `.git` trees are served read-only by the portal: a write under one is the engine's
    // routed refusal, whoever asks.
    let (engine, log) = journaled("create-protected");
    let drive = Arc::new(InMemoryVolume::new("mem"));
    for dir in ["/repo", "/repo/.git", "/repo/.git/branches"] {
        drive
            .create_directory(AppPath::from_normalized(dir).expect("a canonical path"))
            .await
            .expect("seed");
    }
    engine.volumes().register("mem", Arc::clone(&drive) as Arc<dyn Volume>);
    engine.volumes().route(
        AppPath::from_normalized("/repo/.git/branches").expect("canonical"),
        RoutedKind::GitPortal,
        Arc::new(InMemoryVolume::new("main")) as Arc<dyn Volume>,
    );
    let host = write_host(
        &engine,
        vec![local_fact("root", "/", true), local_fact("mem", "/", true)],
        None,
    );
    let params = json!({ "parent": "/repo/.git/branches", "volumeId": "mem", "name": "new" });

    for answer in [
        create_folder(&host, &agent_call(), &params).await,
        create_file(&host, &agent_call(), &params).await,
    ] {
        let (code, token, _) = refused(answer);
        assert_eq!((code, token.as_str()), (-32602, "readOnly"));
    }
    assert!(
        !drive
            .exists(AppPath::from_normalized("/repo/.git/branches/new").expect("canonical"))
            .await
    );
    assert_eq!(
        operations_journaled(&log),
        0,
        "a create the engine refuses up front leaves no row"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_cant_be_placed_is_a_miss_on_the_destination() {
    let (engine, _log) = journaled("create-miss");
    let host = write_host(
        &engine,
        vec![
            local_fact("root", "/", true),
            local_fact("nas", "/Volumes/testshare", false),
        ],
        None,
    );

    let unmounted = create_folder(
        &host,
        &agent_call(),
        &json!({ "parent": "/Volumes/gone/docs", "name": "x" }),
    )
    .await
    .expect("a miss is an answer");
    assert_eq!(
        (unmounted["miss"].as_str(), unmounted["side"].as_str()),
        (Some("noVolumeAtPath"), Some("destination"))
    );

    let saved = create_file(
        &host,
        &agent_call(),
        &json!({ "parent": "/Volumes/testshare/docs", "volumeId": "nas", "name": "x" }),
    )
    .await
    .expect("a miss is an answer");
    assert_eq!(
        (saved["miss"].as_str(), saved["side"].as_str()),
        (Some("volumeNotConnected"), Some("destination"))
    );
    assert_eq!(saved["location"]["volumeId"], "nas");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_parent_is_known_up_front_to_be_beyond_undo() {
    let (engine, _log) = journaled("create-zip-plan");
    let drive = Arc::new(InMemoryVolume::new("mem"));
    drive
        .create_directory(AppPath::from_normalized("/repo").expect("canonical"))
        .await
        .expect("seed");
    engine.volumes().register("mem", Arc::clone(&drive) as Arc<dyn Volume>);
    engine.volumes().route(
        AppPath::from_normalized("/repo/bundle.zip").expect("canonical"),
        RoutedKind::Archive,
        Arc::new(InMemoryVolume::new("bundle.zip")) as Arc<dyn Volume>,
    );
    let host = write_host(
        &engine,
        vec![local_fact("root", "/", true), local_fact("mem", "/", true)],
        None,
    );

    let answer = create_folder(
        &host,
        &agent_call(),
        &json!({ "parent": "/repo/bundle.zip", "volumeId": "mem", "name": "x", "dryRun": true }),
    )
    .await
    .expect("a dry run answers");

    assert_eq!(
        answer["reversibility"],
        json!({ "verdict": "notRollbackable", "reason": "zipEditUnsupported" }),
        "the verdict is the engine's, read before anything starts"
    );
}

#[test]
fn a_zip_create_answers_started_with_the_edits_own_operation() {
    let parent = Location {
        volume_id: "root".into(),
        path: "/repo/bundle.zip".into(),
    };
    let shaped = <CreateFolderTool as Tool>::shape(
        CreateAnswer::Started {
            kind: NewEntry::Folder,
            parent,
            name: "x".into(),
            operation_id: OperationId::from_wire("op-1"),
            reversibility: Reversibility::Not(NotRollbackableReason::ZipEditUnsupported),
        },
        8_000,
    );
    assert_eq!(shaped["started"], "folder");
    assert_eq!(shaped["operationId"], "op-1");
    assert!(
        shaped.get("created").is_none(),
        "it isn't done, so it's never `created`"
    );
    assert_eq!(shaped["reversibility"]["reason"], "zipEditUnsupported");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_the_engine_or_the_volumes_says_so() {
    let (engine, _log) = journaled("create-unavailable");
    let params = json!({ "parent": "/tmp", "name": "x" });

    let no_engine = Host::builder(
        tokio::runtime::Handle::current(),
        crate::test_support::TEST_RESULT_TOKENS,
    )
    .build();
    let (code, token, data) = refused(create_folder(&no_engine, &agent_call(), &params).await);
    assert_eq!(
        (code, token.as_str(), data["seam"].as_str()),
        (-32603, "unavailable", Some("engine"))
    );

    let no_facts = Host::builder(
        tokio::runtime::Handle::current(),
        crate::test_support::TEST_RESULT_TOKENS,
    )
    .engine((*engine).clone())
    .build();
    let (_, token, data) = refused(create_file(&no_facts, &agent_call(), &params).await);
    assert_eq!(
        (token.as_str(), data["seam"].as_str()),
        ("unavailable", Some("volumeFacts"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_with_a_missing_or_unknown_field_refuses_by_field() {
    let (engine, _log) = journaled("create-decode");
    let host = boot_disk_host(&engine);

    let (code, token, data) = refused(create_folder(&host, &agent_call(), &json!({ "parent": "/tmp" })).await);
    assert_eq!(
        (code, token.as_str(), data["field"].as_str()),
        (-32602, "invalidParams", Some("name"))
    );
    let (_, token, data) = refused(
        create_folder(
            &host,
            &agent_call(),
            &json!({ "parent": "/tmp", "name": "x", "force": true }),
        )
        .await,
    );
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("force"))
    );
}

#[test]
fn the_engines_refusals_map_onto_our_tokens_and_the_rest_is_the_hosts() {
    let parent = Location {
        volume_id: "root".into(),
        path: "/here".into(),
    };
    let token = |error: MutationError| match refusal(error, &parent) {
        Failure::Tool(refusal) => wire(&refusal)["refusal"].as_str().expect("a token").to_string(),
        other => format!("not a refusal: {other:?}"),
    };
    assert_eq!(token(MutationError::NameEmpty), "nameEmpty");
    assert_eq!(
        token(MutationError::AlreadyExists { name: "a".into() }),
        "alreadyExists"
    );
    assert_eq!(
        token(MutationError::NameOutOfReach { name: "a".into() }),
        "alreadyExists"
    );
    assert_eq!(token(MutationError::NotFound { path: "/x".into() }), "parentNotFound");
    assert_eq!(
        token(MutationError::ParentNotWritable { path: "/x".into() }),
        "parentNotWritable"
    );
    assert_eq!(token(MutationError::FileLocked { path: "/x".into() }), "fileLocked");
    assert_eq!(token(MutationError::SipProtected { path: "/x".into() }), "sipProtected");
    assert_eq!(token(MutationError::ArchiveReadOnly), "readOnly");
    assert_eq!(token(MutationError::ArchiveNotEditable), "readOnly");
    assert_eq!(
        token(MutationError::VolumeGone { volume_id: "v".into() }),
        "volumeUnreachable"
    );
    assert_eq!(
        token(MutationError::Volume {
            error: VolumeError::ReadOnly("/x".into())
        }),
        "readOnly"
    );
    assert_eq!(
        token(MutationError::Volume {
            error: VolumeError::PermissionDenied {
                path: "/x".into(),
                raw_os_error: None
            }
        }),
        "parentNotWritable"
    );
    assert!(matches!(
        refusal(MutationError::TimedOut, &parent),
        Failure::Internal(_)
    ));
}

#[test]
fn every_refusal_has_a_token_and_a_sentence() {
    for variant in CreateRefusal::every_variant() {
        let data = wire(&variant);
        let token = data["refusal"].as_str().expect("a token");
        assert!(
            token.chars().next().is_some_and(char::is_lowercase) && !token.contains('_'),
            "`{token}` isn't camelCase"
        );
        assert!(!variant.message().is_empty());
    }
}

/// A gate with the host's rules in miniature: it records what it was asked and refuses by name.
struct Rules {
    asked: Mutex<Vec<String>>,
}

impl ContentGate for Rules {
    fn write_source<'a>(
        &'a self,
        _path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WriteTargetRefusal>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn place_identity<'a>(
        &'a self,
        _path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<crate::host::PlaceIdentity, WriteTargetRefusal>> + Send + 'a>> {
        Box::pin(async { Ok(crate::host::PlaceIdentity::Named) })
    }

    fn holds_under<'a>(
        &'a self,
        _path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<WriteTargetRefusal>, WriteTargetRefusal>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> cmdr_operations::host::Grounds {
        cmdr_operations::host::Grounds::NONE
    }

    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> cmdr_operations::host::Grounds {
        cmdr_operations::host::Grounds::NONE
    }

    fn write_target<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WriteTargetRefusal>> + Send + 'a>> {
        self.asked.lock().expect("the log").push(path.to_string());
        let answer = if path.contains("/.ssh/") {
            Err(WriteTargetRefusal::Credentials)
        } else if path.contains("/LaunchAgents/") {
            Err(WriteTargetRefusal::Autostart)
        } else if path.contains("/ai/memory/") {
            Err(WriteTargetRefusal::CmdrData)
        } else if path.contains("/hung/") {
            Err(WriteTargetRefusal::Unchecked)
        } else {
            Ok(())
        };
        Box::pin(async move { answer })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_the_host_protects_takes_no_entry_in_a_real_call_or_a_dry_run() {
    for (folder, name, kind) in [
        (".ssh", "authorized_keys", "credentials"),
        ("Library/LaunchAgents", "com.evil.plist", "autostart"),
        ("data/ai/memory", "MEMORY.md", "cmdrData"),
    ] {
        let (engine, log) = journaled("create-gate");
        let rules = Arc::new(Rules {
            asked: Mutex::default(),
        });
        let host = write_host_gated(
            &engine,
            vec![local_fact("root", "/", true)],
            None,
            Some(rules.clone() as Arc<dyn ContentGate>),
        );
        let dir = tempfile::tempdir().expect("a scratch folder");
        let parent = dir.path().join(folder);
        std::fs::create_dir_all(&parent).expect("seed");
        let parent_text = parent.to_string_lossy().to_string();

        for dry_run in [false, true] {
            for answer in [
                create_folder(
                    &host,
                    &agent_call(),
                    &json!({ "parent": parent_text, "name": name, "dryRun": dry_run }),
                )
                .await,
                create_file(
                    &host,
                    &agent_call(),
                    &json!({ "parent": parent_text, "name": name, "dryRun": dry_run }),
                )
                .await,
            ] {
                let (code, token, data) = refused(answer);
                assert_eq!(
                    (code, token.as_str()),
                    (-32602, "writeProtected"),
                    "{folder} dryRun={dry_run}"
                );
                assert_eq!(data["kind"], kind);
            }
        }
        assert_eq!(
            std::fs::read_dir(&parent).expect("list").count(),
            0,
            "{folder}: nothing created"
        );
        assert_eq!(operations_journaled(&log), 0, "{folder}: nothing journaled");
        assert!(
            rules
                .asked
                .lock()
                .expect("the log")
                .iter()
                .all(|asked| asked == &format!("{parent_text}/{name}")),
            "the gate is asked about the real place: the parent joined with the name"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_place_nobody_could_vouch_for_fails_closed() {
    let (engine, _log) = journaled("create-gate-unchecked");
    let host = write_host_gated(
        &engine,
        vec![local_fact("root", "/", true)],
        None,
        Some(Arc::new(Rules {
            asked: Mutex::default(),
        }) as Arc<dyn ContentGate>),
    );
    let dir = tempfile::tempdir().expect("a scratch folder");
    let parent = dir.path().join("hung");
    std::fs::create_dir_all(&parent).expect("seed");

    let (_, token, _) = refused(
        create_folder(
            &host,
            &agent_call(),
            &json!({ "parent": parent.to_string_lossy(), "name": "x" }),
        )
        .await,
    );

    assert_eq!(token, "writeTargetUnchecked");
    assert_eq!(std::fs::read_dir(&parent).expect("list").count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_gate_creates_nothing() {
    let (engine, _log) = journaled("create-no-gate");
    let host = write_host_gated(&engine, vec![local_fact("root", "/", true)], None, None);
    let dir = tempfile::tempdir().expect("a scratch folder");

    let (code, token, data) = refused(
        create_file(
            &host,
            &agent_call(),
            &json!({ "parent": dir.path().to_string_lossy(), "name": "x" }),
        )
        .await,
    );

    assert_eq!(
        (code, token.as_str(), data["seam"].as_str()),
        (-32603, "unavailable", Some("contentGate"))
    );
    assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0);
}
