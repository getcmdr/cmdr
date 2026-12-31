//! `move`'s cells, through the tool's own door (decode, run, shape). The transfer layer's
//! gate, held destination, and scoped yes have their cells in `transfer/tests.rs`; these pin that
//! the TOOL runs every move through them (never around), and what the tool adds: the answer's
//! shape, `dryRun`, both clash policies, two volume kinds, the folder skip, the journal, and undo.
//! Unix only: the cells place real temp paths under `/`.
//!
//! Not here: a cross-filesystem move (a scratch folder is one filesystem), which the engine's own
//! cells pin end to end (`transfer/move_op/move_agent_tests.rs`: a Skip keeps the source and stays
//! rollbackable, a clash born after the check is left alone), and a cancel mid-move
//! (`journal_capture_volume_tests`), which `move` calls unchanged.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{Initiator, OpKind, RollbackState};
use cmdr_operations::host::OperationEventSink;
use cmdr_operations::testing::{CollectorEventSink, TestOperations};
use cmdr_operations::{ConflictResolution, SkipCause};
use serde_json::{Value, json};

use super::*;
use crate::host::{ContentGate, leave_out_hook};
use crate::test_support::agent_call;
use crate::write::host_tests::{FsGate, local_fact, write_host_gated};
use crate::write::transfer::tests::{agreed_call, done_row, names_in, refused, rig, rig_with_journal, roll_back};
use crate::write::{TransferKind, plan_transfer};

const WAIT: Duration = Duration::from_secs(10);

