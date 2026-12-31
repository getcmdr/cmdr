//! `rename`'s cells, through the tool's own door (decode, run, shape): the gate on what leaves
//! its place and on every name it lands under, the names an agent may choose, a taken name, chains
//! and swaps, `dryRun`, the journal and undo, and what a person agreed to being what runs. Real
//! folders under a temp dir, a real local engine, and the host's rules in miniature (`FsGate`: a
//! `.ssh` anywhere is credentials, `LaunchAgents` is autostart for a landing, `u/holdscmdr` is
//! Cmdr's own data). Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use cmdr_operations::WriteOperationError;
use cmdr_operations::host::OperationEventSink;
use cmdr_operations::testing::{CollectorEventSink, TestOperations};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::host::{ContentGate, leave_out_hook};
use crate::test_support::agent_call;
use crate::write::host_tests::{FsGate, local_fact, write_host_gated};
use crate::write::transfer::tests::{Rig, agreed_call, names_in, refused, rig, rig_with_journal};

const WAIT: Duration = Duration::from_secs(10);

/// The params of renames `(path, newName)`, the paths relative to the rig's root.
fn params(rig: &Rig, renames: &[(&str, &str)]) -> Value {
    json!({
        "renames": renames
            .iter()
            .map(|(path, new_name)| json!({ "path": rig.path(path), "newName": new_name }))
            .collect::<Vec<_>>(),
    })
}

async fn planned(rig: &Rig, params: &Value) -> WriteIntent {
    plan_of(&rig.host, params).await
}

async fn plan_of(host: &Host, params: &Value) -> WriteIntent {
    plan_rename(host, params, &CancellationToken::new())
        .await
        .expect("it plans")
        .expect("every item places")
}

fn read(rig: &Rig, rel: &str) -> String {
    std::fs::read_to_string(rig.root.join(rel)).expect("a file")
}

