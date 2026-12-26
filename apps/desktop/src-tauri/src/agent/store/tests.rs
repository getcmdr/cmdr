//! What the assistant's half of `main.db` says beyond one query: a thread's context usage, its cost
//! total, a stored footer row, and the tokens the LLM seam's enums are stored as. The file's
//! lifecycle and migrations are tested in `cmdr_main_db`.

use super::*;
use crate::agent::llm::types::{AgentRole, ProviderTag};
use cmdr_main_db::testing::assert_token_round_trip;
use cmdr_main_db::{MIGRATIONS, main_db_path, run_migrations};

/// A thread reopened after a restart must show its last known context usage rather than an
/// empty gauge, so the figures live with the conversation. An older thread that never
/// recorded one reads as "not measured yet", never as zero usage.
#[test]
fn a_conversations_context_usage_round_trips_and_is_absent_before_a_turn() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, MIGRATIONS).expect("migrate to current");
    let id = create_conversation(&conn, "sizing", 10, None).expect("create conversation");

    assert_eq!(
        conversation_context_usage(&conn, id).expect("read usage"),
        None,
        "a thread with no completed turn has no usage to report"
    );

    set_conversation_context_usage(&conn, id, 31_200, 60_000).expect("record usage");

    assert_eq!(
        conversation_context_usage(&conn, id).expect("read usage"),
        Some((31_200, 60_000)),
        "the reopened thread reports the last turn's prompt against its budget"
    );
}

#[test]
fn provider_tag_tokens_round_trip_and_are_unique() {
    assert_token_round_trip(&ProviderTag::ALL, |p| p.as_token(), ProviderTag::from_token);
}

#[test]
fn agent_role_tokens_round_trip_and_are_unique() {
    let roles = [
        AgentRole::System,
        AgentRole::User,
        AgentRole::Assistant,
        AgentRole::Tool,
    ];
    assert_token_round_trip(&roles, |r| r.as_token(), AgentRole::from_token);
}

/// A `TurnFinished` row written before turns stored whether they were stopped still loads, as a
/// turn that wasn't: its rows can't tell a stop apart, so the footer claims nothing.
#[test]
fn a_turn_finished_row_from_before_stopped_was_stored_loads_as_not_stopped() {
    let old = r#"{"kind":"turnFinished","stats":{"toolCalls":2,"wallMs":900,"promptTokens":40,"completionTokens":4}}"#;
    let event: ConversationEvent = serde_json::from_str(old).expect("an old row still parses");
    let ConversationEvent::TurnFinished { stats } = event else {
        panic!("expected TurnFinished, got {event:?}");
    };
    assert_eq!((stats.tool_calls, stats.stopped), (2, false));
}

/// A `main.db` SQLite can't parse is kept beside the new one, and the person hears once that their
/// chats reset. Which files count as unparseable is `cmdr-main-db`'s to hold.
#[test]
fn an_unparseable_main_db_is_kept_and_reported() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = main_db_path(dir.path());
    std::fs::write(&path, b"this is not a sqlite database at all").expect("write garbage");

    let notices = crate::state_recovery::testing::capture_recoveries();
    open_main_db(&path).expect("open recreates an unparseable file");

    let kept = crate::state_recovery::testing::kept_copies(&path);
    assert_eq!(kept.len(), 1, "the unreadable DB is kept beside the new one: {kept:?}");
    assert_eq!(
        std::fs::read(&kept[0]).expect("read the copy"),
        b"this is not a sqlite database at all"
    );
    let recoveries = notices.recoveries();
    assert_eq!(recoveries.len(), 1, "one notice");
    assert_eq!(recoveries[0].file, crate::state_recovery::StateFile::ChatHistory);
}

/// The per-conversation cost total sums across days/models, ANDs the priced flag (any
/// unpriced contribution ⇒ not fully priced), and lists the distinct providers — the
/// honest miss-path the footer renders.
#[test]
fn conversation_cost_sums_and_flags_unpriced() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = open_main_db(&main_db_path(dir.path())).expect("open");
    let conn = store.conn();
    let id = create_conversation(conn, "t", 1_760_000_000, None).expect("create");

    // A priced local turn (free) plus an unpriced cloud turn (unknown model).
    record_cost(
        conn,
        &CostRecord {
            day: "2026-07-13".to_string(),
            conversation_id: id,
            provider: ProviderTag::Local,
            model: "local-model".to_string(),
            prompt_tokens: 100,
            completion_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_micros: 0,
            priced: true,
        },
    )
    .expect("record local");
    record_cost(
        conn,
        &CostRecord {
            day: "2026-07-13".to_string(),
            conversation_id: id,
            provider: ProviderTag::OpenAi,
            model: "some-unpriced-model".to_string(),
            prompt_tokens: 200,
            completion_tokens: 20,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_micros: 0,
            priced: false,
        },
    )
    .expect("record cloud");

    let cost = conversation_cost(conn, id).expect("cost");
    assert_eq!(cost.prompt_tokens, 300, "prompt tokens sum across turns");
    assert_eq!(cost.completion_tokens, 70);
    assert!(
        !cost.fully_priced,
        "an unpriced turn makes the whole thread not fully priced"
    );
    assert!(cost.providers.contains(&ProviderTag::Local));
    assert!(cost.providers.contains(&ProviderTag::OpenAi));

    // A thread with no metered turn reads zeroed and fully priced (nothing unknown yet).
    let empty_id = create_conversation(conn, "empty", 1_760_000_000, None).expect("create empty");
    let empty = conversation_cost(conn, empty_id).expect("cost");
    assert_eq!(empty.prompt_tokens, 0);
    assert!(empty.fully_priced);
    assert!(empty.providers.is_empty());
}
