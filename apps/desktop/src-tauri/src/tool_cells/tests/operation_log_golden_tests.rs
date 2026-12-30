//! Golden results for `operations_list` and `operations_get`, through the dispatch on a mock app.
//!
//! Each cell pins the WHOLE answer (the result, or the refusal's code, message, and data), so a
//! handler that moves (into `cmdr-agent-tools`, #1993) has to give the same bytes. Answers compare as their
//! serialized text, so key order counts too (the app builds serde_json with `preserve_order`; a
//! row's `devSummary` leads because renaming `opId` swap-removes it into that slot). The tools-list
//! fixture pins only schemas; these pin results.
//!
//! Every cell points `CMDR_DATA_DIR` at a scratch folder of its own (nextest runs each test in
//! its own process, so the env var is the cell's alone) and seeds the journal there through the
//! log's own store and writer, the way the engine writes it.

use cmdr_fs::volume::root_volume_id;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::test_support::TestDir;
use cmdr_operation_log::store::{OperationLogStore, operation_log_db_path};
use cmdr_operation_log::types::{
    EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, OperationId, RollbackState,
    RowRole, SearchCoverage,
};
use cmdr_operation_log::writer::{FinalizeOperation, JournalItem, OpenOperation, OperationLogWriter};
use cmdr_tools::testing::{Caller, ToolCtx, ToolResult};

/// Points the app's data dir at a scratch folder of this cell's own, and returns it. Bind it for
/// the whole cell: dropping it deletes the folder.
#[must_use = "dropping the TestDir deletes the data dir"]
fn isolated_data_dir() -> TestDir {
    let dir = TestDir::new("operation-log-golden");
    // SAFETY: `set_var` is unsound only under concurrent env access. nextest runs each test in its
    // own process, and this runs first in the cell, before anything reads the environment.
    unsafe {
        std::env::set_var("CMDR_DATA_DIR", dir.as_ref());
    }
    dir
}

/// One operation for [`seed`]: its id, kind, starter, start time, item names, and how it ended.
struct Op {
    id: &'static str,
    kind: OpKind,
    initiator: Initiator,
    started_at: i64,
    items: &'static [&'static str],
    rollback: (RollbackState, Option<NotRollbackableReason>),
}

/// 2026-06-20 14:03:00 UTC in Unix seconds, the journal's clock. A real date, so a seconds and
/// milliseconds mix-up lands in another year (#2259).
const FIRST_START: i64 = 1_781_964_180;

/// Three finished operations: an agent's copy, a person's trash, and an outside client's move of
/// three items, started ten minutes apart.
const OPS: &[Op] = &[
    Op {
        id: "op-golden-copy",
        kind: OpKind::Copy,
        initiator: Initiator::Agent,
        started_at: FIRST_START,
        items: &["report.pdf"],
        rollback: (RollbackState::Rollbackable, None),
    },
    Op {
        id: "op-golden-trash",
        kind: OpKind::Trash,
        initiator: Initiator::User,
        started_at: FIRST_START + 600,
        items: &["photo.jpg"],
        rollback: (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::PermanentDelete),
        ),
    },
    Op {
        id: "op-golden-move",
        kind: OpKind::Move,
        initiator: Initiator::AiClient,
        started_at: FIRST_START + 1_200,
        items: &["notes.txt", "notes-old.txt", "budget.ods"],
        rollback: (RollbackState::Rollbackable, None),
    },
];

/// Writes [`OPS`] into the journal under `data_dir`, as the engine would.
fn seed(data_dir: &TestDir) {
    seed_with(data_dir, OPS, |op| {
        op.items.iter().map(|name| (*name).to_string()).collect()
    });
}