// ============================================================================
// An ordinary rename
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_item_is_renamed_in_place_and_the_answer_says_so() {
    let rig = rig();
    rig.make("docs/a.txt", "from a");
    let answer = rename_items(&rig.host, &agent_call(), &params(&rig, &[("docs/a.txt", "b.txt")]))
        .await
        .expect("it renames");

    assert_eq!(answer["renamed"], 1);
    assert_eq!(answer["from"], rig.path("docs/a.txt"));
    assert_eq!(answer["to"], rig.path("docs/b.txt"));
    assert!(answer["operationId"].is_string());
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert_eq!(names_in(&rig.root.join("docs")), ["b.txt"]);
    assert_eq!(read(&rig, "docs/b.txt"), "from a");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_is_renamed_whole() {
    let rig = rig();
    rig.make("docs/old/inner.txt", "inner");
    rename_items(&rig.host, &agent_call(), &params(&rig, &[("docs/old", "new")]))
        .await
        .expect("it renames");
    assert_eq!(read(&rig, "docs/new/inner.txt"), "inner");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_renames_run_as_one_operation_that_settles() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b");
    rig.make("other/c.txt", "c");
    let answer = rename_items(
        &rig.host,
        &agent_call(),
        &params(
            &rig,
            &[
                ("docs/a.txt", "x.txt"),
                ("docs/b.txt", "y.txt"),
                ("other/c.txt", "z.txt"),
            ],
        ),
    )
    .await
    .expect("it starts");

    assert_eq!(answer["started"], "rename");
    assert_eq!(answer["renames"], 3);
    assert_eq!(answer["swapsLeftOut"], 0);
    assert!(answer["operationId"].is_string());
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("docs")), ["x.txt", "y.txt"]);
    assert_eq!(names_in(&rig.root.join("other")), ["z.txt"]);
    assert_eq!(read(&rig, "docs/x.txt"), "a");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_and_a_chain_in_one_batch_land_where_they_say() {
    let rig = rig();
    rig.make("docs/a.txt", "was a");
    rig.make("docs/b.txt", "was b");
    rig.make("docs/c.txt", "was c");
    rig.make("docs/d.txt", "was d");
    // a and b trade names; c moves to a name d frees.
    rename_items(
        &rig.host,
        &agent_call(),
        &params(
            &rig,
            &[
                ("docs/a.txt", "b.txt"),
                ("docs/b.txt", "a.txt"),
                ("docs/c.txt", "d.txt"),
                ("docs/d.txt", "e.txt"),
            ],
        ),
    )
    .await
    .expect("it starts");
    rig.settled().await;
    assert_eq!(read(&rig, "docs/a.txt"), "was b");
    assert_eq!(read(&rig, "docs/b.txt"), "was a");
    assert_eq!(read(&rig, "docs/d.txt"), "was c");
    assert_eq!(read(&rig, "docs/e.txt"), "was d");
    assert!(!rig.root.join("docs/c.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_case_only_rename_changes_the_letters_and_keeps_the_file() {
    let rig = rig();
    rig.make("docs/readme.md", "words");
    let answer = rename_items(
        &rig.host,
        &agent_call(),
        &params(&rig, &[("docs/readme.md", "README.md")]),
    )
    .await
    .expect("it renames");
    assert_eq!(answer["renamed"], 1);
    assert_eq!(names_in(&rig.root.join("docs")), ["README.md"]);
    assert_eq!(read(&rig, "docs/README.md"), "words");
}

// ============================================================================
// A taken name, and names that clash
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_refuses_and_nothing_moves() {
    // One row, and a batch whose second row is the taken one: either way the whole call refuses.
    for renames in [
        vec![("docs/a.txt", "b.txt")],
        vec![("docs/a.txt", "fresh.txt"), ("docs/c.txt", "b.txt")],
    ] {
        let rig = rig();
        rig.make("docs/a.txt", "a");
        rig.make("docs/b.txt", "b");
        rig.make("docs/c.txt", "c");
        let (code, token, data) = refused(rename_items(&rig.host, &agent_call(), &params(&rig, &renames)).await);
        assert_eq!((code, token.as_str()), (-32602, "alreadyExists"), "{renames:?}");
        assert_eq!(data["name"], "b.txt");
        assert_eq!(
            names_in(&rig.root.join("docs")),
            ["a.txt", "b.txt", "c.txt"],
            "{renames:?}"
        );
        assert_eq!(read(&rig, "docs/b.txt"), "b");
    }
}

// Case-insensitive filesystems only: on Linux's case-sensitive ones `report.txt` is a free name.
#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_taken_under_another_case_refuses() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/Report.txt", "kept");
    let (_, token, _) =
        refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[("docs/a.txt", "report.txt")])).await);
    assert_eq!(token, "alreadyExists");
    assert_eq!(read(&rig, "docs/Report.txt"), "kept");
    assert!(rig.root.join("docs/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_renames_onto_one_name_refuse_and_nothing_moves() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b");
    let (_, token, _) = refused(
        rename_items(
            &rig.host,
            &agent_call(),
            &params(&rig, &[("docs/a.txt", "same.txt"), ("docs/b.txt", "SAME.txt")]),
        )
        .await,
    );
    assert_eq!(token, "alreadyExists");
    assert_eq!(names_in(&rig.root.join("docs")), ["a.txt", "b.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_name_and_the_same_item_twice_are_invalid_params() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    for renames in [
        vec![("docs/a.txt", "a.txt")],
        vec![("docs/a.txt", "x.txt"), ("docs/a.txt", "y.txt")],
    ] {
        let (code, token, data) = refused(rename_items(&rig.host, &agent_call(), &params(&rig, &renames)).await);
        assert_eq!((code, token.as_str()), (-32602, "invalidParams"), "{renames:?}");
        assert_eq!(data["field"], "renames");
    }
    assert_eq!(names_in(&rig.root.join("docs")), ["a.txt"]);
}

// ============================================================================
// The names an agent may choose
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_is_a_path_or_reads_as_another_name_refuses() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("home/.ssh");
    let escape = char::from_u32(0x10_FE80).expect("a byte escape").to_string();
    for (name, why) in [
        ("../a.txt", "separator"),
        ("sub/a.txt", "separator"),
        ("/etc/passwd", "separator"),
        ("a\\b", "separator"),
        ("..", "dotName"),
        (".", "dotName"),
        ("", "empty"),
        ("   ", "empty"),
        (" a.txt", "edgeWhitespace"),
        ("a\u{0}b", "control"),
        // A zero-width joiner hides inside `.ssh` for a lookup that ignores it.
        (".ss\u{200D}h", "invisible"),
        // A right-to-left override makes `gpj.exe` read as `exe.jpg`.
        ("invoice\u{202E}fdp.exe", "invisible"),
        (escape.as_str(), "escape"),
    ] {
        let (code, token, data) =
            refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[("docs/a.txt", name)])).await);
        assert_eq!((code, token.as_str()), (-32602, "nameNotPlain"), "{name:?}");
        assert_eq!(data["why"], why, "{name:?}");
    }
    assert_eq!(names_in(&rig.root.join("docs")), ["a.txt"]);
    assert!(names_in(&rig.root.join("home/.ssh")).is_empty());
    assert!(!rig.started());
}

