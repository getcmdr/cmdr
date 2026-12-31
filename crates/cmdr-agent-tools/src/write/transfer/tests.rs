//! The transfer layer's cells: the sensitive gate on every end of a write, the destination held to
//! its physical identity from the plan to the start, and what a person agreed to being what runs.
//! Real folders under a temp dir, a real local engine, and a gate with the host's rules in
//! miniature (`FsGate`). Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use cmdr_fs::volume::root_volume_id;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::host::OperationEventSink;
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog, TestOperations};
use cmdr_operations::{SkipCause, SkippedItems};
use serde_json::{Value, json};

use super::*;
use crate::ctx::{Caution, Consent};
use crate::host::{ContentGate, SettledOps, WriteTargetRefusal, leave_out_hook};
use crate::json::wire;
use crate::test_support::agent_call;
use crate::tool::WireRefusal;
use crate::write::host_tests::{FsGate, local_fact, write_host_builder, write_host_gated};

const WAIT: Duration = Duration::from_secs(10);

/// A scratch disk with a host over it: the engine's sink is `sink`, its protected-entries hook is
/// the gate's own, and the gate is the one every cell asks.
pub(in crate::write) struct Rig {
    pub(in crate::write) _engine: TestOperations,
    pub(in crate::write) host: Host,
    pub(in crate::write) sink: Arc<CollectorEventSink>,
    pub(in crate::write) gate: Arc<FsGate>,
    pub(in crate::write) root: PathBuf,
    _dir: tempfile::TempDir,
}

pub(in crate::write) fn rig() -> Rig {
    build_rig(None)
}

/// [`rig`] with a real operation journal, so a cell reads the rows a call leaves and rolls one back.
pub(in crate::write) fn rig_with_journal(label: &str) -> (Rig, TestOperationLog) {
    let log = TestOperationLog::opened(label);
    let rig = build_rig(Some(&log));
    (rig, log)
}

/// [`rig_with_journal`] whose operations report to `ends`, which is also the host's record of
/// what has ended, as the app's sink and its ring are one.
pub(in crate::write) fn rig_ending_through<E>(label: &str, ends: Arc<E>) -> (Rig, TestOperationLog)
where
    E: OperationEventSink + SettledOps + 'static,
{
    let log = TestOperationLog::opened(label);
    let rig = build_rig_ending_through(Some(&log), Arc::clone(&ends) as Arc<dyn OperationEventSink>, Some(ends));
    (rig, log)
}

fn build_rig(log: Option<&TestOperationLog>) -> Rig {
    let sink = Arc::new(CollectorEventSink::new());
    Rig {
        sink: Arc::clone(&sink),
        ..build_rig_ending_through(log, sink, None)
    }
}

fn build_rig_ending_through(
    log: Option<&TestOperationLog>,
    reported_to: Arc<dyn OperationEventSink>,
    settled: Option<Arc<dyn SettledOps>>,
) -> Rig {
    let gate = Arc::new(FsGate::default());
    let hook = leave_out_hook(gate.clone() as Arc<dyn ContentGate>);
    let journal = log.map(|log| log.log().clone());
    let engine = TestOperations::with(|builder| {
        let builder = builder
            .operation_sinks(Box::new(move || Arc::clone(&reported_to)))
            .protected_entries(hook);
        match journal {
            Some(journal) => builder.operation_log(journal),
            None => builder,
        }
    });
    engine.register_local_root();
    let host = write_host_builder(
        &engine,
        vec![local_fact("root", "/", true)],
        None,
        Some(gate.clone() as Arc<dyn ContentGate>),
    );
    let host = match settled {
        Some(settled) => host.settled_ops(settled).build(),
        None => host.build(),
    };
    let dir = tempfile::tempdir().expect("a scratch folder");
    // The real spelling: `/var` is a link on a Mac, and the gate follows links.
    let root = dir.path().canonicalize().expect("a real path");
    Rig {
        _engine: engine,
        host,
        sink: Arc::new(CollectorEventSink::new()),
        gate,
        root,
        _dir: dir,
    }
}

impl Rig {
    pub(in crate::write) fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }

    pub(in crate::write) fn make(&self, rel: &str, content: &str) {
        let at = self.root.join(rel);
        std::fs::create_dir_all(at.parent().expect("a parent")).expect("a folder");
        std::fs::write(at, content).expect("a file");
    }

    pub(in crate::write) fn dir(&self, rel: &str) {
        std::fs::create_dir_all(self.root.join(rel)).expect("a folder");
    }

    /// The params of a transfer of `paths` into `destination`.
    pub(in crate::write) fn params(&self, paths: &[&str], destination: &str) -> Value {
        json!({
            "paths": paths.iter().map(|rel| self.path(rel)).collect::<Vec<_>>(),
            "destination": self.path(destination),
        })
    }

    pub(in crate::write) async fn settled(&self) -> Option<SkippedItems> {
        wait_until_async(WAIT, "the operation to settle", || {
            !self.sink.settled.lock().expect("no poison").is_empty()
        })
        .await;
        self.sink.settled.lock().expect("no poison")[0].skipped.clone()
    }

    pub(in crate::write) fn started(&self) -> bool {
        !self.sink.settled.lock().expect("no poison").is_empty()
            || !self.sink.progress.lock().expect("no poison").is_empty()
    }
}

