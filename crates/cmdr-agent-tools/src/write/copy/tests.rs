//! `copy`'s cells, through the tool's own door (decode, run, shape). The transfer layer's
//! gate, held destination, and scoped yes have their cells in `transfer/tests.rs`; these pin that
//! the TOOL runs every copy through them (never around), and what the tool adds: the answer's
//! shape, `dryRun`, both clash policies, two volume kinds, and the journal. Unix only: the cells
//! place real temp paths under `/`.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use cmdr_operations::host::OperationEventSink;
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog, TestOperations};
use cmdr_operations::{ConflictResolution, SkipCause};
use serde_json::{Value, json};

use super::*;
use crate::host::{ContentGate, leave_out_hook};
use crate::test_support::agent_call;
use crate::write::host_tests::{FsGate, local_fact, write_host_gated};
use crate::write::transfer::tests::{agreed_call, names_in, refused, rig};
use crate::write::{TransferKind, plan_transfer};

const WAIT: Duration = Duration::from_secs(10);

// ============================================================================
// An ordinary copy
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_copy_lands_a_file_and_a_folder_and_leaves_the_sources_whole() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    rig.make("docs/sub/b.txt", "from b");
    rig.dir("out");
    let answer = copy_items(
        &rig.host,
        &agent_call(),
        &rig.params(&["docs/a.txt", "docs/sub"], "out"),
    )
    .await
    .expect("it starts");

    assert_eq!(answer["started"], "copy");
    assert_eq!(answer["sources"], 2);
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer["operationId"].is_string());
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "sub"]);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/sub/b.txt")).expect("read"),
        "from b"
    );
    assert!(rig.root.join("docs/a.txt").exists(), "a copy leaves its source");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_is_skipped_by_default_and_kept_beside_with_keep_both() {
    for (policy, expected) in [(None, vec!["a.txt"]), (Some("keepBoth"), vec!["a (1).txt", "a.txt"])] {
        let rig = rig();
        rig.make("docs/a.txt", "from docs");
        rig.make("out/a.txt", "already here");
        let mut params = rig.params(&["docs/a.txt"], "out");
        if let Some(policy) = policy {
            params["onConflict"] = json!(policy);
        }
        copy_items(&rig.host, &agent_call(), &params).await.expect("it starts");
        rig.settled().await;
        assert_eq!(names_in(&rig.root.join("out")), expected, "{policy:?}");
        assert_eq!(
            std::fs::read_to_string(rig.root.join("out/a.txt")).expect("read"),
            "already here",
            "an overwrite is never offered"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_lands_on_an_in_memory_volume_with_both_policies() {
    for (policy, expected) in [
        (ConflictResolution::Skip, vec!["/dest/a.txt"]),
        (ConflictResolution::Rename, vec!["/dest/a (1).txt", "/dest/a.txt"]),
    ] {
        let sink = Arc::new(CollectorEventSink::new());
        let factory_sink = sink.clone();
        let engine = TestOperations::with(|builder| {
            builder.operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
        });
        engine.register_local_root();
        let mem = Arc::new(InMemoryVolume::new("mem"));
        mem.create_directory(AppPath::from_normalized("/dest").expect("canonical"))
            .await
            .expect("seed");
        mem.create_file(
            AppPath::from_normalized("/dest/a.txt").expect("canonical"),
            b"already here",
        )
        .await
        .expect("seed");
        engine
            .volumes()
            .register(&test_volume_id("mem"), Arc::clone(&mem) as Arc<dyn Volume>);
        let host = write_host_gated(
            &engine,
            vec![local_fact("root", "/", true), local_fact("mem", "/", true)],
            None,
            Some(Arc::new(FsGate::default()) as Arc<dyn ContentGate>),
        );
        let dir = tempfile::tempdir().expect("a scratch folder");
        let source = dir.path().canonicalize().expect("real").join("a.txt");
        std::fs::write(&source, "from disk").expect("seed");
        let params = json!({
            "paths": [source.to_string_lossy()],
            "volumeId": "root",
            "destination": "/dest",
            "destinationVolumeId": "mem",
            "onConflict": match policy { ConflictResolution::Rename => "keepBoth", _ => "skip" },
        });
        let answer = copy_items(&host, &agent_call(), &params).await.expect("it starts");
        assert_eq!(answer["started"], "copy");

        let landed = names_after_settling(&mem, &sink).await;
        assert_eq!(landed, expected, "{policy:?}");
        assert!(source.exists());
    }
}

/// The names in `/dest` once the copy settled.
async fn names_after_settling(mem: &Arc<InMemoryVolume>, sink: &CollectorEventSink) -> Vec<String> {
    wait_until_async(WAIT, "the copy to settle", || {
        !sink.settled.lock().expect("no poison").is_empty()
    })
    .await;
    let mut names: Vec<String> = mem
        .list_directory(AppPath::from_normalized("/dest").expect("canonical"), None)
        .await
        .expect("a listing")
        .into_iter()
        .map(|entry| format!("/dest/{}", entry.name.wire()))
        .collect();
    names.sort();
    names
}

// ============================================================================
// The journal and undo
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_credits_the_caller_and_says_undo_can_reverse_it() {
    for initiator in [Initiator::Agent, Initiator::AiClient] {
        let log = TestOperationLog::new("copy-items-credit");
        let sink = Arc::new(CollectorEventSink::new());
        let gate = Arc::new(FsGate::default());
        let (factory_sink, hook) = (sink.clone(), leave_out_hook(gate.clone() as Arc<dyn ContentGate>));
        let log_handle = log.log().clone();
        let engine = TestOperations::with(|builder| {
            builder
                .operation_log(log_handle)
                .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
                .protected_entries(hook)
        });
        engine.register_local_root();
        let host = write_host_gated(
            &engine,
            vec![local_fact("root", "/", true)],
            None,
            Some(gate as Arc<dyn ContentGate>),
        );
        let dir = tempfile::tempdir().expect("a scratch folder");
        let root = dir.path().canonicalize().expect("real");
        std::fs::create_dir_all(root.join("out")).expect("seed");
        std::fs::write(root.join("a.txt"), "a").expect("seed");
        let params = json!({
            "paths": [root.join("a.txt").to_string_lossy()],
            "destination": root.join("out").to_string_lossy(),
        });
        let call = CallCtx {
            initiator,
            ..agent_call()
        };
        let answer = copy_items(&host, &call, &params).await.expect("it starts");
        let id = answer["operationId"].as_str().expect("an id").to_string();

        let db = log.db().to_path_buf();
        wait_until_async(WAIT, "the journal row to settle", || {
            open_read_connection(&db)
                .ok()
                .and_then(|conn| read_operation(&conn, &OperationId::from_wire(&id)).ok().flatten())
                .is_some_and(|row| row.execution_status == ExecutionStatus::Done)
        })
        .await;
        let conn = open_read_connection(&db).expect("read connection");
        let row = read_operation(&conn, &OperationId::from_wire(&id))
            .expect("read")
            .expect("a row");
        assert_eq!(row.kind, OpKind::Copy);
        assert_eq!(
            row.initiator, initiator,
            "the journal credits the caller, never the person"
        );
        assert_eq!(row.rollback_state, RollbackState::Rollbackable);
    }
}

// ============================================================================
// dryRun
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_answers_the_plan_and_starts_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut params = rig.params(&["docs/a.txt"], "out");
    params["dryRun"] = json!(true);

    let answer = copy_items(&rig.host, &agent_call(), &params).await.expect("a plan");

    assert_eq!(answer["dryRun"], true);
    assert_eq!(
        answer["wouldCopy"],
        json!([{ "path": rig.path("docs/a.txt"), "name": "a.txt", "result": "lands" }])
    );
    assert_eq!(answer["into"]["path"], rig.path("out"));
    assert_eq!(answer["onConflict"], "skip");
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer.get("operationId").is_none() && answer.get("started").is_none());
    assert!(
        names_in(&rig.root.join("out")).is_empty(),
        "nothing landed, so the folder is unchanged"
    );
    assert!(!rig.started(), "no operation ran: no progress, no settle");
    assert!(rig._engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_leaves_no_journal_row_and_the_real_call_does() {
    let log = TestOperationLog::new("copy-items-dry");
    let sink = Arc::new(CollectorEventSink::new());
    let gate = Arc::new(FsGate::default());
    let (factory_sink, hook) = (sink.clone(), leave_out_hook(gate.clone() as Arc<dyn ContentGate>));
    let log_handle = log.log().clone();
    let engine = TestOperations::with(|builder| {
        builder
            .operation_log(log_handle)
            .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            .protected_entries(hook)
    });
    engine.register_local_root();
    let host = write_host_gated(
        &engine,
        vec![local_fact("root", "/", true)],
        None,
        Some(gate as Arc<dyn ContentGate>),
    );
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path().canonicalize().expect("real");
    std::fs::create_dir_all(root.join("out")).expect("seed");
    std::fs::write(root.join("a.txt"), "a").expect("seed");
    let mut params = json!({
        "paths": [root.join("a.txt").to_string_lossy()],
        "destination": root.join("out").to_string_lossy(),
        "dryRun": true,
    });
    let journaled = || {
        let conn = open_read_connection(log.db()).expect("read connection");
        cmdr_operation_log::store::recent_operations(&conn, 100)
            .expect("rows")
            .len()
    };

    copy_items(&host, &agent_call(), &params).await.expect("a plan");
    // The journal's writer runs on its own thread: drain it before saying there's no row.
    log.writer().flush_blocking().expect("the journal drains");
    assert_eq!(journaled(), 0, "a dry run journals nothing");

    params["dryRun"] = json!(false);
    copy_items(&host, &agent_call(), &params).await.expect("it starts");
    wait_until_async(WAIT, "the real copy's row", || journaled() == 1).await;
    assert_eq!(
        journaled(),
        1,
        "the control: the same call without `dryRun` journals one"
    );
    // The row opens with the copy, which still writes into `dir`: let it end before `dir` goes.
    wait_until_async(WAIT, "the real copy to settle", || {
        !sink.settled.lock().expect("no poison").is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_still_refuses_what_the_real_call_refuses() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    let mut params = rig.params(&["home/.ssh/id_rsa"], "out");
    params["dryRun"] = json!(true);
    let (code, token, _) = refused(copy_items(&rig.host, &agent_call(), &params).await);
    assert_eq!((code, token.as_str()), (-32602, "protected"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_refuses_a_landing_in_an_autostart_place_before_any_question() {
    let rig = rig();
    rig.make("kit/LaunchAgents/x.plist", "run me");
    rig.make("home/LaunchAgents/keep.plist", "mine");
    let mut params = rig.params(&["kit/LaunchAgents"], "home");
    params["dryRun"] = json!(true);
    let answer = copy_items(&rig.host, &agent_call(), &params).await;
    // A folder named `LaunchAgents` lands in an autostart place: the gate refuses it before any
    // question, dry run or not.
    let (_, token, _) = refused(answer);
    assert_eq!(token, "writeProtected");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_says_what_a_person_would_be_asked_and_direct_mode_refuses_the_same() {
    // `Library` merging into a `Library` that's there: the host's rules flag that landing, so a
    // person would be asked, and with nobody to ask the real call refuses `needsPerson`.
    let rig = rig();
    rig.make("kit/Library/x.txt", "x");
    rig.make("home/Library/keep.txt", "mine");
    let mut params = rig.params(&["kit/Library"], "home");
    let real = refused(copy_items(&rig.host, &agent_call(), &params).await);
    assert_eq!(real.1, "needsPerson");

    params["dryRun"] = json!(true);
    let dry = copy_items(&rig.host, &agent_call(), &params).await.expect("a plan");
    assert_eq!(dry["foldersMerge"], true);
    assert_eq!(
        dry["wouldCopy"][0]["result"], "mergesInto",
        "a folder meeting a folder merges: {dry}"
    );
    let cautions = &dry["cautions"];
    assert_eq!(cautions.as_array().map(Vec::len), Some(1), "{dry}");
    assert_eq!(cautions[0]["why"], "landsInProtected");
    assert_eq!(
        cautions, &real.2["cautions"],
        "the dry run says what the real refusal says"
    );
    assert!(!rig.started(), "nothing ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_names_what_each_policy_does_with_a_taken_name() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b");
    rig.make("out/a.txt", "taken");
    for (policy, expected) in [("skip", "skippedTaken"), ("keepBoth", "landsBesideTaken")] {
        let mut params = rig.params(&["docs/a.txt", "docs/b.txt"], "out");
        params["dryRun"] = json!(true);
        params["onConflict"] = json!(policy);
        let dry = copy_items(&rig.host, &agent_call(), &params).await.expect("a plan");
        let results: Vec<&str> = dry["wouldCopy"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["result"].as_str().expect("a result"))
            .collect();
        assert_eq!(results, [expected, "lands"], "{policy}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_ignores_what_a_person_agreed_to_and_starts_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let agreed = plan_transfer(
        &rig.host,
        TransferKind::Copy,
        &rig.params(&["docs/a.txt"], "out"),
        &Default::default(),
    )
    .await
    .expect("it plans")
    .expect("every end places");
    let mut params = rig.params(&["docs/a.txt"], "out");
    params["dryRun"] = json!(true);
    let answer = copy_items(&rig.host, &agreed_call(agreed), &params)
        .await
        .expect("a plan");
    assert_eq!(answer["dryRun"], true);
    assert!(!rig.started() && names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// What stayed behind, by kind
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_that_would_land_in_protected_ground_stays_behind_as_protected() {
    // `LaunchAgents` under a copied folder is judged where it would land: left out, counted.
    let rig = rig();
    rig.make("kit/a.txt", "a");
    rig.make("kit/LaunchAgents/x.plist", "run me");
    rig.dir("home");
    copy_items(&rig.host, &agent_call(), &rig.params(&["kit"], "home"))
        .await
        .expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 1, "{skipped:?}");
    assert_eq!(skipped.items[0].reason, SkipCause::Protected);
    assert!(skipped.items[0].path.ends_with("kit/LaunchAgents"), "{skipped:?}");
    assert_eq!(names_in(&rig.root.join("home/kit")), ["a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_a_destination_cant_hold_stays_behind_as_a_link() {
    // A link an agent's copy can't land as a link is never followed: it stays at the source.
    let sink = Arc::new(CollectorEventSink::new());
    let factory_sink = sink.clone();
    let gate = Arc::new(FsGate::default());
    let hook = leave_out_hook(gate.clone() as Arc<dyn ContentGate>);
    let engine = TestOperations::with(|builder| {
        builder
            .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            .protected_entries(hook)
    });
    let (mem, other) = (
        Arc::new(InMemoryVolume::new("mem")),
        Arc::new(InMemoryVolume::new("other")),
    );
    for (id, volume) in [("mem", &mem), ("other", &other)] {
        for folder in ["/src", "/src/proj", "/out"] {
            volume
                .create_directory(AppPath::from_normalized(folder).expect("canonical"))
                .await
                .expect("seed");
        }
        engine
            .volumes()
            .register(&test_volume_id(id), Arc::clone(volume) as Arc<dyn Volume>);
    }
    mem.create_file(AppPath::from_normalized("/src/proj/a.txt").expect("canonical"), b"a")
        .await
        .expect("seed");
    mem.plant_symlink(
        std::path::Path::new("/src/proj/via"),
        std::path::Path::new("/elsewhere"),
    );
    let host = write_host_gated(
        &engine,
        vec![local_fact("mem", "/", true), local_fact("other", "/", true)],
        None,
        Some(gate as Arc<dyn ContentGate>),
    );
    let params = json!({
        "paths": ["/src/proj"],
        "volumeId": "mem",
        "destination": "/out",
        "destinationVolumeId": "other",
    });
    copy_items(&host, &agent_call(), &params).await.expect("it starts");
    wait_until_async(WAIT, "the copy to settle", || {
        !sink.settled.lock().expect("no poison").is_empty()
    })
    .await;
    let skipped = sink.settled.lock().expect("no poison")[0]
        .skipped
        .clone()
        .expect("a skip list");
    assert_eq!(skipped.total, 1, "{skipped:?}");
    assert_eq!(skipped.items[0].reason, SkipCause::Link);
    assert_eq!(skipped.items[0].path, "/src/proj/via");
    assert!(
        !other
            .exists(AppPath::from_normalized("/out/proj/via").expect("canonical"))
            .await,
        "the link's target never lands under the link's name"
    );
}

// ============================================================================
// The security cells: every copy goes through the gate and the scoped yes
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_source_is_refused_and_nothing_starts() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    for sources in [
        vec!["home/.ssh"],
        vec!["home/.ssh/id_rsa"],
        vec!["docs/a.txt", "home/.ssh/id_rsa"],
    ] {
        let (code, token, data) = refused(copy_items(&rig.host, &agent_call(), &rig.params(&sources, "out")).await);
        assert_eq!(
            (code, token.as_str(), data["kind"].as_str()),
            (-32602, "protected", Some("credentials"))
        );
    }
    assert!(names_in(&rig.root.join("out")).is_empty());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn protected_entries_inside_a_copied_folder_stay_out_and_are_counted() {
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.make("proj/.env", "TOKEN=1");
    rig.dir("out");
    let answer = copy_items(&rig.host, &agent_call(), &rig.params(&["proj"], "out"))
        .await
        .expect("a folder holding credentials still copies, minus them");
    assert_eq!(answer["started"], "copy");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 2);
    assert!(
        skipped.items.iter().all(|item| item.reason == SkipCause::Protected),
        "{skipped:?}"
    );
    assert_eq!(names_in(&rig.root.join("out/proj")), ["a.txt"]);
    assert!(rig.root.join("proj/.ssh/id_rsa").exists(), "the source stays whole");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_inside_a_copied_tree_is_never_followed_to_its_target() {
    let rig = rig();
    rig.make("outside/secret.txt", "not part of the copy");
    rig.make("proj/a.txt", "mine");
    symlink(rig.root.join("outside"), rig.root.join("proj/via")).expect("a link");
    rig.dir("out");
    copy_items(&rig.host, &agent_call(), &rig.params(&["proj"], "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    let landed = rig.root.join("out/proj/via");
    let meta = std::fs::symlink_metadata(&landed);
    assert!(
        meta.is_err() || meta.expect("meta").file_type().is_symlink(),
        "a link lands as a link or stays behind, never as the folder it points at"
    );
    assert!(!rig.root.join("out/proj/via/secret.txt").is_file() || landed.is_symlink());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_lands_in_an_autostart_place_is_judged_at_its_landing() {
    let rig = rig();
    rig.make("kit/LaunchAgents/x.plist", "run me");
    rig.dir("home");
    let (_, token, data) =
        refused(copy_items(&rig.host, &agent_call(), &rig.params(&["kit/LaunchAgents"], "home")).await);
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("writeProtected", Some("autostart"))
    );
    assert!(names_in(&rig.root.join("home")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_that_is_a_link_into_credentials_is_refused() {
    let rig = rig();
    rig.make("home/.ssh/keep", "k");
    rig.make("docs/a.txt", "a");
    symlink(rig.root.join("home/.ssh"), rig.root.join("innocent")).expect("a link");
    let (_, token, _) = refused(copy_items(&rig.host, &agent_call(), &rig.params(&["docs/a.txt"], "innocent")).await);
    assert_eq!(token, "writeProtected");
    assert_eq!(names_in(&rig.root.join("home/.ssh")), ["keep"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_covers_only_what_the_question_showed() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b, which nobody agreed to");
    rig.dir("out");
    let shown = plan_transfer(
        &rig.host,
        TransferKind::Copy,
        &rig.params(&["docs/a.txt"], "out"),
        &Default::default(),
    )
    .await
    .expect("it plans")
    .expect("every end places");

    // The call that arrives names another file; what was shown is what runs.
    copy_items(&rig.host, &agreed_call(shown), &rig.params(&["docs/b.txt"], "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"], "b.txt never went");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_isnt_there_refuses_instead_of_starting_a_copy_of_nothing() {
    let rig = rig();
    rig.dir("out");
    let (_, token, data) = refused(copy_items(&rig.host, &agent_call(), &rig.params(&["gone.txt"], "out")).await);
    assert_eq!(
        (token.as_str(), data["state"].as_str()),
        ("sourceUnavailable", Some("gone"))
    );
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_schema_doesnt_declare_is_refused_typed() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut params = rig.params(&["docs/a.txt"], "out");
    params["overwrite"] = json!(true);
    let (code, token, data) = refused(copy_items(&rig.host, &agent_call(), &params).await);
    assert_eq!(
        (code, token.as_str(), data["field"].as_str()),
        (-32602, "invalidParams", Some("overwrite"))
    );
    assert!(!rig.started());
}

#[test]
fn the_schema_is_flat_closed_and_names_every_field() {
    let schema = crate::schemas::copy_items();
    let properties = schema["properties"].as_object().expect("properties");
    for field in [
        "paths",
        "volumeId",
        "destination",
        "destinationVolumeId",
        "onConflict",
        "dryRun",
    ] {
        assert!(properties.contains_key(field), "{field}");
    }
    assert_eq!(schema["required"], json!(["paths", "destination"]));
    assert_eq!(schema["additionalProperties"], json!(false));
    let _: &Value = &schema;
}
