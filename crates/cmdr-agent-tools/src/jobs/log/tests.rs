//! `operations_list` / `operations_get`'s pure cores: filter and paging parsing, and the row's
//! `operationId`. The handlers' whole answers are pinned through the app's dispatch
//! (`tools/tests/operation_log_golden_tests.rs`); a host without a journal is pinned here.

use super::*;
use crate::test_support::{agent_call, host_without_engine};
use cmdr_operation_log::types::SearchCoverage;

const INVALID_PARAMS: i32 = -32602;

#[test]
fn empty_params_parse_to_no_filters() {
    let (filters, limit, offset) = parse_list_filters(&json!({})).expect("parse");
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
    let (filters, limit, offset) = parse_list_filters(&params).expect("parse");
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
    let (filters, _, _) = parse_list_filters(&json!({ "kind": "createFolder" })).expect("parse");
    assert_eq!(filters.kinds, vec![OpKind::CreateFolder]);
}

#[test]
fn unknown_enum_token_is_a_typed_invalid_params() {
    let err = parse_list_filters(&json!({ "kind": "bogus" })).expect_err("should reject");
    assert_eq!(err.code, INVALID_PARAMS);
}

#[test]
fn name_filter_defaults_to_prefix() {
    let filter = parse_name_filter(&json!({ "name": "dog.jpg" }))
        .expect("parse")
        .expect("present");
    assert_eq!(filter.text, "dog.jpg");
    assert_eq!(filter.match_kind, NameMatch::Prefix);
}

#[test]
fn name_filter_honors_exact_match() {
    let filter = parse_name_filter(&json!({ "name": "dog.jpg", "nameMatch": "exact" }))
        .expect("parse")
        .expect("present");
    assert_eq!(filter.match_kind, NameMatch::Exact);
}

#[test]
fn empty_name_is_no_filter() {
    assert!(parse_name_filter(&json!({ "name": "" })).expect("parse").is_none());
    assert!(parse_name_filter(&json!({})).expect("parse").is_none());
}

#[test]
fn bad_name_match_is_rejected() {
    let err = parse_name_filter(&json!({ "name": "x", "nameMatch": "contains" })).expect_err("reject");
    assert_eq!(err.code, INVALID_PARAMS);
}

#[test]
fn limit_defaults_and_clamps() {
    assert_eq!(
        parse_limit(&json!({}), "limit", DEFAULT_LIST_LIMIT).expect("default"),
        DEFAULT_LIST_LIMIT
    );
    assert_eq!(
        parse_limit(&json!({ "limit": 5 }), "limit", DEFAULT_LIST_LIMIT).expect("explicit"),
        5
    );
    assert_eq!(
        parse_limit(&json!({ "limit": 99999 }), "limit", DEFAULT_LIST_LIMIT).expect("clamped"),
        MAX_LIMIT
    );
    assert!(parse_limit(&json!({ "limit": "nope" }), "limit", DEFAULT_LIST_LIMIT).is_err());
}

#[test]
fn operation_id_is_required_and_non_empty() {
    assert!(required_operation_id(&json!({ "operationId": "op-1" })).is_ok());
    assert!(required_operation_id(&json!({})).is_err());
    assert!(required_operation_id(&json!({ "operationId": "" })).is_err());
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
        source_volume_id: None,
        dest_volume_id: None,
        started_at: 0,
        ended_at: Some(1),
        item_count: 1,
        items_done: 1,
        bytes_total: 0,
        search_coverage: SearchCoverage::Full,
        search_coverage_reason: None,
        dev_summary: None,
    }
}

#[test]
fn an_operation_names_its_id_the_way_the_other_tools_take_it() {
    let row = operation_as_a_tool_says_it(&logged_row()).expect("a row serializes");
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
        assert_eq!(failure.data, Some(json!({ "unavailable": "operationLog" })));
    }
}