/// The journal row of operation `id` once it's done.
pub(in crate::write) async fn done_row(log: &TestOperationLog, id: &str) -> cmdr_operation_log::store::OperationRow {
    use cmdr_operation_log::store::{open_read_connection, read_operation};
    use cmdr_operation_log::types::ExecutionStatus;
    let db = log.db().to_path_buf();
    wait_until_async(WAIT, "the journal row to settle", || {
        open_read_connection(&db)
            .ok()
            .and_then(|conn| read_operation(&conn, &OperationId::from_wire(id)).ok().flatten())
            .is_some_and(|row| row.execution_status == ExecutionStatus::Done)
    })
    .await;
    let conn = open_read_connection(&db).expect("read connection");
    read_operation(&conn, &OperationId::from_wire(id))
        .expect("read")
        .expect("a row")
}

/// Roll operation `id` back, as a caller `initiator` would, and wait for it.
pub(in crate::write) async fn roll_back(rig: &Rig, id: &str) -> cmdr_operations::UndoReport {
    rig._engine
        .undo_operations(
            &[OperationId::from_wire(id)],
            cmdr_operation_log::types::Initiator::Agent,
            Arc::new(CollectorEventSink::new()) as Arc<dyn OperationEventSink>,
        )
        .await
}

/// A refusal's code, token, and data.
pub(in crate::write) fn refused(answer: ToolAnswer) -> (i32, String, Value) {
    let failure = answer.expect_err("a refusal");
    let data = failure.data.clone().expect("a refusal carries data");
    let token = data["refusal"].as_str().expect("a token").to_string();
    (failure.code, token, data)
}

pub(in crate::write) fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

pub(in crate::write) fn agreed_call(intent: WriteIntent) -> CallCtx {
    CallCtx {
        consent: Consent::Agreed(Box::new(intent)),
        agent: None,
        scope: None,
        walked: crate::WalkedPlaces::default(),
        ..agent_call()
    }
}

async fn planned(rig: &Rig, kind: TransferKind, params: &Value) -> WriteIntent {
    plan_transfer(&rig.host, kind, params, &Default::default())
        .await
        .expect("it plans")
        .expect("every end places")
}

/// `cmdr copy one.txt nowhere` makes a folder `nowhere`, so the question has to know that it's new.
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_says_whether_the_destination_has_to_be_made() {
    let rig = rig();
    rig.make("docs/one.txt", "x");
    rig.dir("out");
    for kind in [TransferKind::Copy, TransferKind::Move] {
        for (into, is_new) in [("out", false), ("nowhere", true), ("nowhere/deep", true)] {
            let intent = planned(&rig, kind, &rig.params(&["docs/one.txt"], into)).await;
            assert_eq!(intent.destination_is_new, is_new, "{kind:?} into {into}");
        }
    }
    assert!(!rig.root.join("nowhere").exists(), "a plan makes nothing");
}

// ============================================================================
// The gate on sources: a read by another name
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_credentials_folder_can_not_be_copied_or_moved_out() {
    for kind in [TransferKind::Copy, TransferKind::Move] {
        let rig = rig();
        rig.make("home/.ssh/id_rsa", "private");
        rig.dir("out");
        let (code, token, data) = refused(
            start_transfer(
                &rig.host,
                &agent_call(),
                kind,
                &rig.params(&["home/.ssh/id_rsa"], "out"),
            )
            .await,
        );
        assert_eq!((code, token.as_str()), (-32602, "protected"), "{kind:?}");
        assert_eq!(data["side"], "source");
        assert_eq!(data["kind"], "credentials");
        assert!(names_in(&rig.root.join("out")).is_empty(), "{kind:?}: nothing landed");
        assert!(rig.root.join("home/.ssh/id_rsa").exists(), "{kind:?}: the key stayed");
        assert!(!rig.started(), "{kind:?}: no operation started");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_holding_the_credentials_is_named_by_the_one_who_is_copied() {
    // `home/.ssh` itself as a source.
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    let (_, token, data) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["home/.ssh"], "out"),
        )
        .await,
    );
    assert_eq!(token, "protected");
    assert_eq!(data["path"], rig.path("home/.ssh"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_the_credentials_is_a_way_to_them_and_refuses() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("docs");
    rig.dir("out");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs/innocent")).expect("a link");
    // The link as the source, and a file seen through the link.
    for source in ["docs/innocent", "docs/innocent/id_rsa"] {
        let (_, token, data) = refused(
            start_transfer(
                &rig.host,
                &agent_call(),
                TransferKind::Copy,
                &rig.params(&[source], "out"),
            )
            .await,
        );
        assert_eq!(
            (token.as_str(), data["kind"].as_str()),
            ("protected", Some("credentials")),
            "{source}"
        );
    }
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_protected_source_among_fine_ones_refuses_the_whole_call() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    let (_, token, data) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["docs/a.txt", "home/.ssh/id_rsa"], "out"),
        )
        .await,
    );
    assert_eq!(token, "protected");
    assert_eq!(data["path"], rig.path("home/.ssh/id_rsa"));
    assert!(
        names_in(&rig.root.join("out")).is_empty(),
        "the fine one didn't go either"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_nobody_can_vouch_for_fails_closed() {
    let rig = rig();
    rig.make("hung/a.txt", "a");
    rig.dir("out");
    let (_, token, _) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["hung/a.txt"], "out"),
        )
        .await,
    );
    assert_eq!(token, "sourceUnchecked");
    assert!(!rig.started());
}