// ============================================================================
// The gate: what leaves its place, and where a name lands
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_can_not_be_renamed_out_of_their_name() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    // The folder itself (a rename out of `.ssh` would put the keys under an ordinary name), and a file in it.
    for source in ["home/.ssh", "home/.ssh/id_rsa"] {
        let (code, token, data) =
            refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[(source, "ordinary")])).await);
        assert_eq!((code, token.as_str()), (-32602, "protected"), "{source}");
        assert_eq!(
            (data["side"].as_str(), data["kind"].as_str()),
            (Some("source"), Some("credentials"))
        );
        assert_eq!(data["path"], rig.path(source));
    }
    assert!(rig.root.join("home/.ssh/id_rsa").exists(), "the key stayed");
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_is_judged_where_it_lands_so_nothing_is_renamed_into_credentials() {
    let rig = rig();
    rig.make("home/notes", "plain");
    rig.make("home/.ssh/keep", "private");
    // The parent is `home`, so `.ssh` is a sibling name: the new path is `home/.ssh`, taken or not.
    let (code, token, data) =
        refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[("home/notes", ".ssh")])).await);
    assert_eq!((code, token.as_str()), (-32602, "writeProtected"));
    assert_eq!(data["kind"], "credentials");
    assert_eq!(data["path"], rig.path("home/.ssh"));
    assert_eq!(read(&rig, "home/notes"), "plain");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_name_in_a_place_programs_start_from_is_refused() {
    let rig = rig();
    rig.make("home/LaunchAgents/job.plist", "runs later");
    rig.make("home/plain-folder/x", "x");
    // A rename inside the autostart place changes what runs; a folder renamed into that name becomes it.
    for (source, new_name, landing) in [
        (
            "home/LaunchAgents/job.plist",
            "other.plist",
            "home/LaunchAgents/other.plist",
        ),
        ("home/plain-folder", "LaunchAgents", "home/LaunchAgents"),
    ] {
        let (code, token, data) =
            refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[(source, new_name)])).await);
        assert_eq!((code, token.as_str()), (-32602, "writeProtected"), "{source}");
        assert_eq!(data["kind"], "autostart");
        assert_eq!(data["path"], rig.path(landing));
    }
    assert!(rig.root.join("home/LaunchAgents/job.plist").exists());
    assert!(rig.root.join("home/plain-folder/x").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_credentials_is_a_way_to_them_and_refuses_as_a_source() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("docs");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs/innocent")).expect("a link");
    let (_, token, data) = refused(
        rename_items(
            &rig.host,
            &agent_call(),
            &params(&rig, &[("docs/innocent", "friendly")]),
        )
        .await,
    );
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("protected", Some("credentials"))
    );
    assert!(rig.root.join("docs/innocent").exists(), "the link stayed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cmdr_s_own_data_is_never_renamed_whoever_agrees() {
    let rig = rig();
    rig.make("u/holdscmdr/journal.db", "history");
    let intent_params = params(&rig, &[("u/holdscmdr", "elsewhere")]);
    let (_, token, _) = refused(rename_items(&rig.host, &agent_call(), &intent_params).await);
    assert_eq!(token, "holdsCmdrData");
    assert!(rig.root.join("u/holdscmdr/journal.db").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_protected_row_among_fine_ones_refuses_the_whole_call() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/id_rsa", "private");
    let (_, token, data) = refused(
        rename_items(
            &rig.host,
            &agent_call(),
            &params(&rig, &[("docs/a.txt", "fine.txt"), ("home/.ssh/id_rsa", "leaked")]),
        )
        .await,
    );
    assert_eq!(token, "protected");
    assert_eq!(data["path"], rig.path("home/.ssh/id_rsa"));
    assert_eq!(
        names_in(&rig.root.join("docs")),
        ["a.txt"],
        "the fine one didn't go either"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_nobody_can_vouch_for_fails_closed() {
    let rig = rig();
    rig.make("hung/a.txt", "a");
    let (_, token, _) =
        refused(rename_items(&rig.host, &agent_call(), &params(&rig, &[("hung/a.txt", "b.txt")])).await);
    assert_eq!(token, "sourceUnchecked");
    assert!(rig.root.join("hung/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_root_is_no_item() {
    let rig = rig();
    let (code, token, _) = refused(
        rename_items(
            &rig.host,
            &agent_call(),
            &json!({ "renames": [{ "path": "/", "newName": "root2" }] }),
        )
        .await,
    );
    assert_eq!((code, token.as_str()), (-32602, "invalidParams"));
}

// ============================================================================
// dryRun
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_answers_the_plan_and_renames_nothing() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("docs/readme.md", "r");
    let mut call = params(&rig, &[("docs/a.txt", "b.txt"), ("docs/readme.md", "README.md")]);
    call["dryRun"] = json!(true);
    let answer = rename_items(&rig.host, &agent_call(), &call).await.expect("a plan");

    assert_eq!(answer["dryRun"], true);
    assert_eq!(
        answer["wouldRename"],
        json!([
            { "path": rig.path("docs/a.txt"), "newName": "b.txt", "caseOnly": false },
            { "path": rig.path("docs/readme.md"), "newName": "README.md", "caseOnly": true },
        ])
    );
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer.get("operationId").is_none());
    assert_eq!(names_in(&rig.root.join("docs")), ["a.txt", "readme.md"]);
    assert!(!rig.started());
    assert!(rig._engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_still_refuses_what_the_real_call_refuses() {
    let rig = rig();
    rig.make("home/notes", "plain");
    rig.make("home/.ssh/id_rsa", "private");
    for renames in [
        vec![("home/.ssh/id_rsa", "x")],
        vec![("home/notes", ".ssh")],
        vec![("home/notes", "../x")],
    ] {
        let mut call = params(&rig, &renames);
        call["dryRun"] = json!(true);
        assert_eq!(
            refused(rename_items(&rig.host, &agent_call(), &call).await).0,
            -32602,
            "{renames:?}"
        );
    }
}

// ============================================================================
// The journal and undo
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_journals_for_the_caller_and_undo_puts_the_name_back() {
    for (initiator, batch) in [(Initiator::Agent, false), (Initiator::AiClient, true)] {
        let (rig, log) = rig_with_journal("rename-compress");
        rig.make("docs/a.txt", "from a");
        rig.make("docs/b.txt", "from b");
        let renames: Vec<(&str, &str)> = if batch {
            vec![("docs/a.txt", "x.txt"), ("docs/b.txt", "y.txt")]
        } else {
            vec![("docs/a.txt", "x.txt")]
        };
        let call = CallCtx {
            initiator,
            ..agent_call()
        };
        let answer = rename_items(&rig.host, &call, &params(&rig, &renames))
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
        assert_eq!(row.kind, OpKind::Rename);
        assert_eq!(
            row.initiator, initiator,
            "the journal credits the caller, never the person"
        );
        assert_eq!(row.rollback_state, RollbackState::Rollbackable);
        assert!(rig.root.join("docs/x.txt").exists());

        log.writer().flush_blocking().expect("the journal drains");
        let report = rig
            ._engine
            .undo_operations(
                &[OperationId::from_wire(&id)],
                Initiator::Agent,
                rig.sink.clone() as Arc<dyn OperationEventSink>,
            )
            .await;
        assert_eq!(report.skipped, 0, "batch={batch}");
        assert_eq!(
            read(&rig, "docs/a.txt"),
            "from a",
            "batch={batch}: undo restored the name"
        );
        assert!(!rig.root.join("docs/x.txt").exists());
    }
}

// ============================================================================
// What a person agreed to is what runs
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_carries_the_new_names_and_the_start_runs_exactly_them() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    let asked = params(&rig, &[("docs/a.txt", "agreed.txt")]);
    let intent = planned(&rig, &asked).await;
    assert_eq!(intent.new_names, ["agreed.txt"]);
    assert!(matches!(intent.kind, PlannedWrite::Rename { forced: false }));
    assert!(intent.expected_sources.is_some() && intent.destination.is_none());

    // The request changes its mind after the yes: the start runs what was shown.
    let swapped = params(&rig, &[("docs/a.txt", "sneaky.txt")]);
    rename_items(&rig.host, &agreed_call(intent), &swapped)
        .await
        .expect("it renames");
    assert_eq!(names_in(&rig.root.join("docs")), ["agreed.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_changed_after_the_yes_is_not_renamed() {
    let rig = rig();
    rig.make("docs/a.txt", "what the person saw");
    let call = params(&rig, &[("docs/a.txt", "b.txt")]);
    let intent = planned(&rig, &call).await;
    // Replaced after the question: a new file at the same path.
    std::fs::remove_file(rig.root.join("docs/a.txt")).expect("remove");
    rig.make("docs/a.txt", "something else entirely");
    let (_, token, data) = refused(rename_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(token, "sourceChanged");
    assert_eq!(data["path"], rig.path("docs/a.txt"));
    assert!(rig.root.join("docs/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_swapped_for_a_link_to_credentials_after_the_yes_refuses() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/a.txt", "private");
    let call = params(&rig, &[("docs/a.txt", "b.txt")]);
    let intent = planned(&rig, &call).await;
    // `docs` becomes a link to the keys while the question was up.
    std::fs::rename(rig.root.join("docs"), rig.root.join("docs-real")).expect("move");
    symlink(rig.root.join("home/.ssh"), rig.root.join("docs")).expect("a link");
    let (_, token, data) = refused(rename_items(&rig.host, &agreed_call(intent), &call).await);
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("protected", Some("credentials"))
    );
    assert!(rig.root.join("home/.ssh/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agreed_intent_for_another_kind_of_write_is_the_hosts_break() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut intent = planned(&rig, &params(&rig, &[("docs/a.txt", "b.txt")])).await;
    intent.kind = PlannedWrite::Copy;
    let failure = rename_items(
        &rig.host,
        &agreed_call(intent),
        &params(&rig, &[("docs/a.txt", "b.txt")]),
    )
    .await
    .expect_err("a break");
    assert_eq!(failure.code, -32603);
    assert!(rig.root.join("docs/a.txt").exists());
}

// ============================================================================
// A folder's contents land under its new name too
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_renamed_to_complete_an_anchored_rule_needs_a_yes_and_runs_on_one() {
    // `Lib2` holds a launch agent; as `Library` it would plant it where the system runs it. The
    // new path alone passes every name rule: the rule is anchored ABOVE it.
    let rig = rig();
    rig.make("home/Lib2/LaunchAgents/job.plist", "runs later");
    let call = params(&rig, &[("home/Lib2", "Library")]);

    let (code, token, data) = refused(rename_items(&rig.host, &agent_call(), &call).await);
    assert_eq!((code, token.as_str()), (-32602, "needsPerson"), "direct mode refuses");
    assert_eq!(data["cautions"][0]["why"], "landsInProtected");
    assert_eq!(data["cautions"][0]["path"], rig.path("home/Library"));
    assert!(
        rig.root.join("home/Lib2/LaunchAgents/job.plist").exists(),
        "nothing moved"
    );

    // A dry run shows the same caution and renames nothing.
    let mut dry = call.clone();
    dry["dryRun"] = json!(true);
    let answer = rename_items(&rig.host, &agent_call(), &dry).await.expect("a plan");
    assert_eq!(answer["cautions"][0]["why"], "landsInProtected");

    // The person's yes to exactly that runs it.
    let intent = planned(&rig, &call).await;
    assert_eq!(intent.cautions.len(), 1);
    rename_items(&rig.host, &agreed_call(intent), &call)
        .await
        .expect("a yes covers it");
    assert!(rig.root.join("home/Library/LaunchAgents/job.plist").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_folder_rename_asks_nobody() {
    let rig = rig();
    rig.make("home/old/inner.txt", "inner");
    rename_items(&rig.host, &agent_call(), &params(&rig, &[("home/old", "new")]))
        .await
        .expect("no anchored rule is completed");
    assert!(rig.root.join("home/new/inner.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cmdr_s_own_data_is_refused_even_with_a_yes() {
    let rig = rig();
    rig.make("u/holdscmdr/journal.db", "history");
    rig.make("docs/a.txt", "a");
    // Planned from an item that CAN be asked about, then pointed at the data dir: the start gates again.
    let mut intent = planned(&rig, &params(&rig, &[("docs/a.txt", "b.txt")])).await;
    intent.sources[0].path = rig.path("u/holdscmdr");
    let (_, token, _) = refused(
        rename_items(
            &rig.host,
            &agreed_call(intent),
            &params(&rig, &[("docs/a.txt", "b.txt")]),
        )
        .await,
    );
    assert_eq!(token, "holdsCmdrData");
    assert!(rig.root.join("u/holdscmdr/journal.db").exists());
}

// ============================================================================
// A batch that runs as a move (a volume whose renames copy, like S3)
// ============================================================================

/// A bucket of `folders` and `files` whose renames copy, behind the agent tools with a gate that
/// protects what the app's does, and the sink its operations report to.
async fn bucket_rig(
    folders: &[&str],
    files: &[&str],
) -> (Host, Arc<InMemoryVolume>, Arc<CollectorEventSink>, TestOperations) {
    let sink = Arc::new(CollectorEventSink::new());
    let factory_sink = sink.clone();
    let gate = Arc::new(FsGate::default());
    let hook = leave_out_hook(gate.clone() as Arc<dyn ContentGate>);
    let engine = TestOperations::with(|builder| {
        builder
            .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            .protected_entries(hook)
    });
    let bucket = Arc::new(
        InMemoryVolume::new("bucket")
            .with_whole_publish()
            .with_renames_by_copy()
            .with_space_info(10_000_000, 10_000_000),
    );
    for folder in folders {
        bucket.create_directory(&at(folder)).await.expect("seed");
    }
    for file in files {
        bucket.create_file(&at(file), b"x").await.expect("seed");
    }
    engine
        .volumes()
        .register(&test_volume_id("bucket"), Arc::clone(&bucket) as Arc<dyn Volume>);
    let host = write_host_gated(
        &engine,
        vec![local_fact("bucket", "/", true)],
        None,
        Some(gate as Arc<dyn ContentGate>),
    );
    (host, bucket, sink, engine)
}

fn at(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("canonical").to_owned()
}

async fn settled(sink: &CollectorEventSink) {
    wait_until_async(WAIT, "the renames to settle", || {
        !sink.settled.lock().expect("no poison").is_empty()
    })
    .await;
}

/// One such rename isn't over when the call answers, so it says it started and names the operation
/// that runs. It used to say `renamed`, with the id of an operation that never was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_rename_that_runs_as_a_move_answers_with_the_operation_that_runs() {
    let (host, bucket, sink, _engine) = bucket_rig(&["/docs", "/docs/old"], &["/docs/old/a.txt"]).await;
    let answer = rename_items(
        &host,
        &agent_call(),
        &json!({ "volumeId": "bucket", "renames": [{ "path": "/docs/old", "newName": "new" }] }),
    )
    .await
    .expect("it starts");
    assert_eq!((&answer["started"], &answer["renames"]), (&json!("rename"), &json!(1)));
    settled(&sink).await;
    assert_eq!(
        answer["operationId"],
        sink.settled.lock().expect("no poison")[0].operation_id
    );
    assert!(bucket.exists(&at("/docs/new/a.txt")).await);
    assert!(!bucket.exists(&at("/docs/old")).await);
}

/// A name taken since the person said yes refuses right away, before the move starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_rename_that_runs_as_a_move_refuses_a_name_taken_since_the_yes() {
    let (host, bucket, _sink, _engine) = bucket_rig(&["/docs", "/docs/old"], &["/docs/old/a.txt"]).await;
    let call = json!({ "volumeId": "bucket", "renames": [{ "path": "/docs/old", "newName": "new" }] });
    let intent = plan_of(&host, &call).await;
    bucket
        .create_directory(&at("/docs/new"))
        .await
        .expect("somebody's folder");

    let (_, token, _) = refused(rename_items(&host, &agreed_call(intent), &call).await);

    assert_eq!(token, "alreadyExists");
    assert!(bucket.exists(&at("/docs/old/a.txt")).await);
    assert!(!bucket.exists(&at("/docs/new/a.txt")).await);
}

/// Renames that run as a move answer for the agent, and never split a folder: one holding
/// credentials refuses the whole call before anything moves, as an agent's move that renames does
/// (`carried_protected.rs`). A copy could only leave the credentials behind under the old name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renames_that_run_as_a_move_refuse_a_folder_holding_credentials() {
    let folder = json!({ "path": "/docs/old", "newName": "new" });
    let note = json!({ "path": "/docs/note.txt", "newName": "memo.txt" });
    for renames in [json!([folder]), json!([note, folder])] {
        let files = ["/docs/old/a.txt", "/docs/old/.ssh/id_rsa", "/docs/note.txt"];
        let (host, bucket, sink, _engine) = bucket_rig(&["/docs", "/docs/old", "/docs/old/.ssh"], &files).await;

        let answer = rename_items(
            &host,
            &agent_call(),
            &json!({ "volumeId": "bucket", "renames": renames }),
        )
        .await
        .expect("it starts");
        assert_eq!(answer["started"], "rename");
        settled(&sink).await;

        for kept in files {
            assert!(bucket.exists(&at(kept)).await, "{kept} is still there after {renames}");
        }
        for landed in ["/docs/new", "/docs/memo.txt"] {
            assert!(!bucket.exists(&at(landed)).await, "{renames}: no {landed}");
        }
        let errors = sink.errors.lock().expect("no poison");
        assert!(
            matches!(&errors[0].error, WriteOperationError::HoldsProtected { path } if path == "/docs/old/.ssh"),
            "{renames}: {errors:?}"
        );
    }
}

/// The new name is what the walk judges a landing by: `Lib2` renamed to `Library` plants the
/// launch agent inside it. Asked before the start too, so it takes a person's yes to exactly
/// that place, and then it lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_what_a_folder_lands_in_under_its_new_name_carries_the_rename() {
    let files = ["/home/Lib2/LaunchAgents/job.plist"];
    let (host, bucket, sink, _engine) = bucket_rig(&["/home", "/home/Lib2", "/home/Lib2/LaunchAgents"], &files).await;
    let call = json!({ "volumeId": "bucket", "renames": [{ "path": "/home/Lib2", "newName": "Library" }] });
    let intent = plan_of(&host, &call).await;
    assert_eq!(intent.cautions.len(), 1);

    rename_items(&host, &agreed_call(intent), &call)
        .await
        .expect("a yes covers it");
    settled(&sink).await;

    assert!(sink.errors.lock().expect("no poison").is_empty());
    assert!(bucket.exists(&at("/home/Library/LaunchAgents/job.plist")).await);
    assert!(!bucket.exists(&at("/home/Lib2")).await);
}

/// Two repositories trading names down a chain keep their own hooks: `b`'s left before `a`'s
/// landed there, so nothing merged into hooks that were in use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chain_of_repositories_that_runs_as_a_move_takes_their_hooks_along() {
    let (host, bucket, sink, _engine) = bucket_rig(
        &[
            "/d",
            "/d/a",
            "/d/a/.git",
            "/d/a/.git/hooks",
            "/d/b",
            "/d/b/.git",
            "/d/b/.git/hooks",
        ],
        &["/d/a/.git/hooks/from-a", "/d/b/.git/hooks/from-b"],
    )
    .await;
    rename_items(
        &host,
        &agent_call(),
        &json!({
            "volumeId": "bucket",
            "renames": [{ "path": "/d/a", "newName": "b" }, { "path": "/d/b", "newName": "c" }],
        }),
    )
    .await
    .expect("it starts");
    settled(&sink).await;

    assert!(sink.errors.lock().expect("no poison").is_empty());
    for landed in ["/d/b/.git/hooks/from-a", "/d/c/.git/hooks/from-b"] {
        assert!(bucket.exists(&at(landed)).await, "{landed}");
    }
    for gone in ["/d/a", "/d/b/.git/hooks/from-b"] {
        assert!(!bucket.exists(&at(gone)).await, "{gone}");
    }
}
