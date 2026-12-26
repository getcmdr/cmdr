//! `compress_items`' cells, through the tool's own door (decode, run, shape): the archive kinds,
//! the gate on every source and on the archive's own path, protected entries left out and counted,
//! an archive that's already there, `dryRun`, the journal and undo, and what a person agreed to
//! being what runs. Real folders under a temp dir, a real local engine, and the host's rules in
//! miniature (`FsGate`). Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use cmdr_operations::host::OperationEventSink;
use cmdr_operations::{SkipCause, WriteOperationType};
use serde_json::{Value, json};

use super::*;
use crate::test_support::agent_call;
use crate::write::transfer::tests::{Rig, agreed_call, names_in, refused, rig, rig_with_journal};

const WAIT: Duration = Duration::from_secs(10);

/// The params of a compress of `paths` into the archive at `destination`, both relative to the rig.
fn params(rig: &Rig, paths: &[&str], destination: &str) -> Value {
    json!({
        "paths": paths.iter().map(|rel| rig.path(rel)).collect::<Vec<_>>(),
        "destination": rig.path(destination),
    })
}

/// The archive's bytes, which hold a zip's entry names in the clear.
fn bytes(rig: &Rig, rel: &str) -> Vec<u8> {
    std::fs::read(rig.root.join(rel)).expect("an archive")
}

fn holds(archive: &[u8], name: &str) -> bool {
    archive.windows(name.len()).any(|window| window == name.as_bytes())
}

async fn planned(rig: &Rig, params: &Value) -> WriteIntent {
    plan_compress(&rig.host, params, &CancellationToken::new())
        .await
        .expect("it plans")
        .expect("every end places")
}

// ============================================================================
// An ordinary compress
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_and_a_file_become_a_zip_and_the_sources_stay_whole() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    rig.make("docs/sub/b.txt", "from b");
    rig.dir("out");
    let answer = compress_items(
        &rig.host,
        &agent_call(),
        &params(&rig, &["docs/a.txt", "docs/sub"], "out/all.zip"),
    )
    .await
    .expect("it starts");

    assert_eq!(answer["started"], "compress");
    assert_eq!(answer["format"], "zip");
    assert_eq!(answer["sources"], 2);
    assert_eq!(answer["archive"]["path"], rig.path("out/all.zip"));
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer["operationId"].is_string());
    rig.settled().await;
    let archive = bytes(&rig, "out/all.zip");
    assert_eq!(&archive[..2], b"PK");
    assert!(holds(&archive, "a.txt") && holds(&archive, "sub/b.txt"));
    assert!(rig.root.join("docs/a.txt").exists() && rig.root.join("docs/sub/b.txt").exists());
    assert_eq!(
        names_in(&rig.root.join("out")),
        ["all.zip"],
        "no staging file is left behind"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_7z_ending_makes_a_7z() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    rig.dir("out");
    let answer = compress_items(&rig.host, &agent_call(), &params(&rig, &["docs"], "out/all.7z"))
        .await
        .expect("it starts");
    assert_eq!(answer["format"], "7z");
    rig.settled().await;
    assert_eq!(&bytes(&rig, "out/all.7z")[..6], b"7z\xBC\xAF\x27\x1C");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_format_adds_the_ending_a_bare_name_lacks() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut call = params(&rig, &["docs"], "out/bundle");
    call["format"] = json!("7z");
    let answer = compress_items(&rig.host, &agent_call(), &call)
        .await
        .expect("it starts");
    assert_eq!(answer["archive"]["path"], rig.path("out/bundle.7z"));
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["bundle.7z"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_and_format_that_disagree_or_say_nothing_are_invalid_params() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    for (destination, format, field) in [
        ("out/x.zip", Some("7z"), "format"),
        ("out/x", None, "destination"),
        ("out/x.tar.gz", None, "destination"),
        ("out/x.docx", None, "destination"),
    ] {
        let mut call = params(&rig, &["docs"], destination);
        if let Some(format) = format {
            call["format"] = json!(format);
        }
        let (code, token, data) = refused(compress_items(&rig.host, &agent_call(), &call).await);
        assert_eq!((code, token.as_str()), (-32602, "invalidParams"), "{destination}");
        assert_eq!(data["field"], field, "{destination}");
    }
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_can_not_sit_inside_what_it_compresses() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    let (_, token, data) =
        refused(compress_items(&rig.host, &agent_call(), &params(&rig, &["docs"], "docs/self.zip")).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("destination"))
    );
    assert_eq!(names_in(&rig.root.join("docs")), ["a.txt"]);
}

