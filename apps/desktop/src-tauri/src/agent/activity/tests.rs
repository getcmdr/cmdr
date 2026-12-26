//! The activity view's backend: which calls earn a row, the cursor math, and the merged page over
//! every store (an in-memory `main.db`, a temp operation log, and security log lines).

use cmdr_operation_log::store::{OperationLogStore, open_read_connection, operation_log_db_path};
use cmdr_operation_log::types::{
    ExecutionStatus, Initiator, NotRollbackableReason, OpKind, OperationId, RollbackState, SearchCoverage,
};
use cmdr_operation_log::writer::{FinalizeOperation, OpenOperation, OperationLogWriter};
use rusqlite::Connection;
use serde_json::json;

use super::page::{ActivitySources, Bound, read_page};
use super::record::{TurnFacts, note_agent_call, note_quiet_wake, paths_of, row_for_agent_call};
use super::wire::{
    ActivityCursor, ActivityDetail, ActivityEntry, ActivityFilter, ActivityKindFilter, ActivitySource,
    ActivitySourceFilter, ActivityStore, SecurityActivity,
};
use crate::agent::llm::types::{AgentToolCall, ProviderTag};
use crate::agent::types::{ActivityKind, ActivityTrigger, TextReach};
use crate::security_log::{LogLine, SecurityEvent};
use crate::tools::ToolId;
use cmdr_main_db::types::TurnOrigin;

/// An in-memory `main.db` holding thread 7, the one [`facts`] names.
fn migrated_conn() -> Connection {
    let conn = crate::sqlite_util::open_in_memory().expect("in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    cmdr_main_db::run_migrations(&conn, cmdr_main_db::MIGRATIONS).expect("migrate");
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at, archived) VALUES (7, 't', 0, 0, 0)",
        [],
    )
    .expect("thread 7");
    conn
}

fn call(tool: &str, arguments: serde_json::Value) -> AgentToolCall {
    AgentToolCall {
        call_id: "call-1".to_string(),
        tool: ToolId::from_wire_name(tool),
        arguments,
        reasoning: None,
    }
}

fn facts(origin: TurnOrigin, provider: ProviderTag) -> TurnFacts<'static> {
    TurnFacts {
        conversation_id: 7,
        origin,
        provider,
        model: "test-model",
    }
}

// ── Which calls earn a row ──

#[test]
fn a_wake_read_on_a_cloud_provider_says_the_text_went_there() {
    let read = call(
        "inspect_file",
        json!({ "paths": ["/tmp/test/a.txt", "/tmp/test/b.txt"] }),
    );
    let row = row_for_agent_call(&facts(TurnOrigin::Wake, ProviderTag::Anthropic), &read, true, 5).expect("a row");
    assert_eq!(row.kind, ActivityKind::FileRead);
    assert_eq!(row.trigger, Some(ActivityTrigger::Wake));
    assert_eq!(row.text_reach, Some(TextReach::CloudProvider));
    assert_eq!(row.paths, ["/tmp/test/a.txt", "/tmp/test/b.txt"]);
    assert_eq!(row.path_count, 2);
}

#[test]
fn a_read_on_a_local_model_stayed_on_this_mac_and_find_copies_hands_over_no_text() {
    let read = call("image_facts", json!({ "paths": ["/tmp/test/a.jpg"] }));
    let row = row_for_agent_call(&facts(TurnOrigin::Text, ProviderTag::Local), &read, true, 5).expect("a row");
    assert_eq!(row.text_reach, Some(TextReach::LocalModel));
    assert_eq!(row.trigger, Some(ActivityTrigger::Chat));

    let compare = call("find_copies", json!({ "files": [{ "path": "/tmp/test/a.jpg" }] }));
    let row = row_for_agent_call(&facts(TurnOrigin::Text, ProviderTag::Gemini), &compare, true, 5).expect("a row");
    assert_eq!(row.text_reach, Some(TextReach::NoText));
    assert_eq!(row.paths, ["/tmp/test/a.jpg"]);
}

#[test]
fn a_memory_write_names_the_file_and_never_what_it_says() {
    let write = call(
        "memory_write",
        json!({ "path": "AGENTS.md", "content": "a private note" }),
    );
    let row = row_for_agent_call(&facts(TurnOrigin::Outcomes, ProviderTag::OpenAi), &write, true, 5).expect("a row");
    assert_eq!(row.kind, ActivityKind::MemoryWrite);
    assert_eq!(row.trigger, Some(ActivityTrigger::FollowUp));
    assert_eq!(row.paths, ["AGENTS.md"]);
    assert_eq!(row.text_reach, None);
    let stored = format!("{row:?}");
    assert!(!stored.contains("a private note"));
}

