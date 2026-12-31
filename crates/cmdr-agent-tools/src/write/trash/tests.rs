//! `trash`'s cells, through the tool's own door (decode, run, shape). The gate over sources
//! that leave their place is the transfer layer's (`gate::check_leaving_sources`), the engine's
//! walk for what a folder carries is `cmdr-operations`' (`agent_trash_tests.rs`); these pin that
//! the TOOL runs every trash through them (never around), refuses a place with no Trash before
//! anything starts, and what it adds: the answer's shape, `dryRun`, and the journal. A cell that
//! really trashes is macOS only, holds a `TrashCleanup` over what it trashes, and lives beside the
//! real Trash, so none is left behind. Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operations::testing::TestOperations;
use serde_json::{Value, json};

use super::*;
use crate::host::ContentGate;
use crate::test_support::agent_call;
use crate::write::host_tests::{FsGate, local_fact, write_host_gated};
use crate::write::transfer::tests::{Rig, refused, rig};

/// The params of a trash of `paths` under the rig's folder.
fn params(rig: &Rig, paths: &[&str]) -> Value {
    json!({ "paths": paths.iter().map(|rel| rig.path(rel)).collect::<Vec<_>>() })
}

// ============================================================================
// A place with no Trash refuses before anything starts
// ============================================================================

