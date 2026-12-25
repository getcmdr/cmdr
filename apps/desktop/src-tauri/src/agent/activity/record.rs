//! The write sites for the activity view's own rows: what a turn read and wrote, and a quiet wake.
//!
//! Called from the turn loop (`agent/chat/runtime/turn.rs`, after each dispatched call) and the
//! wake (`agent/wake/job.rs`, after a quiet wake drops its thread). A failed write is logged and
//! dropped: a record is worth no turn. ❌ The log line never names a path or a reason.

use rusqlite::Connection;
use serde_json::Value;

use super::wire::ActivityStore;
use crate::agent::llm::types::{AgentToolCall, ProviderTag};
use crate::agent::store::activity::{NewActivity, insert_activity};
use crate::agent::types::{ActivityActor, ActivityKind, ActivityTrigger, TextReach};
use crate::main_db::types::TurnOrigin;
use crate::tools::ToolId;
use crate::tools::{Access, tool_access};

const LOG_TARGET: &str = "agent::activity";

/// What a turn knows about itself that a row records.
#[derive(Debug, Clone, Copy)]
pub struct TurnFacts<'a> {
    pub conversation_id: i64,
    pub origin: TurnOrigin,
    pub provider: ProviderTag,
    pub model: &'a str,
}

/// Record one of Ask Cmdr's calls when it's one the view keeps: a content read (`ReadContents`) or
/// a memory write (`Memory`), and only when it answered. Every other call leaves its trail
/// elsewhere (the operation log, the proposal spine) or none worth keeping. Returns the row id.
pub fn note_agent_call(
    conn: &Connection,
    facts: &TurnFacts<'_>,
    call: &AgentToolCall,
    ok: bool,
    now_ms: i64,
) -> Option<i64> {
    let row = row_for_agent_call(facts, call, ok, now_ms)?;
    write(conn, &row)
}

/// The row a call earns, or `None`. Pure, so the decision tests without a DB.
pub fn row_for_agent_call(facts: &TurnFacts<'_>, call: &AgentToolCall, ok: bool, now_ms: i64) -> Option<NewActivity> {
    if !ok {
        return None;
    }
    // What actually ran: a `use_tool` call records the tool it named.
    let call = call.effective();
    let name = call.tool.as_wire_name();
    let (kind, text_reach) = match tool_access(name)? {
        Access::ReadContents => (ActivityKind::FileRead, Some(reach_of(&call.tool, facts.provider))),
        Access::Memory => (ActivityKind::MemoryWrite, None),
        _ => return None,
    };
    let paths = paths_of(&call.arguments);
    Some(NewActivity {
        at_ms: now_ms,
        kind,
        actor: ActivityActor::AskCmdr,
        trigger: Some(ActivityTrigger::of(facts.origin)),
        client_name: None,
        tool: Some(name.to_string()),
        path_count: paths.len() as u64,
        paths,
        text_reach,
        reason: None,
        model: Some(facts.model.to_string()),
        conversation_id: Some(facts.conversation_id),
    })
}

/// Where a read's text went. `find_copies` compares bytes and answers places and counts, so the
/// model never sees file text from it; every other content tool hands text to the model.
fn reach_of(tool: &ToolId, provider: ProviderTag) -> TextReach {
    if *tool == ToolId::FindCopies {
        return TextReach::NoText;
    }
    match provider {
        ProviderTag::Local => TextReach::LocalModel,
        ProviderTag::Anthropic | ProviderTag::OpenAi | ProviderTag::OpenAiResponses | ProviderTag::Gemini => {
            TextReach::CloudProvider
        }
    }
}

/// Every path a call named, in order: a `path`, a `paths` list, or a list of places (`files`,
/// `items`) each with a `path`. A call that names none (a `search_photos` query) records none.
pub fn paths_of(arguments: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(path) = arguments.get("path").and_then(Value::as_str) {
        out.push(path.to_string());
    }
    for key in ["paths", "files", "items"] {
        let Some(list) = arguments.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in list {
            let path = item.as_str().or_else(|| item.get("path").and_then(Value::as_str));
            if let Some(path) = path {
                out.push(path.to_string());
            }
        }
    }
    out
}

/// Record a wake that looked and said nothing: which folders it looked at, and the model's own
/// short reason. The reason lives in this row and nowhere else (`agent/wake/quiet.rs`).
pub fn note_quiet_wake(conn: &Connection, reason: Option<String>, folders: Vec<String>, model: &str, now_ms: i64) {
    let row = NewActivity {
        at_ms: now_ms,
        kind: ActivityKind::QuietWake,
        actor: ActivityActor::AskCmdr,
        trigger: Some(ActivityTrigger::Wake),
        client_name: None,
        tool: None,
        path_count: folders.len() as u64,
        paths: folders,
        text_reach: None,
        reason,
        model: Some(model.to_string()),
        // The thread is already gone: a quiet wake deletes it.
        conversation_id: None,
    };
    write(conn, &row);
}

fn write(conn: &Connection, row: &NewActivity) -> Option<i64> {
    match insert_activity(conn, row) {
        Ok(id) => {
            super::announce(ActivityStore::Agent);
            Some(id)
        }
        Err(e) => {
            log::warn!(target: LOG_TARGET, "couldn't record a {} row: {e}", row.kind.as_token());
            None
        }
    }
}

/// The wall clock in unix millis, for a row's `at_ms`.
pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}