/// Writes `ops` into the journal under `data_dir`, each with the item names `names_of` gives it.
fn seed_with(data_dir: &TestDir, ops: &[Op], names_of: impl Fn(&Op) -> Vec<String>) {
    let db = operation_log_db_path(data_dir.as_ref());
    OperationLogStore::open(&db, &|_| None).expect("the store opens");
    let writer = OperationLogWriter::spawn(&db).expect("the writer starts");
    for op in ops {
        let names = names_of(op);
        let id = OperationId::from_wire(op.id);
        writer
            .open_operation(OpenOperation {
                op_id: id.clone(),
                kind: op.kind,
                archive_subkind: None,
                initiator: op.initiator,
                source_volume_id: Some(root_volume_id()),
                dest_volume_id: Some(root_volume_id()),
                item_count: names.len() as u64,
                started_at: op.started_at,
                rolls_back_op_id: None,
                execution_status: ExecutionStatus::Running,
            })
            .expect("open");
        let items = names
            .iter()
            .enumerate()
            .map(|(seq, name)| JournalItem {
                seq: seq as i64,
                entry_type: EntryType::File,
                row_role: RowRole::RollbackUnit,
                source_volume_id: root_volume_id(),
                source_dir: "/test_user_1/from".to_string(),
                source_name: name.clone(),
                dest_volume_id: Some(root_volume_id()),
                dest_dir: Some("/test_user_1/to".to_string()),
                dest_name: Some(name.clone()),
                size: Some(10),
                mtime: None,
                outcome: ItemOutcome::Done,
                overwrote: false,
                dest_identity: None,
                tags: None,
                attributes: None,
                source_mtime: None,
            })
            .collect();
        writer.record_items(&id, items).expect("record");
        writer
            .finalize_operation(FinalizeOperation {
                op_id: id,
                execution_status: ExecutionStatus::Done,
                rollback_state: op.rollback.0,
                not_rollbackable_reason: op.rollback.1,
                archive_subkind: None,
                search_coverage: SearchCoverage::Full,
                search_coverage_reason: None,
                ended_at: op.started_at + 10,
                item_count: None,
                items_done: names.len() as u64,
                items_skipped: None,
                bytes_total: 10 * names.len() as u64,
                dev_summary: None,
                not_transferred: None,
            })
            .expect("finalize");
    }
    writer.flush_blocking().expect("flush");
    writer.shutdown();
}

/// One call through `execute_tool`, as an outside client (both tools are `Read`).
async fn call(name: &str, params: Value) -> String {
    let app = tauri::test::mock_app();
    let ctx = ToolCtx::for_test(Caller::External { direct: false }, CancellationToken::new());
    shape(cmdr_tools::testing::execute_tool(app.handle(), &ctx, name, &params).await).to_string()
}

/// The whole answer as one comparable value.
fn shape(result: ToolResult) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "code": error.code, "message": error.message, "data": error.data }),
    }
}

/// A refusal as the whole answer's text, so key order counts: `refusal` first, then its fields.
fn refused(message: &str, data: Value) -> String {
    json!({ "code": cmdr_tools::testing::error_codes::INVALID_PARAMS, "message": message, "data": data }).to_string()
}

/// A journaled operation's row as both tools answer it, for an op in [`OPS`].
fn row(id: &str) -> Value {
    let op = OPS.iter().find(|op| op.id == id).expect("a seeded op");
    let count = op.items.len() as u64;
    json!({
        "devSummary": null,
        "kind": op.kind,
        "archiveSubkind": null,
        "initiator": op.initiator,
        "executionStatus": "done",
        "rollbackState": op.rollback.0,
        "notRollbackableReason": op.rollback.1,
        "rollsBackOpId": null,
        "inverseOpId": null,
        "nothingRolledBack": false,
        "sourceVolumeId": "root",
        "destVolumeId": "root",
        "startedAt": op.started_at,
        "endedAt": op.started_at + 10,
        "itemCount": count,
        "itemsDone": count,
        "itemsSkipped": null,
        "originalsKept": 0,
        "bytesTotal": 10 * count,
        "searchCoverage": "full",
        "searchCoverageReason": null,
        "operationId": id,
    })
}

/// That row as `operations_list` answers it: with its times and bytes spoken, and its first items.
fn listed(id: &str) -> Value {
    let op = OPS.iter().find(|op| op.id == id).expect("a seeded op");
    let minute = cmdr_agent_tools::zone::format_local_datetime(op.started_at as u64)[..16].replace('T', " ");
    let mut row = row(id);
    let fields = row.as_object_mut().expect("a row");
    fields.insert("startedAtHuman".into(), json!(minute));
    fields.insert("endedAtHuman".into(), json!(minute));
    fields.insert("bytesTotalHuman".into(), json!(format!("{} B", 10 * op.items.len())));
    fields.insert("from".into(), json!("/test_user_1/from"));
    fields.insert("to".into(), json!("/test_user_1/to"));
    fields.insert("names".into(), json!(op.items));
    row
}