// ============================================================================
// Protected entries inside a folder: left out and counted
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_inside_a_copied_folder_stay_out_and_are_counted() {
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.make("proj/notes/secret.key", "private");
    rig.make("proj/.env", "TOKEN=1");
    rig.make("proj/.env.local", "TOKEN=2");
    rig.dir("out");
    let answer = start_transfer(
        &rig.host,
        &agent_call(),
        TransferKind::Copy,
        &rig.params(&["proj"], "out"),
    )
    .await
    .expect("a folder holding credentials still copies, minus them");
    assert_eq!(answer["started"], "copy");

    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(
        skipped.total, 4,
        "the `.ssh` folder, `secret.key`, `.env`, and `.env.local`, each counted"
    );
    assert!(
        skipped.items.iter().all(|item| item.reason == SkipCause::Protected),
        "{skipped:?}"
    );
    assert_eq!(names_in(&rig.root.join("out/proj")), ["a.txt", "notes"]);
    assert!(
        names_in(&rig.root.join("out/proj/notes")).is_empty(),
        "the key stayed behind"
    );
    assert!(
        rig.root.join("proj/.ssh/id_rsa").exists(),
        "a copy leaves the source whole"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_plan_the_ask_reads_refuses_a_protected_end_before_anyone_is_asked() {
    // The start re-runs the gate, so only a cell on the plan itself proves the person isn't asked
    // about a write that was never allowed.
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("hung/out");
    rig.dir("home/Library/LaunchAgents");
    rig.dir("out");
    for (params, token) in [
        (rig.params(&["home/.ssh/id_rsa"], "out"), "protected"),
        (rig.params(&["docs/a.txt"], "home/.ssh"), "writeProtected"),
        (
            rig.params(&["docs/a.txt"], "home/Library/LaunchAgents"),
            "writeProtected",
        ),
        (rig.params(&["docs/a.txt"], "hung/out"), "writeTargetUnchecked"),
        (rig.params(&["hung/a.txt"], "out"), "sourceUnchecked"),
    ] {
        let failure = plan_transfer(&rig.host, TransferKind::Copy, &params, &Default::default())
            .await
            .expect_err("a refusal, not an intent to ask about");
        assert_eq!(failure.data.expect("data")["refusal"], token, "{params}");
    }
}

// ============================================================================
// The gate on destinations
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn nothing_lands_in_credentials_or_in_a_place_a_program_starts_from() {
    for (destination, kind) in [("home/.ssh", "credentials"), ("home/Library/LaunchAgents", "autostart")] {
        let rig = rig();
        rig.make("docs/a.txt", "a");
        rig.dir(destination);
        let (code, token, data) = refused(
            start_transfer(
                &rig.host,
                &agent_call(),
                TransferKind::Copy,
                &rig.params(&["docs/a.txt"], destination),
            )
            .await,
        );
        assert_eq!((code, token.as_str()), (-32602, "writeProtected"), "{destination}");
        assert_eq!(data["kind"], kind);
        assert!(names_in(&rig.root.join(destination)).is_empty(), "{destination}");
        assert!(!rig.started());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_lands_in_an_autostart_place_is_caught_at_its_landing() {
    // The destination is fine; the folder copied into it is named like the place.
    let rig = rig();
    rig.make("stash/LaunchAgents/evil.plist", "runs later");
    rig.dir("home/Library");
    let (_, token, data) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Move,
            &rig.params(&["stash/LaunchAgents"], "home/Library"),
        )
        .await,
    );
    assert_eq!(token, "writeProtected");
    assert_eq!(data["kind"], "autostart");
    assert!(
        rig.root.join("stash/LaunchAgents/evil.plist").exists(),
        "the folder stayed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_leads_a_destination_into_credentials_refuses_the_same() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("home/.ssh");
    rig.dir("out");
    symlink(rig.root.join("home/.ssh"), rig.root.join("out/shortcut")).expect("a link");
    let (_, token, data) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["docs/a.txt"], "out/shortcut"),
        )
        .await,
    );
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("writeProtected", Some("credentials"))
    );
    assert!(names_in(&rig.root.join("home/.ssh")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_nobody_can_vouch_for_fails_closed() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("hung/out");
    let (_, token, _) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["docs/a.txt"], "hung/out"),
        )
        .await,
    );
    assert_eq!(token, "writeTargetUnchecked");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_gate_transfers_nothing() {
    let engine = TestOperations::new();
    engine.register_local_root();
    let host = write_host_gated(&engine, vec![local_fact("root", "/", true)], None, None);
    let (code, token, data) = refused(
        start_transfer(
            &host,
            &agent_call(),
            TransferKind::Copy,
            &json!({ "paths": ["/tmp/a"], "destination": "/tmp/b" }),
        )
        .await,
    );
    assert_eq!((code, token.as_str()), (-32603, "unavailable"));
    assert_eq!(data["seam"], "contentGate");
}

