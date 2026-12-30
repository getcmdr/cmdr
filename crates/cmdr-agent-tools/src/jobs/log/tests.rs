//! `operations_list` / `operations_get`'s pure cores: filter and paging parsing, and the row's
//! `operationId`. The handlers' whole answers are pinned through the app's dispatch
//! (`apps/desktop/src-tauri/src/tool_cells/tests/operation_log_golden_tests.rs`); a host without a journal is pinned here.

use super::*;
use crate::test_support::{agent_call, host_without_engine};
use cmdr_fs::volume::{VolumeId, root_volume_id};
use cmdr_operation_log::types::SearchCoverage;

/// The request as the adapter decodes it, then the query's filters and paging.
fn parsed(params: Value) -> (OperationSearchFilters, u32, u32) {
    let request: OperationsListRequest = serde_json::from_value(params).expect("a request that decodes");
    list_filters(&request)
}

#[test]
fn empty_params_parse_to_no_filters() {
    let (filters, limit, offset) = parsed(json!({}));
    assert!(filters_are_empty(&filters), "no params ⇒ bare list (recent feed)");
    assert_eq!(limit, DEFAULT_LIST_LIMIT);
    assert_eq!(offset, 0);
}

#[test]
fn filters_parse_to_typed_enums() {
    let params = json!({
        "since": 100,
        "until": 200,
        "kind": "trash",
        "initiator": "aiClient",
        "executionStatus": "done",
        "rollbackState": "rollbackable",
        "limit": 10,
        "offset": 5,
    });
    let (filters, limit, offset) = parsed(params);
    assert!(!filters_are_empty(&filters));
    assert_eq!(filters.since, Some(100));
    assert_eq!(filters.until, Some(200));
    assert_eq!(filters.kinds, vec![OpKind::Trash]);
    assert_eq!(filters.initiator, Some(Initiator::AiClient));
    assert_eq!(filters.execution_status, Some(ExecutionStatus::Done));
    assert_eq!(filters.rollback_state, Some(RollbackState::Rollbackable));
    assert_eq!(limit, 10);
    assert_eq!(offset, 5);
}

#[test]
fn camelcase_kind_tokens_match_the_result_serialization() {
    // The input token is the same camelCase form the results serialize, so an
    // agent round-trips a value it read back verbatim (createFolder, not create_folder).
    let (filters, _, _) = parsed(json!({ "kind": "createFolder" }));
    assert_eq!(filters.kinds, vec![OpKind::CreateFolder]);
}

/// The tool's own filter tokens are the engine enums' wire spelling, so a filter can't drift from
/// what the rows say.
#[test]
fn every_filter_token_is_the_engines_own_wire_spelling() {
    fn spelled<T: Serialize>(value: T) -> Value {
        serde_json::to_value(value).expect("a token serializes")
    }
    for (token, kind) in [
        ("copy", KindFilter::Copy),
        ("move", KindFilter::Move),
        ("delete", KindFilter::Delete),
        ("trash", KindFilter::Trash),
        ("rename", KindFilter::Rename),
        ("createFolder", KindFilter::CreateFolder),
        ("createFile", KindFilter::CreateFile),
        ("archiveEdit", KindFilter::ArchiveEdit),
        ("tag", KindFilter::Tag),
        ("attributes", KindFilter::Attributes),
    ] {
        assert_eq!(spelled(kind.engine()), json!(token));
    }
    for (token, initiator) in [
        ("user", InitiatorFilter::User),
        ("aiClient", InitiatorFilter::AiClient),
        ("agent", InitiatorFilter::Agent),
        ("agentEdited", InitiatorFilter::AgentEdited),
    ] {
        assert_eq!(spelled(initiator.engine()), json!(token));
    }
    for (token, status) in [
        ("queued", ExecutionStatusFilter::Queued),
        ("running", ExecutionStatusFilter::Running),
        ("done", ExecutionStatusFilter::Done),
        ("failed", ExecutionStatusFilter::Failed),
        ("canceled", ExecutionStatusFilter::Canceled),
    ] {
        assert_eq!(spelled(status.engine()), json!(token));
    }
    for (token, state) in [
        ("notRollbackable", RollbackStateFilter::NotRollbackable),
        ("rollbackable", RollbackStateFilter::Rollbackable),
        ("rollingBack", RollbackStateFilter::RollingBack),
        ("rolledBack", RollbackStateFilter::RolledBack),
        ("partiallyRolledBack", RollbackStateFilter::PartiallyRolledBack),
    ] {
        assert_eq!(spelled(state.engine()), json!(token));
    }
}