/// A page of operations as `operations_list` answers it.
fn list(ids: &[&str]) -> String {
    let operations: Vec<Value> = ids.iter().map(|id| listed(id)).collect();
    let n = operations.len();
    json!({ "ok": {
        "operations": operations,
        "count": n,
        "total": n,
        "returned": n,
        "truncated": false,
    }})
    .to_string()
}

#[tokio::test]
async fn with_no_journal_the_list_is_empty_and_an_id_is_unknown() {
    let _data = isolated_data_dir();
    assert_eq!(call("operations_list", json!({})).await, list(&[]));
    assert_eq!(
        call("operations_get", json!({ "operationId": "op-golden-copy" })).await,
        refused(
            "No operation found with id op-golden-copy",
            json!({ "refusal": "unknownOperation", "operationId": "op-golden-copy" })
        )
    );
}

#[tokio::test]
async fn a_bare_list_reads_newest_first() {
    let data = isolated_data_dir();
    seed(&data);
    assert_eq!(
        call("operations_list", json!({})).await,
        list(&["op-golden-move", "op-golden-trash", "op-golden-copy"])
    );
}

#[tokio::test]
async fn a_list_pages_with_limit_and_offset() {
    let data = isolated_data_dir();
    seed(&data);
    assert_eq!(
        call("operations_list", json!({ "limit": 1, "offset": 1 })).await,
        list(&["op-golden-trash"])
    );
    assert_eq!(call("operations_list", json!({ "offset": 5 })).await, list(&[]));
}

#[tokio::test]
async fn each_filter_narrows_the_list() {
    let data = isolated_data_dir();
    seed(&data);
    assert_eq!(
        call("operations_list", json!({ "kind": "trash" })).await,
        list(&["op-golden-trash"])
    );
    assert_eq!(
        call("operations_list", json!({ "initiator": "aiClient" })).await,
        list(&["op-golden-move"])
    );
    assert_eq!(
        call("operations_list", json!({ "rollbackState": "rollbackable" })).await,
        list(&["op-golden-move", "op-golden-copy"])
    );
    assert_eq!(
        call("operations_list", json!({ "executionStatus": "failed" })).await,
        list(&[])
    );
    assert_eq!(
        call(
            "operations_list",
            json!({ "since": FIRST_START + 300, "until": FIRST_START + 900 })
        )
        .await,
        list(&["op-golden-trash"])
    );
    assert_eq!(
        call("operations_list", json!({ "name": "NOTES" })).await,
        list(&["op-golden-move"])
    );
    assert_eq!(
        call("operations_list", json!({ "name": "notes", "nameMatch": "exact" })).await,
        list(&[])
    );
    assert_eq!(
        call("operations_list", json!({ "name": "report.pdf", "nameMatch": "exact" })).await,
        list(&["op-golden-copy"])
    );
}

/// A row's own `startedAt` is what `since` and `until` take, and its spoken date is the real one.
#[tokio::test]
async fn a_rows_start_time_goes_straight_back_in_as_a_filter() {
    let data = isolated_data_dir();
    seed(&data);
    let answer: Value = serde_json::from_str(&call("operations_list", json!({})).await).expect("an answer");
    let trash = answer["ok"]["operations"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["operationId"] == "op-golden-trash")
        .expect("the trash is listed");
    let at = &trash["startedAt"];
    let spoken = trash["startedAtHuman"].as_str().expect("a spoken date");
    assert!(spoken.starts_with("2026-06-2"), "the person's calendar says {spoken}");

    assert_eq!(
        call("operations_list", json!({ "since": at, "until": at })).await,
        list(&["op-golden-trash"])
    );
    assert_eq!(
        call("operations_list", json!({ "since": at })).await,
        list(&["op-golden-move", "op-golden-trash"])
    );
    assert_eq!(
        call("operations_list", json!({ "until": at })).await,
        list(&["op-golden-trash", "op-golden-copy"])
    );
}