// ============================================================================
// The gate helpers a rename and a compress will call
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_out_of_credentials_and_a_rename_into_them_are_both_refused() {
    use super::super::gate::{check_new_path, check_sources};
    let rig = rig();
    rig.make("home/.aws/credentials", "secret");
    rig.make("docs/a.txt", "a");
    let gate: &dyn ContentGate = &*rig.gate;
    let source = Location {
        volume_id: root_volume_id(),
        path: rig.path("home/.aws"),
    };
    // `.aws` isn't in the miniature gate's rules; `.ssh` is. The rule's name is the host's, the
    // shape is what the cell pins: a protected source refuses, and a protected new path refuses.
    let ssh = Location {
        volume_id: root_volume_id(),
        path: rig.path("home/.ssh"),
    };
    rig.dir("home/.ssh");
    assert!(check_sources(gate, &[source]).await.is_ok());
    assert!(matches!(
        check_sources(gate, std::slice::from_ref(&ssh)).await,
        Err(TransferRefusal::Protected {
            side: Side::Source,
            kind: WriteTargetRefusal::Credentials,
            ..
        })
    ));
    assert!(matches!(
        check_new_path(gate, &rig.path("home/.ssh/renamed")).await,
        Err(TransferRefusal::WriteProtected {
            kind: WriteTargetRefusal::Credentials,
            ..
        })
    ));
    assert!(check_new_path(gate, &rig.path("docs/b.txt")).await.is_ok());
}

// ============================================================================
// The destination held from the plan to the start
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_swapped_for_a_link_between_two_reads_reads_as_a_different_intent() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("elsewhere");
    let params = rig.params(&["docs/a.txt"], "out");
    let first = planned(&rig, TransferKind::Copy, &params).await;
    let again = planned(&rig, TransferKind::Copy, &params).await;
    assert_eq!(first, again, "the same place reads the same, twice");

    std::fs::remove_dir(rig.root.join("out")).expect("remove");
    symlink(rig.root.join("elsewhere"), rig.root.join("out")).expect("a link");
    let swapped = planned(&rig, TransferKind::Copy, &params).await;
    assert_ne!(first, swapped, "the ask's second read sees the swap");
    assert_ne!(first.destination_identity, swapped.destination_identity);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_swapped_between_the_yes_and_the_start_refuses_and_writes_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("elsewhere");
    let params = rig.params(&["docs/a.txt"], "out");
    let agreed = planned(&rig, TransferKind::Copy, &params).await;

    // The person said yes; then the folder became a link to another one.
    std::fs::remove_dir(rig.root.join("out")).expect("remove");
    symlink(rig.root.join("elsewhere"), rig.root.join("out")).expect("a link");

    let (code, token, data) =
        refused(start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Copy, &params).await);
    assert_eq!((code, token.as_str()), (-32602, "destinationChanged"));
    assert_eq!(data["path"], rig.path("out"));
    assert!(
        names_in(&rig.root.join("elsewhere")).is_empty(),
        "nothing landed through the link"
    );
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_swapped_for_a_link_into_credentials_refuses_as_protected_first() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("home/.ssh");
    let params = rig.params(&["docs/a.txt"], "out");
    let agreed = planned(&rig, TransferKind::Copy, &params).await;
    std::fs::remove_dir(rig.root.join("out")).expect("remove");
    symlink(rig.root.join("home/.ssh"), rig.root.join("out")).expect("a link");

    let (_, token, data) = refused(start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Copy, &params).await);
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("writeProtected", Some("credentials"))
    );
    assert!(names_in(&rig.root.join("home/.ssh")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_folder_that_became_a_link_to_credentials_refuses_at_the_start() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/a.txt", "private");
    rig.dir("out");
    let params = rig.params(&["docs/a.txt"], "out");
    let agreed = planned(&rig, TransferKind::Copy, &params).await;

    // `docs` becomes a link to `home/.ssh`, which holds an `a.txt` of its own.
    std::fs::remove_dir_all(rig.root.join("docs")).expect("remove");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs")).expect("a link");

    let (_, token, data) = refused(start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Copy, &params).await);
    assert_eq!((token.as_str(), data["side"].as_str()), ("protected", Some("source")));
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_nobody_asked_the_start_plans_from_the_params_and_runs() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let answer = start_transfer(
        &rig.host,
        &agent_call(),
        TransferKind::Copy,
        &rig.params(&["docs/a.txt"], "out"),
    )
    .await
    .expect("direct mode runs from the intent");
    assert_eq!(answer["started"], "copy");
    assert_eq!(answer["sources"], 1);
    assert!(answer["operationId"].is_string());
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"]);
}