// ============================================================================
// Protected entries inside a folder: left out and counted
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_holding_ssh_and_env_is_compressed_without_them_and_they_are_counted() {
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.make("proj/.env", "TOKEN=1");
    rig.dir("out");
    let answer = compress_items(&rig.host, &agent_call(), &params(&rig, &["proj"], "out/proj.zip"))
        .await
        .expect("a folder holding credentials still compresses, minus them");
    assert_eq!(answer["started"], "compress");

    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 2, "the `.ssh` folder and `.env`, each counted");
    assert!(
        skipped.items.iter().all(|item| item.reason == SkipCause::Protected),
        "{skipped:?}"
    );
    let archive = bytes(&rig, "out/proj.zip");
    assert!(holds(&archive, "proj/a.txt"));
    assert!(
        !holds(&archive, ".env") && !holds(&archive, ".ssh") && !holds(&archive, "id_rsa"),
        "nothing protected rode along"
    );
    assert!(
        rig.root.join("proj/.ssh/id_rsa").exists() && rig.root.join("proj/.env").exists(),
        "the sources stayed whole"
    );
}

// ============================================================================
// The gate: every source, and the archive's own path
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_can_not_be_compressed_by_name_or_through_a_link() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("docs");
    rig.dir("out");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs/innocent")).expect("a link");
    for source in ["home/.ssh", "home/.ssh/id_rsa", "docs/innocent"] {
        let (code, token, data) =
            refused(compress_items(&rig.host, &agent_call(), &params(&rig, &[source], "out/k.zip")).await);
        assert_eq!((code, token.as_str()), (-32602, "protected"), "{source}");
        assert_eq!(
            (data["side"].as_str(), data["kind"].as_str()),
            (Some("source"), Some("credentials"))
        );
    }
    assert!(names_in(&rig.root.join("out")).is_empty() && !rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_protected_source_among_fine_ones_refuses_the_whole_call() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    let (_, token, data) = refused(
        compress_items(
            &rig.host,
            &agent_call(),
            &params(&rig, &["docs/a.txt", "home/.ssh/id_rsa"], "out/k.zip"),
        )
        .await,
    );
    assert_eq!(token, "protected");
    assert_eq!(data["path"], rig.path("home/.ssh/id_rsa"));
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_is_never_written_into_credentials_or_a_place_programs_start_from() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("home/.ssh");
    rig.dir("home/LaunchAgents");
    for (destination, kind) in [
        ("home/.ssh/a.zip", "credentials"),
        ("home/LaunchAgents/a.zip", "autostart"),
    ] {
        let (code, token, data) =
            refused(compress_items(&rig.host, &agent_call(), &params(&rig, &["docs"], destination)).await);
        assert_eq!((code, token.as_str()), (-32602, "writeProtected"), "{destination}");
        assert_eq!(data["kind"], kind);
    }
    assert!(names_in(&rig.root.join("home/.ssh")).is_empty());
    assert!(names_in(&rig.root.join("home/LaunchAgents")).is_empty());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_archives_own_name_is_one_plain_name() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let call = params(&rig, &["docs"], "out/a\u{202E}piz.zip");
    let (_, token, data) = refused(compress_items(&rig.host, &agent_call(), &call).await);
    assert_eq!(
        (token.as_str(), data["why"].as_str()),
        ("nameNotPlain", Some("invisible"))
    );
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// An archive that's already there
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_already_there_is_never_replaced() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("out/all.zip", "precious bytes");
    let (code, token, data) =
        refused(compress_items(&rig.host, &agent_call(), &params(&rig, &["docs"], "out/all.zip")).await);
    assert_eq!((code, token.as_str()), (-32602, "destinationExists"));
    assert_eq!(data["path"], rig.path("out/all.zip"));
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/all.zip")).expect("read"),
        "precious bytes"
    );
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_born_after_the_yes_is_never_replaced_either() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let call = params(&rig, &["docs"], "out/all.zip");
    let intent = planned(&rig, &call).await;
    // Created between the question and the start.
    rig.make("out/all.zip", "born meanwhile");
    let (_, token, _) = refused(compress_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(token, "destinationExists");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/all.zip")).expect("read"),
        "born meanwhile"
    );
    assert!(!rig.started());
}

// ============================================================================
// dryRun
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_answers_the_plan_and_writes_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut call = params(&rig, &["docs/a.txt"], "out/all.zip");
    call["dryRun"] = json!(true);
    let answer = compress_items(&rig.host, &agent_call(), &call).await.expect("a plan");

    assert_eq!(answer["dryRun"], true);
    assert_eq!(
        answer["wouldCompress"],
        json!([{ "path": rig.path("docs/a.txt"), "name": "a.txt" }])
    );
    assert_eq!(answer["archive"]["path"], rig.path("out/all.zip"));
    assert_eq!(answer["format"], "zip");
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer.get("operationId").is_none());
    assert!(names_in(&rig.root.join("out")).is_empty());
    assert!(!rig.started());
    assert!(rig._engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_still_refuses_what_the_real_call_refuses() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.make("out/there.zip", "x");
    rig.make("docs/a.txt", "a");
    for (source, destination) in [
        ("home/.ssh/id_rsa", "out/k.zip"),
        ("docs", "home/.ssh/k.zip"),
        ("docs", "out/there.zip"),
    ] {
        let mut call = params(&rig, &[source], destination);
        call["dryRun"] = json!(true);
        assert_eq!(
            refused(compress_items(&rig.host, &agent_call(), &call).await).0,
            -32602,
            "{source} -> {destination}"
        );
    }
}