#[tokio::test]
async fn a_malformed_list_param_is_refused_by_name() {
    let _data = isolated_data_dir();
    assert_eq!(
        call("operations_list", json!({ "kind": "bogus" })).await,
        refused(
            "'kind' takes one of 'copy', 'move', 'delete', 'trash', 'rename', 'createFolder', 'createFile', 'archiveEdit', 'tag', 'attributes', or 'edit'; got \"bogus\".",
            json!({
                "refusal": "invalidParams",
                "field": "kind",
                "got": "bogus",
                "takes": "one of 'copy', 'move', 'delete', 'trash', 'rename', 'createFolder', 'createFile', 'archiveEdit', 'tag', 'attributes', or 'edit'",
            })
        )
    );
    assert_eq!(
        call("operations_list", json!({ "name": "a", "nameMatch": "contains" })).await,
        refused(
            "'nameMatch' takes one of 'exact' or 'prefix'; got \"contains\".",
            json!({
                "refusal": "invalidParams",
                "field": "nameMatch",
                "got": "contains",
                "takes": "one of 'exact' or 'prefix'",
            })
        )
    );
    assert_eq!(
        call("operations_list", json!({ "limit": "ten" })).await,
        refused(
            "'limit' takes a non-negative whole number; got \"ten\".",
            json!({ "refusal": "invalidParams", "field": "limit", "got": "ten", "takes": "a non-negative whole number" })
        )
    );
    assert_eq!(
        call("operations_list", json!({ "offset": -1 })).await,
        refused(
            "'offset' takes a non-negative whole number; got -1.",
            json!({ "refusal": "invalidParams", "field": "offset", "got": -1, "takes": "a non-negative whole number" })
        )
    );
}

#[tokio::test]
async fn get_answers_the_header_and_a_page_of_items() {
    let data = isolated_data_dir();
    seed(&data);
    let answer = call(
        "operations_get",
        json!({ "operationId": "op-golden-move", "limit": 2, "offset": 1 }),
    )
    .await;
    let items: Vec<Value> = [(1, "notes-old.txt"), (2, "budget.ods")]
        .into_iter()
        .map(|(seq, name)| item(seq, name))
        .collect();
    assert_eq!(
        answer,
        json!({ "ok": {
            "operation": row("op-golden-move"),
            "items": items,
            "totalItems": 3,
            "total": 3,
            "returned": 2,
            "truncated": true,
        }})
        .to_string()
    );
}

#[tokio::test]
async fn get_refuses_an_unknown_or_missing_id() {
    let data = isolated_data_dir();
    seed(&data);
    assert_eq!(
        call("operations_get", json!({ "operationId": "op-golden-nope" })).await,
        refused(
            "No operation found with id op-golden-nope",
            json!({ "refusal": "unknownOperation", "operationId": "op-golden-nope" })
        )
    );
    assert_eq!(
        call("operations_get", json!({ "operationId": "" })).await,
        refused(
            "'operationId' takes an operation id; got \"\".",
            json!({ "refusal": "invalidParams", "field": "operationId", "got": "", "takes": "an operation id" })
        )
    );
}

/// One seeded item row as `operations_get` answers it.
fn item(seq: i64, name: &str) -> Value {
    json!({
        "seq": seq,
        "entryType": "file",
        "rowRole": "rollbackUnit",
        "sourceVolumeId": "root",
        "sourcePath": format!("/test_user_1/from/{name}"),
        "destVolumeId": "root",
        "destPath": format!("/test_user_1/to/{name}"),
        "size": 10,
        "mtime": null,
        "outcome": "done",
        "overwrote": false,
        "rollbackSkipReason": null,
    })
}