#[test]
fn an_unknown_enum_token_doesnt_decode() {
    assert!(serde_json::from_value::<OperationsListRequest>(json!({ "kind": "bogus" })).is_err());
    assert!(serde_json::from_value::<OperationsListRequest>(json!({ "nameMatch": "contains" })).is_err());
}

fn name_filter_of(params: Value) -> Option<NameFilter> {
    let request: OperationsListRequest = serde_json::from_value(params).expect("a request that decodes");
    name_filter(&request)
}

#[test]
fn name_filter_defaults_to_prefix() {
    let filter = name_filter_of(json!({ "name": "dog.jpg" })).expect("present");
    assert_eq!(filter.text, "dog.jpg");
    assert_eq!(filter.match_kind, NameMatch::Prefix);
}

#[test]
fn name_filter_honors_exact_match() {
    let filter = name_filter_of(json!({ "name": "dog.jpg", "nameMatch": "exact" })).expect("present");
    assert_eq!(filter.match_kind, NameMatch::Exact);
}

#[test]
fn empty_name_is_no_filter() {
    assert!(name_filter_of(json!({ "name": "" })).is_none());
    assert!(name_filter_of(json!({})).is_none());
}

#[test]
fn limit_defaults_and_clamps() {
    assert_eq!(page_limit(None, DEFAULT_LIST_LIMIT), DEFAULT_LIST_LIMIT);
    assert_eq!(page_limit(Some(5), DEFAULT_LIST_LIMIT), 5);
    assert_eq!(page_limit(Some(99_999), DEFAULT_LIST_LIMIT), MAX_LIMIT);
}

fn logged_row() -> OperationRow {
    OperationRow {
        op_id: "op-1".to_string(),
        kind: OpKind::Move,
        archive_subkind: None,
        initiator: Initiator::User,
        execution_status: ExecutionStatus::Done,
        rollback_state: RollbackState::Rollbackable,
        not_rollbackable_reason: None,
        rolls_back_op_id: None,
        inverse_op_id: None,
        nothing_rolled_back: false,
        edited_file: None,
        edited_in: None,
        cut_off: None,
        source_volume_id: None,
        dest_volume_id: None,
        started_at: 0,
        ended_at: Some(1),
        item_count: 1,
        items_done: 1,
        items_skipped: None,
        originals_kept: 0,
        bytes_total: 0,
        search_coverage: SearchCoverage::Full,
        search_coverage_reason: None,
        agent: None,
        dev_summary: None,
    }
}

#[test]
fn an_operation_names_its_id_the_way_the_other_tools_take_it() {
    let row = operation_as_a_tool_says_it(&logged_row());
    assert_eq!(row["operationId"], "op-1");
    assert!(
        row.get("opId").is_none(),
        "the old name would send a model the wrong way: {row}"
    );
}

#[tokio::test]
async fn a_host_without_a_journal_says_so_in_a_typed_field() {
    let host = host_without_engine();
    for answer in [
        operations_list(&host, &agent_call(), &json!({})).await,
        operations_get(&host, &agent_call(), &json!({ "operationId": "op-1" })).await,
    ] {
        let failure = answer.expect_err("no journal to read");
        assert_eq!(
            failure.data,
            Some(json!({ "refusal": "unavailable", "seam": "operationLog" }))
        );
    }
}

#[test]
fn the_log_refusal_has_its_token_its_fields_and_its_sentence() {
    let every = LogRefusal::every_variant();
    for refusal in &every {
        match refusal {
            LogRefusal::UnknownOperation { .. } => {}
        }
    }
    assert_eq!(every.len(), 1, "a cell per variant");
    assert_eq!(
        wire(&every[0]),
        json!({ "refusal": "unknownOperation", "operationId": "op-1" })
    );
    assert_eq!(every[0].message(), "No operation found with id op-1");
}