#[test]
fn a_failed_call_and_a_plain_read_earn_nothing() {
    let read = call("inspect_file", json!({ "paths": ["/tmp/test/a.txt"] }));
    assert!(row_for_agent_call(&facts(TurnOrigin::Text, ProviderTag::Anthropic), &read, false, 5).is_none());
    let listing = call("list_dir", json!({ "path": "/tmp/test" }));
    assert!(row_for_agent_call(&facts(TurnOrigin::Text, ProviderTag::Anthropic), &listing, true, 5).is_none());
}

#[test]
fn a_use_tool_call_records_the_tool_it_ran() {
    let wrapped = call(
        "use_tool",
        json!({ "name": "inspect_file", "params": { "paths": ["/tmp/test/a.txt"] } }),
    );
    let row = row_for_agent_call(&facts(TurnOrigin::Text, ProviderTag::Anthropic), &wrapped, true, 5).expect("a row");
    assert_eq!(row.tool.as_deref(), Some("inspect_file"));
    assert_eq!(row.paths, ["/tmp/test/a.txt"]);
}

#[test]
fn paths_come_from_every_shape_a_call_names_them_in() {
    assert_eq!(paths_of(&json!({ "path": "/a" })), ["/a"]);
    assert_eq!(paths_of(&json!({ "paths": ["/a", "/b"] })), ["/a", "/b"]);
    assert_eq!(
        paths_of(&json!({ "files": [{ "path": "/a" }, { "path": "/b", "volumeId": "v" }] })),
        ["/a", "/b"]
    );
    assert!(paths_of(&json!({ "query": "beach" })).is_empty());
}

// ── Cursor math ──

#[test]
fn a_store_before_the_cursor_still_owes_its_entries_at_that_millisecond() {
    let cursor = ActivityCursor {
        at_ms: 5_000,
        store: ActivityStore::Proposals,
        id: "00000000000000000003".to_string(),
    };
    assert_eq!(
        Bound::for_store(Some(&cursor), ActivityStore::Agent),
        Some(Bound { at_ms: 5_001, id: None })
    );
    assert_eq!(
        Bound::for_store(Some(&cursor), ActivityStore::Proposals),
        Some(Bound {
            at_ms: 5_000,
            id: Some(cursor.id.clone())
        })
    );
    assert_eq!(
        Bound::for_store(Some(&cursor), ActivityStore::Security),
        Some(Bound { at_ms: 5_000, id: None })
    );
    assert_eq!(Bound::for_store(None, ActivityStore::Agent), None);
}

// ── The merged page ──

fn insert_proposal(conn: &Connection, created_secs: i64, conversation: Option<i64>, name: &str) -> i64 {
    conn.execute(
        "INSERT INTO proposal_sets (conversation_id, created_at) VALUES (?1, ?2)",
        rusqlite::params![conversation, created_secs],
    )
    .expect("sweep");
    let set_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO proposals (set_id, seq, verb, status, source_volume_id, reversible, display_name, created_at)
         VALUES (?1, 0, 'trash', 'pending', 'root', 'restore_move', ?2, ?3)",
        rusqlite::params![set_id, name, created_secs],
    )
    .expect("group");
    conn.last_insert_rowid()
}

fn security_line(at: &str, event: SecurityEvent) -> String {
    serde_json::to_string(&LogLine {
        v: 3,
        at: at.to_string(),
        event,
    })
    .expect("line")
}

fn journal(writer: &OperationLogWriter, op_id: &str, initiator: Initiator, started_at: i64) {
    writer
        .open_operation(OpenOperation {
            op_id: OperationId::from_wire(op_id),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator,
            source_volume_id: Some("root".to_string()),
            dest_volume_id: None,
            item_count: 1,
            started_at,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("open");
    writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire(op_id),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::NotRollbackable,
            not_rollbackable_reason: Some(NotRollbackableReason::PermanentDelete),
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: started_at + 1,
            item_count: None,
            items_done: 1,
            items_skipped: None,
            bytes_total: 0,
            dev_summary: None,
        })
        .expect("finalize");
    writer.flush_blocking().expect("flush");
}