#[tokio::test]
async fn a_page_too_big_for_one_result_is_cut_and_says_so() {
    let data = isolated_data_dir();
    // 300 items: the default page of 200 outgrows one tool result's budget.
    seed_with(&data, &OPS[..1], |_| {
        (0..300).map(|i| format!("file-{i:04}.txt")).collect()
    });
    let answer: Value = serde_json::from_str(&call("operations_get", json!({ "operationId": "op-golden-copy" })).await)
        .expect("an answer");
    let answer = &answer["ok"];
    let returned = answer["returned"].as_u64().expect("returned");
    assert_eq!(answer["total"], 300);
    assert_eq!(answer["totalItems"], 300);
    assert_eq!(answer["truncated"], true);
    assert!(
        returned < 200,
        "the budget cut the page below its limit, got {returned}"
    );
    assert_eq!(answer["items"].as_array().expect("items").len() as u64, returned);
    assert_eq!(answer["items"][0], item(0, "file-0000.txt"));
}

// ── operations_rollback: today's refusals, before any dialog or any act ─────────────────────────
//
// These pin what a rollback refuses BEFORE it asks anyone anything, so the tool's move into
// `cmdr-agent-tools` (#1993 M10b) has to refuse the same way: the same code, token, and `data`.
// The sentences' tail moved from "so no dialog opened" to "so nothing happened" in the commit that
// stopped opening a dialog (a person's yes is asked in the tool-ask question now).

/// Opens the app's own journal handle (the engine's) on the seeded database, as the running app has
/// it: the rollback plans and runs through the engine's journal, which is the data folder's one.
fn engine_journal(data_dir: &TestDir) {
    crate::operation_log_host::operation_log()
        .open(&operation_log_db_path(data_dir.as_ref()), &|_| None)
        .expect("the engine's journal opens");
}

/// One rollback call, as an outside client (`Sensitive`: a refusal comes before any question).
async fn rollback(operation_id: &str) -> String {
    call("operations_rollback", json!({ "operationId": operation_id })).await
}

#[tokio::test]
async fn with_no_journal_a_rollback_of_any_id_is_unknown() {
    let _data = isolated_data_dir();
    assert_eq!(
        rollback("op-golden-copy").await,
        refused(
            "No operation has that id, so nothing happened.",
            json!({ "refusal": "unknownOperation" })
        )
    );
}

#[tokio::test]
async fn a_rollback_of_an_id_the_journal_lacks_is_unknown() {
    let data = isolated_data_dir();
    seed(&data);
    engine_journal(&data);
    assert_eq!(
        rollback("op-golden-nope").await,
        refused(
            "No operation has that id, so nothing happened.",
            json!({ "refusal": "unknownOperation" })
        )
    );
}

#[tokio::test]
async fn a_rollback_of_an_operation_that_can_not_be_undone_names_why() {
    let data = isolated_data_dir();
    seed(&data);
    engine_journal(&data);
    assert_eq!(
        rollback("op-golden-trash").await,
        refused(
            "This operation can't be rolled back (PermanentDelete), so nothing happened.",
            json!({ "refusal": "notRollbackable", "detail": "permanentDelete" })
        )
    );
}

/// `alreadyRollingBack` has no golden here: opening the journal ends a stale `rolling_back` row
/// (the startup reconcile), so a seeded one can't reach the tool. The race itself is the crate's
/// cell (`two_rollbacks_racing_run_it_once_and_refuse_the_other_typed`).
#[tokio::test]
async fn a_rollback_of_a_finished_rollback_says_so() {
    let data = isolated_data_dir();
    let ops = [Op {
        id: "op-golden-undone",
        kind: OpKind::Copy,
        initiator: Initiator::Agent,
        started_at: FIRST_START,
        items: &["a.txt"],
        rollback: (RollbackState::RolledBack, None),
    }];
    seed_with(&data, &ops, |op| {
        op.items.iter().map(|name| (*name).to_string()).collect()
    });
    engine_journal(&data);
    assert_eq!(
        rollback("op-golden-undone").await,
        refused(
            "It's already rolled back, so nothing happened.",
            json!({ "refusal": "alreadyRolledBack" })
        )
    );
}

#[tokio::test]
async fn a_rollback_names_an_operation_id_or_is_invalid() {
    let _data = isolated_data_dir();
    let answer: Value = serde_json::from_str(&call("operations_rollback", json!({})).await).expect("an answer");
    assert_eq!(answer["code"], json!(cmdr_tools::testing::error_codes::INVALID_PARAMS));
}