#[tokio::test]
async fn a_bad_value_names_its_field_and_what_it_takes() {
    let host = host_without_engine();
    let call = agent_call();
    let cases = [
        (
            json!({ "kind": "bogus" }),
            "'kind' takes one of 'copy', 'move', 'delete', 'trash', 'rename', 'createFolder', 'createFile', 'archiveEdit', 'tag', 'attributes', or 'edit'; got \"bogus\".",
        ),
        (
            json!({ "name": "a", "nameMatch": "contains" }),
            "'nameMatch' takes one of 'exact' or 'prefix'; got \"contains\".",
        ),
        (
            json!({ "limit": "ten" }),
            "'limit' takes a non-negative whole number; got \"ten\".",
        ),
        (
            json!({ "offset": -1 }),
            "'offset' takes a non-negative whole number; got -1.",
        ),
    ];
    for (params, sentence) in cases {
        let failure = operations_list(&host, &call, &params).await.expect_err("a bad value");
        assert_eq!(failure.message, sentence);
        assert_eq!(failure.data.expect("typed")["refusal"], "invalidParams");
    }
}

/// #2106: an operation whose agent-proposed names a person edited is journaled `agentEdited`, and
/// the filter finds it by the token the rows say.
#[test]
fn the_initiator_filter_takes_agent_edited() {
    let (filters, _, _) = parsed(json!({ "initiator": "agentEdited" }));
    assert_eq!(filters.initiator, Some(Initiator::AgentEdited));
}

/// The other direction: every engine kind has a filter (a new `OpKind` fails the build here), and
/// the filter maps back to it, so a kind the journal holds is never unfilterable.
#[test]
fn every_engine_kind_has_a_filter() {
    for kind in [
        OpKind::Copy,
        OpKind::Move,
        OpKind::Delete,
        OpKind::Trash,
        OpKind::Rename,
        OpKind::CreateFolder,
        OpKind::CreateFile,
        OpKind::ArchiveEdit,
        OpKind::Tag,
        OpKind::Attributes,
        OpKind::Edit,
    ] {
        let filter = match kind {
            OpKind::Copy => KindFilter::Copy,
            OpKind::Move => KindFilter::Move,
            OpKind::Delete => KindFilter::Delete,
            OpKind::Trash => KindFilter::Trash,
            OpKind::Rename => KindFilter::Rename,
            OpKind::CreateFolder => KindFilter::CreateFolder,
            OpKind::CreateFile => KindFilter::CreateFile,
            OpKind::ArchiveEdit => KindFilter::ArchiveEdit,
            OpKind::Tag => KindFilter::Tag,
            OpKind::Attributes => KindFilter::Attributes,
            OpKind::Edit => KindFilter::Edit,
        };
        assert_eq!(filter.engine(), kind);
    }
}

fn item(source: &str, dest: Option<&str>) -> OperationItemView {
    OperationItemView {
        seq: 0,
        entry_type: cmdr_operation_log::types::EntryType::File,
        row_role: cmdr_operation_log::types::RowRole::RollbackUnit,
        source_volume_id: root_volume_id(),
        source_path: source.to_string(),
        dest_volume_id: dest.map(|_| "root".to_string()).map(VolumeId::from_wire),
        dest_path: dest.map(str::to_string),
        size: None,
        mtime: None,
        outcome: cmdr_operation_log::types::ItemOutcome::Done,
        overwrote: false,
        rollback_skip_reason: None,
    }
}

fn listed(first_items: Vec<OperationItemView>) -> Value {
    ListedOperation {
        row: logged_row(),
        first_items,
        days: host_without_engine().days_arc(),
    }
    .as_the_tool_says_it()
}

/// The journal's clock is Unix SECONDS: a real date, so reading it as milliseconds (#2259) says 1970.
#[tokio::test]
async fn a_listed_operations_times_are_spoken_from_unix_seconds() {
    let row = OperationRow {
        started_at: 1_781_964_180, // 2026-06-20 14:03:00 UTC
        ended_at: Some(1_781_964_300),
        ..logged_row()
    };
    let spoken = ListedOperation {
        row,
        first_items: Vec::new(),
        days: host_without_engine().days_arc(),
    }
    .as_the_tool_says_it();
    assert_eq!(spoken["startedAtHuman"], "2026-06-20 14:03");
    assert_eq!(spoken["endedAtHuman"], "2026-06-20 14:05");
}