// ============================================================================
// What the person agreed to is what runs
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_runs_the_agreed_intent_and_never_the_params_it_was_called_with() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    rig.make("docs/b.txt", "from b");
    rig.make("out/a.txt", "already here");
    rig.dir("out");
    let agreed_params = rig.params(&["docs/a.txt"], "out");
    let agreed = planned(&rig, TransferKind::Copy, &agreed_params).await;
    assert_eq!(agreed.policy, ConflictResolution::Skip);

    // The call that arrives carries other sources and another policy.
    let mut called_with = rig.params(&["docs/b.txt"], "out");
    called_with["onConflict"] = json!("keepBoth");
    start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Copy, &called_with)
        .await
        .expect("it starts");

    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 1, "a.txt met its twin and was skipped, as agreed");
    assert_eq!(
        names_in(&rig.root.join("out")),
        ["a.txt"],
        "b.txt never went, and nothing was renamed"
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/a.txt")).expect("read"),
        "already here"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_intent_agreed_for_another_kind_of_write_does_not_run_as_this_one() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let params = rig.params(&["docs/a.txt"], "out");
    let agreed_move = planned(&rig, TransferKind::Move, &params).await;
    let failure = start_transfer(&rig.host, &agreed_call(agreed_move), TransferKind::Copy, &params)
        .await
        .expect_err("a mismatch");
    assert_eq!(failure.code, -32603, "the host's break, not the caller's refusal");
    assert!(failure.data.is_none());
    assert!(rig.root.join("docs/a.txt").exists());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_changed_after_the_yes_is_left_out_at_admission() {
    let rig = rig();
    rig.make("docs/a.txt", "what the person saw");
    rig.make("docs/b.txt", "untouched");
    rig.dir("out");
    let params = rig.params(&["docs/a.txt", "docs/b.txt"], "out");
    let agreed = planned(&rig, TransferKind::Copy, &params).await;

    // After the yes, `a.txt` is replaced by something longer.
    std::fs::write(rig.root.join("docs/a.txt"), "something else entirely, much longer").expect("rewrite");

    start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Copy, &params)
        .await
        .expect("it starts");
    rig.settled().await;
    assert_eq!(
        names_in(&rig.root.join("out")),
        ["b.txt"],
        "only what was agreed to still is"
    );
    let drifted = rig.sink.source_items_done.lock().expect("no poison");
    assert!(
        drifted.iter().any(|done| done.source_path.ends_with("docs/a.txt")
            && done.skip_reason == Some(cmdr_operation_log::types::SkipReason::Drift)),
        "the engine named the drift: {drifted:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_isnt_there_refuses_instead_of_starting_a_transfer_of_nothing() {
    let rig = rig();
    rig.dir("out");
    let (_, token, data) = refused(
        start_transfer(
            &rig.host,
            &agent_call(),
            TransferKind::Copy,
            &rig.params(&["docs/missing.txt"], "out"),
        )
        .await,
    );
    assert_eq!(
        (token.as_str(), data["state"].as_str()),
        ("sourceUnavailable", Some("gone"))
    );
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn sources_on_two_volumes_refuse_naming_the_groups() {
    let engine = TestOperations::new();
    engine.register_local_root();
    let gate = Arc::new(FsGate::default());
    let host = write_host_gated(
        &engine,
        vec![local_fact("root", "/", true), local_fact("usb", "/Volumes/usb", true)],
        None,
        Some(gate as Arc<dyn ContentGate>),
    );
    let (_, token, data) = refused(
        start_transfer(
            &host,
            &agent_call(),
            TransferKind::Copy,
            &json!({ "paths": ["/tmp/a", "/Volumes/usb/b"], "destination": "/tmp/out" }),
        )
        .await,
    );
    assert_eq!(token, "sourcesSpanVolumes");
    assert_eq!(data["groups"].as_array().map(Vec::len), Some(2));
}

// ============================================================================
// Ground under a source or a landing: anchored protection travels with its parent
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_the_parent_of_protected_ground_needs_a_yes_and_a_copy_does_not() {
    let rig = rig();
    rig.make("u/Library/Application Support/Chrome/Cookies", "private");
    rig.dir("out");
    let params = rig.params(&["u/Library/Application Support"], "out");

    // A copy carries nothing along as protected: the engine leaves entries out by name.
    let copy = planned(&rig, TransferKind::Copy, &params).await;
    assert!(copy.cautions.is_empty());

    // A move takes the ground with it, so the plan says so for the question.
    let moving = planned(&rig, TransferKind::Move, &params).await;
    assert_eq!(
        moving.cautions,
        [Caution::HoldsProtected {
            kinds: vec![WriteTargetRefusal::BrowserData],
            path: rig.path("u/Library/Application Support"),
            inside: None,
            more: 0,
        }],
        "the caution names the item it's about"
    );

    // Nobody asked: refused, nothing moved.
    let (code, token, data) = refused(start_transfer(&rig.host, &agent_call(), TransferKind::Move, &params).await);
    assert_eq!((code, token.as_str()), (-32602, "needsPerson"));
    assert_eq!(data["cautions"][0]["why"], "holdsProtected");
    assert!(rig.root.join("u/Library/Application Support/Chrome/Cookies").exists());
    assert!(!rig.started());

    // A person who saw it said yes: it runs.
    start_transfer(&rig.host, &agreed_call(moving), TransferKind::Move, &params)
        .await
        .expect("a yes covers it");
    rig.settled().await;
    assert!(rig.root.join("out/Application Support").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_holds_cmdrs_own_data_moves_whoever_agrees() {
    let rig = rig();
    rig.make("u/holdscmdr/app/journal.db", "history");
    rig.dir("out");
    let params = rig.params(&["u/holdscmdr"], "out");
    let failure = plan_transfer(&rig.host, TransferKind::Move, &params, &Default::default())
        .await
        .expect_err("refused at the plan");
    let data = failure.data.expect("data");
    assert_eq!(data["refusal"], "holdsCmdrData");
    // A copy leaves protected entries out: only a MOVE takes the data along.
    let copy = plan_transfer(&rig.host, TransferKind::Copy, &params, &Default::default())
        .await
        .expect("a copy plans")
        .expect("placed");
    assert!(copy.cautions.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_merges_into_autostart_ground_needs_a_yes_at_every_depth() {
    // `dotfiles/Library/LaunchAgents/x.plist` copied into `home` lands at `home/Library/LaunchAgents/x.plist`:
    // the top-level name `Library` is fine for `write_target`, and only the ground under it is the risk.
    let rig = rig();
    rig.make("dl/Library/LaunchAgents/com.example.plist", "runs later");
    rig.make("dl/.git/hooks/pre-commit", "runs on commit");
    rig.dir("fresh");
    let params = rig.params(&["dl/Library"], "fresh");
    // A landing nothing is at merges into nothing: no question (the engine still judges each
    // entry where it lands, and the start's recompute catches one that appears later).
    assert!(planned(&rig, TransferKind::Copy, &params).await.cautions.is_empty());
    rig.dir("home/Library");
    let params = rig.params(&["dl/Library"], "home");
    let intent = planned(&rig, TransferKind::Copy, &params).await;
    assert_eq!(
        intent.cautions,
        [Caution::LandsInProtected {
            kinds: vec![WriteTargetRefusal::BrowserData, WriteTargetRefusal::Autostart],
            path: rig.path("home/Library"),
            inside: None,
            more: 0,
        }],
        "every kind of ground there, the one that runs code among them"
    );
    let (_, token, _) = refused(start_transfer(&rig.host, &agent_call(), TransferKind::Copy, &params).await);
    assert_eq!(token, "needsPerson");
    assert!(!rig.root.join("home/Library/LaunchAgents").exists(), "nothing landed");

    // The same through a `.git` folder into a repo.
    rig.dir("repo/.git");
    let git = rig.params(&["dl/.git"], "repo");
    assert_eq!(planned(&rig, TransferKind::Copy, &git).await.cautions.len(), 1);
    let (_, token, _) = refused(start_transfer(&rig.host, &agent_call(), TransferKind::Copy, &git).await);
    assert_eq!(token, "needsPerson");

    // With the person's yes it runs.
    start_transfer(&rig.host, &agreed_call(intent), TransferKind::Copy, &params)
        .await
        .expect("a yes covers it");
    rig.settled().await;
    assert!(rig.root.join("home/Library/LaunchAgents/com.example.plist").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn ground_that_appears_after_the_yes_is_a_new_question() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("u/Library/Application Support/Chrome/Cookies", "private");
    rig.dir("out");
    let params = rig.params(&["docs"], "out");
    let agreed = planned(&rig, TransferKind::Move, &params).await;
    assert!(agreed.cautions.is_empty());
    // `docs` becomes a link to the folder above a profile: not what the person agreed to move.
    std::fs::remove_dir_all(rig.root.join("docs")).expect("remove");
    symlink(rig.root.join("u/Library/Application Support"), rig.root.join("docs")).expect("a link");
    let (_, token, _) = refused(start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Move, &params).await);
    assert_eq!(token, "needsPerson");
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// A move that renames carries a folder whole, so what's inside is a question
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_renames_a_folder_holding_a_secret_needs_a_yes_and_a_copy_does_not() {
    let rig = rig();
    rig.make("proj/a.txt", "a");
    rig.make("proj/deploy/.env", "SECRET=1");
    rig.dir("out");
    let params = rig.params(&["proj"], "out");

    // A copy leaves the secret out by name, so there's nothing to ask.
    assert!(planned(&rig, TransferKind::Copy, &params).await.cautions.is_empty());

    // A move on one disk renames the folder whole: the engine's walk finds the secret.
    let moving = planned(&rig, TransferKind::Move, &params).await;
    assert_eq!(
        moving.cautions,
        [Caution::HoldsProtected {
            kinds: vec![WriteTargetRefusal::Credentials],
            path: rig.path("proj"),
            inside: Some(rig.path("proj/deploy/.env")),
            more: 0,
        }],
        "the item the person named, and what's inside it"
    );
    assert_eq!(
        moving.carried,
        [CarriedProtected::Holds {
            path: rig.path("proj/deploy/.env"),
            grounds: Grounds {
                private: true,
                ..Grounds::NONE
            },
        }]
    );

    // Nobody asked: refused, nothing moved.
    let (_, token, _) = refused(start_transfer(&rig.host, &agent_call(), TransferKind::Move, &params).await);
    assert_eq!(token, "needsPerson");
    assert!(rig.root.join("proj/deploy/.env").exists());
    assert!(!rig.started());

    // The person saw it and said yes: it moves whole.
    start_transfer(&rig.host, &agreed_call(moving), TransferKind::Move, &params)
        .await
        .expect("a yes covers it");
    rig.settled().await;
    assert!(rig.root.join("out/proj/deploy/.env").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_that_appears_after_the_yes_stops_the_rename_before_anything_moves() {
    let rig = rig();
    rig.make("proj/a.txt", "a");
    rig.dir("out");
    let params = rig.params(&["proj"], "out");
    let agreed = planned(&rig, TransferKind::Move, &params).await;
    assert!(agreed.cautions.is_empty() && agreed.carried.is_empty());

    // Something drops a secret in while the question was up: the yes never covered it.
    rig.make("proj/.env", "SECRET=1");
    start_transfer(&rig.host, &agreed_call(agreed), TransferKind::Move, &params)
        .await
        .expect("it starts; the engine walks after admission");
    rig.settled().await;

    let errors = rig.sink.errors.lock().expect("no poison");
    assert!(
        matches!(
            errors.first().map(|event| &event.error),
            Some(cmdr_operations::WriteOperationError::HoldsProtected { path }) if *path == rig.path("proj/.env")
        ),
        "{errors:?}"
    );
    assert!(rig.root.join("proj/.env").exists(), "nothing moved");
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_merging_into_a_repo_never_lands_its_hooks() {
    let rig = rig();
    rig.make("dl/app/main.rs", "fn main() {}");
    rig.make("dl/app/.git/hooks/post-checkout", "#!/bin/sh");
    rig.make("code/app/.git/HEAD", "ref: refs/heads/main");
    let params = rig.params(&["dl/app"], "code");

    // A copy: the top-level landing `code/app` holds nothing, so nothing to ask; the engine
    // judges each entry where it lands and leaves the hooks out.
    assert!(planned(&rig, TransferKind::Copy, &params).await.cautions.is_empty());
    start_transfer(&rig.host, &agent_call(), TransferKind::Copy, &params)
        .await
        .expect("it runs");
    let skipped = rig.settled().await.expect("a skip list");
    assert!(rig.root.join("code/app/main.rs").exists(), "the rest merged in");
    assert!(!rig.root.join("code/app/.git/hooks").exists(), "❌ no hook landed");
    assert!(
        skipped
            .items
            .iter()
            .any(|item| item.reason == SkipCause::Protected && item.path == rig.path("dl/app/.git/hooks")),
        "{skipped:?}"
    );

    // A move renames, so the walk finds the landing and it's a question.
    let moving = planned(&rig, TransferKind::Move, &params).await;
    assert_eq!(
        moving.cautions,
        [Caution::LandsInProtected {
            kinds: vec![WriteTargetRefusal::Autostart],
            path: rig.path("code/app"),
            inside: Some(rig.path("code/app/.git/hooks")),
            more: 0,
        }]
    );
    let (_, token, _) = refused(start_transfer(&rig.host, &agent_call(), TransferKind::Move, &params).await);
    assert_eq!(token, "needsPerson");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_leaves_its_place_is_judged_for_the_ground_under_it_too() {
    // What M9's trash and rename call: the name rules alone pass both of these.
    let rig = rig();
    rig.make("u/holdscmdr/app/journal.db", "history");
    rig.make("u/Library/Application Support/Chrome/Cookies", "private");
    let place = |rel: &str| Location {
        volume_id: root_volume_id(),
        path: rig.path(rel),
    };
    assert!(check_sources(&*rig.gate, &[place("u/holdscmdr")]).await.is_ok());
    assert!(matches!(
        check_leaving_sources(&*rig.gate, &[place("u/holdscmdr")]).await,
        Err(TransferRefusal::HoldsCmdrData { .. })
    ));
    let cautions = check_leaving_sources(&*rig.gate, &[place("u/Library/Application Support")])
        .await
        .expect("a caution, not a refusal");
    assert_eq!(
        cautions,
        [Caution::HoldsProtected {
            kinds: vec![WriteTargetRefusal::BrowserData],
            path: rig.path("u/Library/Application Support"),
            inside: None,
            more: 0,
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_volumes_root_is_no_item_to_transfer() {
    // It has no name to land under, so no landing could be judged: refused by its field.
    let rig = rig();
    rig.dir("out");
    let failure = plan_transfer(
        &rig.host,
        TransferKind::Copy,
        &json!({ "paths": ["/"], "destination": rig.path("out") }),
        &Default::default(),
    )
    .await
    .expect_err("refused");
    assert_eq!(failure.code, -32602, "{failure:?}");
    assert!(!rig.started());
}

// ============================================================================
// The pieces
// ============================================================================

#[test]
fn an_intent_that_undo_can_reverse_runs_requiring_it_and_a_policy_maps_to_its_answer() {
    assert_eq!(
        clash_answer::<TransferRefusal>(ConflictResolution::Skip).ok(),
        Some(ClashAnswer::Skip)
    );
    assert_eq!(
        clash_answer::<TransferRefusal>(ConflictResolution::Rename).ok(),
        Some(ClashAnswer::KeepBoth)
    );
    for forbidden in [ConflictResolution::Stop, ConflictResolution::Overwrite] {
        assert!(clash_answer::<TransferRefusal>(forbidden).is_err(), "{forbidden:?}");
    }
    let intent = |reversibility, carried: Vec<CarriedProtected>| WriteIntent {
        kind: PlannedWrite::Move,
        volume_id: root_volume_id(),
        sources: Vec::new(),
        destination: None,
        policy: ConflictResolution::Skip,
        reversibility,
        destination_identity: None,
        destination_is_new: false,
        expected_sources: None,
        cautions: Vec::new(),
        carried,
        leaves_behind: None,
        folders_merge: true,
        new_names: Vec::new(),
    };
    let answers = |verdict| answers_for(ClashAnswer::Skip, &intent(verdict, Vec::new()), true);
    assert!(answers(Reversibility::FullyRollbackable).requires_rollbackable);
    assert!(
        !answers(Reversibility::Unknown(
            cmdr_operations::ReversibilityUnknown::CheckFailed
        ))
        .requires_rollbackable
    );
    assert!(
        !answers(Reversibility::Not(
            cmdr_operation_log::types::NotRollbackableReason::DirectoryMerge
        ))
        .requires_rollbackable,
        "an op a person agreed to with a `not` verdict showing runs without the flag"
    );
    // A yes covers exactly what the question showed: each place a caution named, with its kinds,
    // and each entry the walk found; with nobody asked, nothing.
    let private = Grounds {
        private: true,
        ..Grounds::NONE
    };
    let mut asked = intent(
        Reversibility::FullyRollbackable,
        vec![CarriedProtected::Holds {
            path: "/a/proj/.env".into(),
            grounds: private,
        }],
    );
    asked.cautions = vec![
        Caution::HoldsProtected {
            kinds: vec![WriteTargetRefusal::Credentials],
            path: "/a/proj".into(),
            inside: Some("/a/proj/.env".into()),
            more: 0,
        },
        Caution::LandsInProtected {
            kinds: vec![WriteTargetRefusal::Autostart],
            path: "/home/test_user_1/Library".into(),
            inside: None,
            more: 0,
        },
    ];
    let agreed = answers_for(ClashAnswer::Skip, &asked, true).agreed;
    let at = |text: &str| AppPathBuf::parse(text, cmdr_fs::app_path::PathFlavor::Posix).expect("a path");
    assert_eq!(
        agreed.carried,
        [(at("/a/proj/.env"), private)],
        "the entry, never all of `proj`"
    );
    assert_eq!(
        agreed.landing,
        [(
            at("/home/test_user_1/Library"),
            Grounds {
                autostart: true,
                ..Grounds::NONE
            }
        )]
    );
    assert_eq!(
        answers_for(ClashAnswer::Skip, &asked, false).agreed,
        AgreedGround::nothing()
    );
}

#[test]
fn the_request_marks_its_paths_by_type_for_the_path_door() {
    use crate::path_fields::{PathField, PathUse, fields_of};
    let fields = fields_of::<TransferRequest>();
    assert!(fields.contains(&PathField {
        pointer: "/paths/*".into(),
        usage: PathUse::WriteSource
    }));
    assert!(fields.contains(&PathField {
        pointer: "/destination".into(),
        usage: PathUse::WriteTarget
    }));
    assert_eq!(fields.len(), 2);
}

#[test]
fn every_refusal_has_a_token_a_sentence_and_the_one_wire_shape() {
    for variant in TransferRefusal::every_variant() {
        let wire = wire(&variant);
        let token = wire["refusal"].as_str().expect("a token");
        assert!(token.chars().next().is_some_and(char::is_lowercase), "{token}");
        assert!(!variant.message().is_empty(), "{token}");
    }
    let tokens = crate::json::refusal_tokens();
    for token in [
        "protected",
        "sourceUnchecked",
        "destinationChanged",
        "writeProtected",
        "sourceUnavailable",
        "engineRefused",
    ] {
        assert!(tokens.contains(&token.to_string()), "{token} is listed");
    }
}