/// A host with the boot disk and an in-memory volume `mem` (no Trash, like a share or a phone).
async fn host_with_a_remote() -> (Host, TestOperations, Arc<InMemoryVolume>) {
    let engine = TestOperations::new();
    engine.register_local_root();
    let mem = Arc::new(InMemoryVolume::new("mem"));
    mem.create_directory(AppPath::from_normalized("/stuff").expect("canonical"))
        .await
        .expect("seed");
    mem.create_file(AppPath::from_normalized("/stuff/a.txt").expect("canonical"), b"a")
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
    (host, engine, mem)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_place_with_no_trash_refuses_no_trash_here_and_nothing_is_deleted() {
    let (host, engine, mem) = host_with_a_remote().await;
    for dry_run in [false, true] {
        let params = json!({ "paths": ["/stuff/a.txt"], "volumeId": "mem", "dryRun": dry_run });
        let (code, token, data) = refused(trash_items(&host, &agent_call(), &params).await);
        assert_eq!((code, token.as_str()), (-32602, "noTrashHere"), "dryRun {dry_run}");
        assert_eq!(data["path"], "/stuff/a.txt");
    }
    assert!(engine.list_operations().is_empty(), "no operation, so no delete");
    assert!(
        mem.exists(AppPath::from_normalized("/stuff/a.txt").expect("canonical"))
            .await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ask_plan_refuses_a_place_with_no_trash_before_anyone_is_asked() {
    let (host, _engine, _mem) = host_with_a_remote().await;
    let params = json!({ "paths": ["/stuff/a.txt"], "volumeId": "mem" });
    let failure = plan_trash(&host, &params, &Default::default())
        .await
        .expect_err("refused before any question");
    assert_eq!(failure.data.expect("data")["refusal"], "noTrashHere");
}

// ============================================================================
// The security cells: every trash goes through the gate for sources that leave
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_source_is_refused_and_stays_where_it_is() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    rig.make("docs/a.txt", "a");
    for sources in [
        vec!["home/.ssh"],
        vec!["home/.ssh/id_rsa"],
        vec!["docs/a.txt", "home/.ssh/id_rsa"],
    ] {
        let (code, token, data) = refused(trash_items(&rig.host, &agent_call(), &params(&rig, &sources)).await);
        assert_eq!(
            (code, token.as_str(), data["kind"].as_str()),
            (-32602, "protected", Some("credentials"))
        );
    }
    assert!(rig.root.join("home/.ssh/id_rsa").exists() && rig.root.join("docs/a.txt").exists());
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_holding_cmdrs_own_data_is_never_trashed_whoever_agrees() {
    // `u/holdscmdr` stands for the real data dir in the miniature gate: the journal lives there,
    // and trashing it would destroy rollback history.
    let rig = rig();
    rig.make("u/holdscmdr/journal.db", "history");
    let (_, token, _) = refused(trash_items(&rig.host, &agent_call(), &params(&rig, &["u/holdscmdr"])).await);
    assert_eq!(token, "holdsCmdrData");
    let failure = plan_trash(&rig.host, &params(&rig, &["u/holdscmdr"]), &Default::default())
        .await
        .expect_err("not even a question: nobody can say yes to this");
    assert_eq!(failure.data.expect("data")["refusal"], "holdsCmdrData");
    assert!(rig.root.join("u/holdscmdr/journal.db").exists() && !rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_holding_a_secret_needs_a_yes_and_with_nobody_to_ask_stays() {
    let rig = rig();
    rig.make("proj/a.txt", "mine");
    rig.make("proj/deploy/.env", "TOKEN=1");
    let (_, token, data) = refused(trash_items(&rig.host, &agent_call(), &params(&rig, &["proj"])).await);
    assert_eq!(token, "needsPerson");
    let cautions = data["cautions"].as_array().expect("cautions");
    assert_eq!(cautions.len(), 1, "{data}");
    assert_eq!(cautions[0]["why"], "holdsProtected");
    assert!(
        cautions[0]["inside"]
            .as_str()
            .expect("the entry")
            .ends_with("proj/deploy/.env"),
        "{data}"
    );
    assert!(rig.root.join("proj/deploy/.env").exists() && !rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_says_what_a_person_would_be_asked_and_starts_nothing() {
    let rig = rig();
    rig.make("proj/.env", "TOKEN=1");
    rig.make("docs/a.txt", "a");
    let mut params = params(&rig, &["proj", "docs/a.txt"]);
    params["dryRun"] = json!(true);

    let dry = trash_items(&rig.host, &agent_call(), &params).await.expect("a plan");

    assert_eq!(dry["dryRun"], true);
    assert_eq!(
        dry["wouldTrash"],
        json!([
            { "path": rig.path("proj"), "name": "proj" },
            { "path": rig.path("docs/a.txt"), "name": "a.txt" },
        ])
    );
    assert_eq!(dry["cautions"].as_array().map(Vec::len), Some(1), "{dry}");
    assert!(dry.get("operationId").is_none() && dry.get("started").is_none());
    assert!(rig.root.join("proj/.env").exists() && rig.root.join("docs/a.txt").exists());
    assert!(!rig.started(), "no operation ran");
    assert!(rig._engine.list_operations().is_empty(), "no operation in the queue");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_still_refuses_what_the_real_call_refuses() {
    let rig = rig();
    rig.make("home/.ssh/id_rsa", "private");
    let mut params = params(&rig, &["home/.ssh/id_rsa"]);
    params["dryRun"] = json!(true);
    let (code, token, _) = refused(trash_items(&rig.host, &agent_call(), &params).await);
    assert_eq!((code, token.as_str()), (-32602, "protected"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_isnt_there_refuses_instead_of_starting_a_trash_of_nothing() {
    let rig = rig();
    let (_, token, data) = refused(trash_items(&rig.host, &agent_call(), &params(&rig, &["gone.txt"])).await);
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
    // No destination, no policy, and certainly no way to delete for good.
    for field in ["destination", "onConflict", "permanent"] {
        let mut params = params(&rig, &["docs/a.txt"]);
        params[field] = json!("x");
        let (code, token, data) = refused(trash_items(&rig.host, &agent_call(), &params).await);
        assert_eq!(
            (code, token.as_str(), data["field"].as_str()),
            (-32602, "invalidParams", Some(field))
        );
    }
    assert!(!rig.started() && rig.root.join("docs/a.txt").exists());
}

#[test]
fn the_schema_is_flat_closed_and_names_every_field() {
    let schema = crate::schemas::trash_items();
    let properties = schema["properties"].as_object().expect("properties");
    assert_eq!(properties.len(), 3, "{schema}");
    for field in ["paths", "volumeId", "dryRun"] {
        assert!(properties.contains_key(field), "{field}");
    }
    assert_eq!(schema["required"], json!(["paths"]));
    assert_eq!(schema["additionalProperties"], json!(false));
}

// ============================================================================
// What really goes to the Trash (macOS: the cell takes it back out of the user's Trash)
// ============================================================================

#[cfg(target_os = "macos")]
mod real_trash {
    use cmdr_operation_log::types::{Initiator, OpKind, RollbackState};
    use cmdr_operations::testing::TrashCleanup;

    use super::*;
    use crate::write::transfer::tests::{agreed_call, done_row, rig_with_journal, roll_back};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ordinary_trash_lands_in_the_trash_is_journaled_and_undo_puts_it_back() {
        for initiator in [Initiator::Agent, Initiator::AiClient] {
            let (rig, log) = rig_with_journal("trash-items-credit");
            rig.make("docs/a.txt", "from a");
            rig.make("docs/sub/b.txt", "from b");
            let _cleanup = TrashCleanup::of(&[rig.root.join("docs/a.txt"), rig.root.join("docs/sub")]);
            let call = CallCtx {
                initiator,
                ..agent_call()
            };

            let answer = trash_items(&rig.host, &call, &params(&rig, &["docs/a.txt", "docs/sub"]))
                .await
                .expect("it starts");

            assert_eq!(answer["started"], "trash");
            assert_eq!(answer["sources"], 2);
            assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
            let id = answer["operationId"].as_str().expect("an id").to_string();
            let row = done_row(&log, &id).await;
            assert_eq!(row.kind, OpKind::Trash);
            assert_eq!(
                row.initiator, initiator,
                "the journal credits the caller, never the person"
            );
            assert_eq!(row.rollback_state, RollbackState::Rollbackable);
            assert!(!rig.root.join("docs/a.txt").exists() && !rig.root.join("docs/sub").exists());

            let report = roll_back(&rig, &id).await;
            assert!(report.restored > 0, "{report:?}");
            assert!(rig.root.join("docs/a.txt").exists(), "undo took it out of the Trash");
            assert!(rig.root.join("docs/sub/b.txt").exists());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_folder_with_a_secret_goes_whole_only_with_a_yes_to_what_was_shown() {
        let rig = rig();
        rig.make("proj/a.txt", "mine");
        rig.make("proj/.env", "TOKEN=1");
        rig.make("docs/b.txt", "b, which nobody agreed to");
        let _cleanup = TrashCleanup::of(&[rig.root.join("proj"), rig.root.join("docs/b.txt")]);
        let shown = plan_trash(&rig.host, &params(&rig, &["proj"]), &Default::default())
            .await
            .expect("it plans")
            .expect("every path places");

        // The call that arrives names another item too; what was shown is what runs.
        trash_items(&rig.host, &agreed_call(shown), &params(&rig, &["proj", "docs/b.txt"]))
            .await
            .expect("it starts");
        rig.settled().await;
        assert!(!rig.root.join("proj").exists(), "the yes carried the folder whole");
        assert!(
            rig.root.join("docs/b.txt").exists(),
            "b.txt was never shown, so it stays"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_place_nothing_can_resolve_is_unchecked_never_a_place_with_no_trash() {
    // A volume the host lists but the engine doesn't know (it dropped between placing and asking):
    // the person must hear "couldn't tell, retry", never "no Trash, delete it yourself".
    let engine = TestOperations::new();
    engine.register_local_root();
    let host = write_host_gated(
        &engine,
        vec![local_fact("root", "/", true), local_fact("ghost", "/", true)],
        None,
        Some(Arc::new(FsGate::default()) as Arc<dyn ContentGate>),
    );
    let params = json!({ "paths": ["/stuff/a.txt"], "volumeId": "ghost" });
    let (_, token, data) = refused(trash_items(&host, &agent_call(), &params).await);
    assert_eq!(token, "sourceUnchecked", "{data}");
}