/// Every store's entries, one newest-first list, paged two at a time with nothing repeated or
/// skipped, ties inside a millisecond included.
#[test]
fn pages_merge_every_store_newest_first_without_repeats() {
    let conn = migrated_conn();
    // Agent rows at 1 s, 3 s (ms stamps).
    let read = call("inspect_file", json!({ "paths": ["/tmp/test/a.txt"] }));
    note_agent_call(
        &conn,
        &facts(TurnOrigin::Wake, ProviderTag::Anthropic),
        &read,
        true,
        1_000,
    )
    .expect("row");
    note_quiet_wake(
        &conn,
        Some("nothing new".to_string()),
        vec!["/tmp/test".to_string()],
        "test-model",
        3_000,
    );
    // A proposal at 3 s, tying with the quiet wake: proposals rank later, so it comes first.
    insert_proposal(&conn, 3, None, "Trash 3 installers");

    let dir = tempfile::tempdir().expect("temp dir");
    let op_path = operation_log_db_path(dir.path());
    let _store = OperationLogStore::open(&op_path, &|_| None).expect("op log");
    let writer = OperationLogWriter::spawn(&op_path).expect("writer");
    journal(&writer, "op-agent", Initiator::Agent, 2);
    journal(&writer, "op-user", Initiator::User, 4);
    writer.shutdown();
    let ops = open_read_connection(&op_path).expect("read op log");

    let lines = vec![
        security_line("1970-01-01T00:00:04.000Z", SecurityEvent::CloudAiConsentGiven),
        security_line(
            "1970-01-01T00:00:05.000Z",
            SecurityEvent::UpdateInstalled {
                from_version: "1".to_string(),
                to_version: "2".to_string(),
            },
        ),
        "not json".to_string(),
    ];
    let sources = ActivitySources {
        main: Some(&conn),
        operations: Some(Some(&ops)),
        security_lines: Some(&lines),
    };
    let filter = ActivityFilter::default();
    let mut seen: Vec<ActivityEntry> = Vec::new();
    let mut before = None;
    loop {
        let page = read_page(&sources, before.as_ref(), &filter, 2);
        assert!(page.unavailable.is_empty());
        seen.extend(page.entries);
        match page.next {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    let order: Vec<(i64, ActivityStore)> = seen.iter().map(|entry| (entry.at_ms, entry.key.store)).collect();
    assert_eq!(
        order,
        [
            (4_000, ActivityStore::Security),
            (3_000, ActivityStore::Proposals),
            (3_000, ActivityStore::Agent),
            (2_000, ActivityStore::Operations),
            (1_000, ActivityStore::Agent),
        ]
    );
    // The user's own copy and the update aren't agents' activity.
    assert!(
        seen.iter()
            .all(|entry| !matches!(&entry.detail, ActivityDetail::FileChange { op_id, .. } if op_id == "op-user"))
    );
    assert!(matches!(
        seen[0].detail,
        ActivityDetail::Security {
            event: SecurityActivity::CloudAiConsentGiven
        }
    ));
    assert!(
        matches!(&seen[2].detail, ActivityDetail::QuietWake { reason: Some(reason), .. } if reason == "nothing new")
    );
}

#[test]
fn filters_narrow_by_kind_and_by_who() {
    let conn = migrated_conn();
    let read = call("inspect_file", json!({ "paths": ["/tmp/test/a.txt"] }));
    note_agent_call(
        &conn,
        &facts(TurnOrigin::Text, ProviderTag::Anthropic),
        &read,
        true,
        1_000,
    )
    .expect("row");
    let write = call("memory_write", json!({ "path": "AGENTS.md", "content": "x" }));
    note_agent_call(
        &conn,
        &facts(TurnOrigin::Text, ProviderTag::Anthropic),
        &write,
        true,
        2_000,
    )
    .expect("row");
    let thread = crate::agent::store::create_conversation(&conn, "t", 1, None).expect("thread");
    insert_proposal(&conn, 3, Some(thread), "Move 2 files");
    let lines = vec![security_line(
        "1970-01-01T00:00:04.000Z",
        SecurityEvent::McpContentRead {
            tool: crate::security_log::ContentTool::InspectFile,
        },
    )];
    let sources = ActivitySources {
        main: Some(&conn),
        operations: Some(None),
        security_lines: Some(&lines),
    };

    let reads_only = ActivityFilter {
        kinds: vec![ActivityKindFilter::Reads],
        sources: vec![],
    };
    let page = read_page(&sources, None, &reads_only, 50);
    assert_eq!(page.entries.len(), 1);
    assert!(matches!(page.entries[0].detail, ActivityDetail::FileRead { .. }));

    let outside_only = ActivityFilter {
        kinds: vec![],
        sources: vec![ActivitySourceFilter::OutsideClients],
    };
    let page = read_page(&sources, None, &outside_only, 50);
    assert_eq!(page.entries.len(), 1);
    assert!(matches!(page.entries[0].source, ActivitySource::OutsideClient { .. }));

    let ask_cmdr = ActivityFilter {
        kinds: vec![ActivityKindFilter::Proposals],
        sources: vec![ActivitySourceFilter::AskCmdr],
    };
    let page = read_page(&sources, None, &ask_cmdr, 50);
    assert_eq!(page.entries.len(), 1);
    assert_eq!(
        page.entries[0].source,
        ActivitySource::AskCmdr {
            trigger: Some(ActivityTrigger::Chat)
        }
    );
}

#[test]
fn a_store_that_would_not_open_is_named_not_hidden() {
    let lines: Vec<String> = Vec::new();
    let sources = ActivitySources {
        main: None,
        operations: None,
        security_lines: Some(&lines),
    };
    let page = read_page(&sources, None, &ActivityFilter::default(), 50);
    assert!(page.entries.is_empty());
    assert_eq!(
        page.unavailable,
        [
            ActivityStore::Agent,
            ActivityStore::Proposals,
            ActivityStore::Operations
        ]
    );
    assert_eq!(page.next, None);
}