// ============================================================================
// An ordinary move
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_move_lands_a_file_and_a_folder_and_takes_them_from_the_source() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    rig.make("docs/sub/b.txt", "from b");
    rig.dir("out");
    let answer = move_items(
        &rig.host,
        &agent_call(),
        &rig.params(&["docs/a.txt", "docs/sub"], "out"),
    )
    .await
    .expect("it starts");

    assert_eq!(answer["started"], "move");
    assert_eq!(answer["sources"], 2);
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer["operationId"].is_string());
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "sub"]);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/sub/b.txt")).expect("read"),
        "from b"
    );
    assert!(!rig.root.join("docs/a.txt").exists(), "a move takes its source");
    assert!(!rig.root.join("docs/sub").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_leaves_the_item_where_it_is_by_default_and_lands_beside_with_keep_both() {
    for (policy, expected_out, source_stays) in [
        (None, vec!["a.txt"], true),
        (Some("keepBoth"), vec!["a (1).txt", "a.txt"], false),
    ] {
        let rig = rig();
        rig.make("docs/a.txt", "from docs");
        rig.make("out/a.txt", "already here");
        let mut params = rig.params(&["docs/a.txt"], "out");
        if let Some(policy) = policy {
            params["onConflict"] = json!(policy);
        }
        move_items(&rig.host, &agent_call(), &params).await.expect("it starts");
        rig.settled().await;
        assert_eq!(names_in(&rig.root.join("out")), expected_out, "{policy:?}");
        assert_eq!(
            std::fs::read_to_string(rig.root.join("out/a.txt")).expect("read"),
            "already here",
            "an overwrite is never offered"
        );
        assert_eq!(rig.root.join("docs/a.txt").exists(), source_stays, "{policy:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_meeting_a_folder_is_skipped_and_stays_whole_at_the_source() {
    // The halfway rule (M10a): a merge would end the undo, so an agent's move leaves the folder.
    let (rig, log) = rig_with_journal("move-items-folder-skip");
    rig.make("docs/sub/x.txt", "mine");
    rig.make("docs/other.txt", "other");
    rig.make("out/sub/y.txt", "theirs");
    let answer = move_items(
        &rig.host,
        &agent_call(),
        &rig.params(&["docs/sub", "docs/other.txt"], "out"),
    )
    .await
    .expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");

    assert_eq!(skipped.total, 1, "{skipped:?}");
    assert!(
        matches!(skipped.items[0].reason, SkipCause::Conflict { .. }),
        "{skipped:?}"
    );
    assert_eq!(names_in(&rig.root.join("out/sub")), ["y.txt"], "nothing merged");
    assert!(rig.root.join("docs/sub/x.txt").exists(), "the folder stays whole");
    assert!(rig.root.join("out/other.txt").exists(), "the rest moved");
    let row = done_row(&log, answer["operationId"].as_str().expect("an id")).await;
    assert_eq!(
        row.rollback_state,
        RollbackState::Rollbackable,
        "no merge, so undo is whole"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_lands_on_an_in_memory_volume_with_both_policies() {
    for (policy, expected, source_stays) in [
        (ConflictResolution::Skip, vec!["/dest/a.txt"], true),
        (
            ConflictResolution::Rename,
            vec!["/dest/a (1).txt", "/dest/a.txt"],
            false,
        ),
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
        let answer = move_items(&host, &agent_call(), &params).await.expect("it starts");
        assert_eq!(answer["started"], "move");

        wait_until_async(WAIT, "the move to settle", || {
            !sink.settled.lock().expect("no poison").is_empty()
        })
        .await;
        let mut landed: Vec<String> = mem
            .list_directory(AppPath::from_normalized("/dest").expect("canonical"), None)
            .await
            .expect("a listing")
            .into_iter()
            .map(|entry| format!("/dest/{}", entry.name.wire()))
            .collect();
        landed.sort();
        assert_eq!(landed, expected, "{policy:?}");
        assert_eq!(source.exists(), source_stays, "{policy:?}");
    }
}

// ============================================================================
// What a move that copies leaves behind (#2276)
// ============================================================================

/// A host over `source`, and over `dest` where the move goes to another volume.
fn host_between(
    source: &Arc<InMemoryVolume>,
    dest: Option<&Arc<InMemoryVolume>>,
) -> (TestOperations, Host, Arc<CollectorEventSink>) {
    let sink = Arc::new(CollectorEventSink::new());
    let gate = Arc::new(FsGate::default()) as Arc<dyn ContentGate>;
    let (factory_sink, hook) = (sink.clone(), leave_out_hook(gate.clone()));
    let engine = TestOperations::with(|builder| {
        builder
            .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            .protected_entries(hook)
    });
    let mut facts = vec![local_fact("mem", "/", true)];
    engine
        .volumes()
        .register(&test_volume_id("mem"), Arc::clone(source) as Arc<dyn Volume>);
    if let Some(dest) = dest {
        facts.push(local_fact("other", "/", true));
        engine
            .volumes()
            .register(&test_volume_id("other"), Arc::clone(dest) as Arc<dyn Volume>);
    }
    let host = write_host_gated(&engine, facts, None, Some(gate));
    (engine, host, sink)
}

async fn seed(volume: &InMemoryVolume, files: &[&str]) {
    for file in files {
        let file = AppPath::from_normalized(file).expect("canonical");
        volume
            .create_directory_all(cmdr_fs::app_path::PathArithmetic::parent(file).expect("a folder"))
            .await
            .expect("a folder");
        volume.create_file(file, b"x").await.expect("a file");
    }
}

fn move_params(to: &str) -> Value {
    json!({ "paths": ["/src/proj"], "volumeId": "mem", "destination": "/out", "destinationVolumeId": to })
}

/// With nobody to ask, the answer is the only one who says it: what a move between two volumes, or
/// inside a bucket, will leave, in the dry run and again before the real one is over. It's
/// information, so the move still runs, and leaves exactly that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_copies_says_what_it_leaves_before_it_starts() {
    for in_one_bucket in [true, false] {
        let source = Arc::new(match in_one_bucket {
            true => InMemoryVolume::new("mem").with_object_store_renames(),
            false => InMemoryVolume::new("mem"),
        });
        seed(
            &source,
            &["/src/proj/a.txt", "/src/proj/.env", "/src/proj/deploy/secret.key"],
        )
        .await;
        let other = (!in_one_bucket).then(|| Arc::new(InMemoryVolume::new("other")));
        let dest = other.as_ref().unwrap_or(&source);
        seed(dest, &["/out/already.txt"]).await;
        let (_engine, host, sink) = host_between(&source, other.as_ref());
        let mut params = move_params(if in_one_bucket { "mem" } else { "other" });
        let stays = json!({
            "items": [
                { "path": "/src/proj/.env", "reason": { "kind": "protected" } },
                { "path": "/src/proj/deploy/secret.key", "reason": { "kind": "protected" } },
            ],
            "total": 2,
            "complete": true,
        });

        params["dryRun"] = json!(true);
        let plan = move_items(&host, &agent_call(), &params).await.expect("a plan");
        assert_eq!(plan["leavesBehind"], stays, "one bucket: {in_one_bucket}");
        assert_eq!(plan["cautions"], json!([]), "it's no question of its own");

        params["dryRun"] = json!(false);
        let started = move_items(&host, &agent_call(), &params).await.expect("it starts");
        assert_eq!(started["leavesBehind"], stays, "one bucket: {in_one_bucket}");
        wait_until_async(WAIT, "the move to settle", || {
            !sink.settled.lock().expect("no poison").is_empty()
        })
        .await;
        for (file, stayed) in [("a.txt", false), (".env", true), ("deploy/secret.key", true)] {
            let (from, to) = (format!("/src/proj/{file}"), format!("/out/proj/{file}"));
            let exists = |volume: &Arc<InMemoryVolume>, path: &str| {
                let (volume, path) = (Arc::clone(volume), cmdr_operations::testing::app_path_buf(path));
                async move { volume.exists(&path).await }
            };
            assert_eq!(exists(&source, &from).await, stayed, "{from}");
            assert_eq!(exists(dest, &to).await, !stayed, "{to}");
        }
    }
}

/// Everything moves, so there's nothing to say, and a move that renames says nothing either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_leaves_nothing_says_nothing_about_it() {
    for renames_copy in [true, false] {
        let source = Arc::new(match renames_copy {
            true => InMemoryVolume::new("mem").with_object_store_renames(),
            false => InMemoryVolume::new("mem"),
        });
        seed(&source, &["/src/proj/a.txt", "/out/already.txt"]).await;
        let (_engine, host, _sink) = host_between(&source, None);
        let mut params = move_params("mem");
        params["dryRun"] = json!(true);

        let plan = move_items(&host, &agent_call(), &params).await.expect("a plan");

        assert_eq!(plan.get("leavesBehind"), None, "renames copy: {renames_copy}");
    }
}

// ============================================================================
// The journal and undo
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_credits_the_caller_and_undo_puts_the_items_back() {
    for initiator in [Initiator::Agent, Initiator::AiClient] {
        let (rig, log) = rig_with_journal("move-items-credit");
        rig.make("docs/a.txt", "from a");
        rig.make("docs/sub/b.txt", "from b");
        rig.dir("out");
        let call = CallCtx {
            initiator,
            ..agent_call()
        };
        let answer = move_items(&rig.host, &call, &rig.params(&["docs/a.txt", "docs/sub"], "out"))
            .await
            .expect("it starts");
        let id = answer["operationId"].as_str().expect("an id").to_string();

        let row = done_row(&log, &id).await;
        assert_eq!(row.kind, OpKind::Move);
        assert_eq!(
            row.initiator, initiator,
            "the journal credits the caller, never the person"
        );
        assert_eq!(row.rollback_state, RollbackState::Rollbackable);

        let report = roll_back(&rig, &id).await;
        assert!(report.restored > 0, "{report:?}");
        assert!(rig.root.join("docs/a.txt").exists(), "{initiator:?}");
        assert!(rig.root.join("docs/sub/b.txt").exists(), "{initiator:?}");
        assert!(names_in(&rig.root.join("out")).is_empty(), "undo took them back");
    }
}

// ============================================================================
// dryRun
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_answers_the_plan_and_moves_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut params = rig.params(&["docs/a.txt"], "out");
    params["dryRun"] = json!(true);

    let answer = move_items(&rig.host, &agent_call(), &params).await.expect("a plan");

    assert_eq!(answer["dryRun"], true);
    assert_eq!(
        answer["wouldMove"],
        json!([{ "path": rig.path("docs/a.txt"), "name": "a.txt", "result": "lands" }])
    );
    assert_eq!(answer["into"]["path"], rig.path("out"));
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer.get("operationId").is_none() && answer.get("started").is_none());
    assert!(rig.root.join("docs/a.txt").exists(), "the source stays");
    assert!(names_in(&rig.root.join("out")).is_empty(), "nothing landed");
    assert!(!rig.started(), "no operation ran: no progress, no settle");
    assert!(rig._engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_still_refuses_what_the_real_call_refuses() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    let mut params = rig.params(&["home/.ssh/id_rsa"], "out");
    params["dryRun"] = json!(true);
    let (code, token, _) = refused(move_items(&rig.host, &agent_call(), &params).await);
    assert_eq!((code, token.as_str()), (-32602, "protected"));
}

// ============================================================================
// The security cells: every move goes through the gate and the scoped yes
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_source_is_refused_and_stays_where_it_is() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    for sources in [
        vec!["home/.ssh"],
        vec!["home/.ssh/id_rsa"],
        vec!["docs/a.txt", "home/.ssh/id_rsa"],
    ] {
        let (code, token, data) = refused(move_items(&rig.host, &agent_call(), &rig.params(&sources, "out")).await);
        assert_eq!(
            (code, token.as_str(), data["kind"].as_str()),
            (-32602, "protected", Some("credentials"))
        );
    }
    assert!(names_in(&rig.root.join("out")).is_empty());
    assert!(rig.root.join("home/.ssh/id_rsa").exists() && rig.root.join("docs/a.txt").exists());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_holding_cmdrs_own_data_never_moves_whoever_agrees() {
    // `u/holdscmdr` stands for the real data dir in the miniature gate: the journal lives there,
    // and moving it would destroy rollback history.
    let rig = rig();
    rig.make("u/holdscmdr/journal.db", "history");
    rig.dir("out");
    let params = rig.params(&["u/holdscmdr"], "out");

    let (_, token, _) = refused(move_items(&rig.host, &agent_call(), &params).await);
    assert_eq!(token, "holdsCmdrData");
    let failure = plan_transfer(&rig.host, TransferKind::Move, &params, &Default::default())
        .await
        .expect_err("not even a question: nobody can say yes to this");
    assert_eq!(failure.data.expect("data")["refusal"], "holdsCmdrData");
    assert!(rig.root.join("u/holdscmdr/journal.db").exists());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_renames_whole_with_a_secret_inside_needs_a_yes_and_carries_only_what_it_showed() {
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.env", "TOKEN=1");
    rig.dir("out");
    let params = rig.params(&["proj"], "out");

    // Direct mode: nobody to ask, so nothing moves.
    let (_, token, data) = refused(move_items(&rig.host, &agent_call(), &params).await);
    assert_eq!(token, "needsPerson");
    assert!(!data["cautions"].as_array().expect("cautions").is_empty(), "{data}");
    assert!(rig.root.join("proj/.env").exists() && !rig.started());

    // With a person's yes to what the question showed, the folder moves whole.
    let shown = plan_transfer(&rig.host, TransferKind::Move, &params, &Default::default())
        .await
        .expect("it plans")
        .expect("every end places");
    move_items(&rig.host, &agreed_call(shown), &params)
        .await
        .expect("it starts");
    rig.settled().await;
    assert!(rig.root.join("out/proj/.env").exists(), "the yes carried it");
    assert!(!rig.root.join("proj").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_covers_only_what_the_question_showed() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b, which nobody agreed to");
    rig.dir("out");
    let shown = plan_transfer(
        &rig.host,
        TransferKind::Move,
        &rig.params(&["docs/a.txt"], "out"),
        &Default::default(),
    )
    .await
    .expect("it plans")
    .expect("every end places");

    // The call that arrives names another file; what was shown is what runs.
    move_items(&rig.host, &agreed_call(shown), &rig.params(&["docs/b.txt"], "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"], "b.txt never went");
    assert!(rig.root.join("docs/b.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_that_is_a_link_into_credentials_is_refused_and_the_source_stays() {
    let rig = rig();
    rig.make("home/.ssh/keep", "k");
    rig.make("docs/a.txt", "a");
    std::os::unix::fs::symlink(rig.root.join("home/.ssh"), rig.root.join("innocent")).expect("a link");
    let (_, token, _) = refused(move_items(&rig.host, &agent_call(), &rig.params(&["docs/a.txt"], "innocent")).await);
    assert_eq!(token, "writeProtected");
    assert_eq!(names_in(&rig.root.join("home/.ssh")), ["keep"]);
    assert!(rig.root.join("docs/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_isnt_there_refuses_instead_of_starting_a_move_of_nothing() {
    let rig = rig();
    rig.dir("out");
    let (_, token, data) = refused(move_items(&rig.host, &agent_call(), &rig.params(&["gone.txt"], "out")).await);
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
    let (code, token, data) = refused(move_items(&rig.host, &agent_call(), &params).await);
    assert_eq!(
        (code, token.as_str(), data["field"].as_str()),
        (-32602, "invalidParams", Some("overwrite"))
    );
    assert!(!rig.started());
}

#[test]
fn the_schema_is_flat_closed_and_names_every_field() {
    let schema = crate::schemas::move_items();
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
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_spelled_with_a_dot_segment_still_shows_the_secret_it_carries() {
    // `x/./proj` and `x//proj` name `x/proj`. The walk reports entries in the parsed spelling, so a
    // plan that matched them to sources by raw text would show no caution, and a person's yes to
    // that empty question would still let the rename carry `.env` (a host without the app's path
    // door, which normalizes every path field, is the one that spells it this way).
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/deploy/.env", "TOKEN=1");
    rig.dir("out");
    for spelling in ["/./proj", "//proj"] {
        let params = json!({
            "paths": [format!("{}{spelling}", rig.root.display())],
            "destination": rig.path("out"),
        });
        let shown = plan_transfer(&rig.host, TransferKind::Move, &params, &Default::default())
            .await
            .expect("it plans")
            .expect("every end places");
        assert_eq!(shown.cautions.len(), 1, "{spelling}: {:?}", shown.cautions);
        let (_, token, _) = refused(move_items(&rig.host, &agent_call(), &params).await);
        assert_eq!(token, "needsPerson", "{spelling}");
    }
    assert!(rig.root.join("proj/deploy/.env").exists() && !rig.started());
}