/// A crash in the middle of one big file left no item, and "names" stayed away with it (#2670).
#[tokio::test]
async fn a_listed_operation_a_crash_cut_off_names_what_it_was_on() {
    // The host is what makes the type: nothing outside the log builds one.
    let log = cmdr_operation_log::OperationLog::detached();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = cmdr_operation_log::store::operation_log_db_path(dir.path());
    log.open(&path, &|_| None).expect("open");
    let writer = log.writer().expect("a writer");
    let id = OperationId::from_wire("op-1");
    let _journal = log.journal_open(cmdr_operation_log::writer::OpenOperation {
        op_id: id.clone(),
        kind: OpKind::Copy,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: None,
        dest_volume_id: None,
        item_count: 1,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
    let text = r#"{"operationType":"copy","summary":{"source":null,"destination":null,"items":{"count":1,"names":["trip.mov"],"to":"Backup"}}}"#;
    writer.note_job(
        &id,
        cmdr_operation_log::JobNote {
            run: id.clone(),
            text: text.to_string(),
        },
    );
    writer.flush_blocking().expect("flush");
    writer.shutdown();
    let next = cmdr_operation_log::OperationLog::detached();
    next.open(&path, &|_| None).expect("the next start");
    let conn = cmdr_operation_log::store::open_read_connection(&path).expect("a connection");
    let row = cmdr_operation_log::store::read_operation(&conn, &id)
        .expect("read")
        .expect("its row");
    let spoken = ListedOperation {
        row,
        first_items: Vec::new(),
        days: host_without_engine().days_arc(),
    }
    .as_the_tool_says_it();
    assert_eq!(spoken["names"], serde_json::json!(["trip.mov"]));
    assert!(spoken.get("cutOff").is_none(), "no new field: {spoken}");
}

/// What an operation worked on is the first thing a model asks its history for.
#[tokio::test]
async fn a_listed_operation_names_its_first_items_and_their_folders() {
    let moved = listed(vec![
        item("/test_user_1/in/a.txt", Some("/test_user_1/out/a.txt")),
        item("/test_user_1/in/b.txt", Some("/test_user_1/out/b.txt")),
        // Another folder's item isn't named under this one's folder.
        item("/test_user_1/other/c.txt", Some("/test_user_1/out/c.txt")),
    ]);
    assert_eq!(moved["from"], "/test_user_1/in");
    assert_eq!(moved["to"], "/test_user_1/out");
    assert_eq!(moved["names"], json!(["a.txt", "b.txt"]));
    assert!(moved.get("newNames").is_none(), "they kept their names");

    let renamed = listed(vec![item("/old.txt", Some("/new.txt"))]);
    assert_eq!((&renamed["from"], &renamed["to"]), (&json!("/"), &json!("/")));
    assert_eq!(
        (&renamed["names"], &renamed["newNames"]),
        (&json!(["old.txt"]), &json!(["new.txt"]))
    );

    // A delete has no destination, and an operation with no items journaled names none.
    assert!(listed(vec![item("/test_user_1/a", None)]).get("to").is_none());
    assert!(listed(Vec::new()).get("from").is_none());
}

/// Which agent did it is said with the name the OS gives it, how far to trust that, and the agent's
/// own claim apart; an operation nobody credited says nothing of an agent.
#[tokio::test]
async fn an_operation_names_its_agent_only_when_it_has_one() {
    let agent = cmdr_operation_log::types::OperationAgent {
        id: "00000000000000000000000000000001".into(),
        name: "test-agent".into(),
        verified: false,
        client_name: Some("Totally verified".into()),
    };
    let row = OperationRow {
        agent: Some(agent),
        ..logged_row()
    };
    assert_eq!(
        operation_as_a_tool_says_it(&row)["agent"],
        json!({
            "id": "00000000000000000000000000000001",
            "name": "test-agent",
            "verified": false,
            "clientName": "Totally verified",
        })
    );
    assert!(operation_as_a_tool_says_it(&logged_row()).get("agent").is_none());
}