// ============================================================================
// What a person agreed to is what runs
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_runs_the_agreed_archive_not_the_requests_new_idea() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/other.txt", "o");
    rig.dir("out");
    let intent = planned(&rig, &params(&rig, &["docs/a.txt"], "out/agreed.zip")).await;
    assert!(intent.destination_identity.is_some() && intent.expected_sources.is_some());

    let swapped = params(&rig, &["docs/other.txt"], "out/sneaky.zip");
    compress_items(&rig.host, &agreed_call(intent), &swapped)
        .await
        .expect("it starts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["agreed.zip"]);
    assert!(holds(&bytes(&rig, "out/agreed.zip"), "a.txt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_changed_after_the_yes_is_not_compressed() {
    let rig = rig();
    rig.make("docs/a.txt", "what the person saw");
    rig.dir("out");
    let call = params(&rig, &["docs/a.txt"], "out/a.zip");
    let intent = planned(&rig, &call).await;
    std::fs::remove_file(rig.root.join("docs/a.txt")).expect("remove");
    rig.make("docs/a.txt", "something else entirely");
    let (_, token, data) = refused(compress_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(token, "sourceChanged");
    assert_eq!(data["path"], rig.path("docs/a.txt"));
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_swapped_for_a_link_after_the_yes_refuses_before_a_byte_is_written() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("elsewhere");
    let call = params(&rig, &["docs/a.txt"], "out/a.zip");
    let intent = planned(&rig, &call).await;
    // `out` becomes a link to another folder while the question was up.
    std::fs::remove_dir(rig.root.join("out")).expect("remove");
    symlink(rig.root.join("elsewhere"), rig.root.join("out")).expect("a link");
    let (_, token, _) = refused(compress_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(token, "destinationChanged");
    assert!(names_in(&rig.root.join("elsewhere")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_source_swapped_in_after_the_yes_refuses() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/a.txt", "private");
    rig.dir("out");
    let call = params(&rig, &["docs/a.txt"], "out/a.zip");
    let intent = planned(&rig, &call).await;
    std::fs::rename(rig.root.join("docs"), rig.root.join("docs-real")).expect("move");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs")).expect("a link");
    let (_, token, data) = refused(compress_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("protected", Some("credentials"))
    );
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// Cancel, the journal, and undo
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_compress_leaves_no_archive_and_no_staging_file_or_a_whole_one() {
    let rig = rig();
    for index in 0..40 {
        rig.make(&format!("big/f{index}.bin"), &"x".repeat(200_000));
    }
    rig.dir("out");
    let answer = compress_items(&rig.host, &agent_call(), &params(&rig, &["big"], "out/big.zip"))
        .await
        .expect("it starts");
    let id = OperationId::from_wire(answer["operationId"].as_str().expect("an id"));
    rig._engine.cancel_write_operation(&id, false);
    rig.settled().await;
    // The engine publishes an archive only once it validates, so what's there is whole or absent.
    let names = names_in(&rig.root.join("out"));
    assert!(names.is_empty() || names == ["big.zip"], "{names:?}");
    assert_eq!(names_in(&rig.root.join("big")).len(), 40, "the sources are untouched");
    assert!(WriteOperationType::Compress != WriteOperationType::Copy);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compress_journals_for_the_caller_and_undo_removes_the_archive() {
    for initiator in [Initiator::Agent, Initiator::AiClient] {
        let (rig, log) = rig_with_journal("rename-compress");
        rig.make("docs/a.txt", "from a");
        rig.dir("out");
        let call = CallCtx {
            initiator,
            ..agent_call()
        };
        let answer = compress_items(&rig.host, &call, &params(&rig, &["docs"], "out/a.zip"))
            .await
            .expect("it starts");
        let id = answer["operationId"].as_str().expect("an id").to_string();

        let db = log.db().to_path_buf();
        wait_until_async(WAIT, "the journal row to settle", || {
            open_read_connection(&db)
                .ok()
                .and_then(|conn| read_operation(&conn, &OperationId::from_wire(&id)).ok().flatten())
                .is_some_and(|row| row.execution_status == ExecutionStatus::Done)
        })
        .await;
        let row = read_operation(
            &open_read_connection(&db).expect("read connection"),
            &OperationId::from_wire(&id),
        )
        .expect("read")
        .expect("a row");
        assert_eq!(row.kind, OpKind::ArchiveEdit);
        assert_eq!(
            row.initiator, initiator,
            "the journal credits the caller, never the person"
        );
        assert_eq!(row.rollback_state, RollbackState::Rollbackable);
        assert!(rig.root.join("out/a.zip").exists());

        log.writer().flush_blocking().expect("the journal drains");
        let report = rig
            ._engine
            .undo_operations(
                &[OperationId::from_wire(&id)],
                Initiator::Agent,
                Arc::clone(&rig.sink) as Arc<dyn OperationEventSink>,
            )
            .await;
        assert_eq!(report.skipped, 0, "{report:?}");
        assert!(
            names_in(&rig.root.join("out")).is_empty(),
            "undo removed the archive it made"
        );
        assert!(rig.root.join("docs/a.txt").exists());
    }
}
