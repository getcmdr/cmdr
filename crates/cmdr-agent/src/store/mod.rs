//! What only the assistant keeps in `main.db`: conversations, messages, the FTS index, the cost meter,
//! the activity rows, and the wake inbox. SQL over connections [`cmdr_main_db`] opens; the schema and
//! its migrations live there. Full rationale: `DETAILS.md`.

use std::path::Path;

use cmdr_main_db::{AgentStore, AgentStoreError};

pub(crate) mod activity;
mod events;
mod inbox;
mod query;
mod rows;
mod search;
pub(crate) mod thread_line;
mod turns;
mod wake_place;

pub use events::ConversationEvent;
#[cfg(test)]
pub(crate) use events::append_raw_event_row;
pub(crate) use events::{TurnLimit, TurnLimitKind, TurnStats, append_event};
pub(crate) use inbox::{
    StoredInboxRow, clear_inbox, load_inbox, load_inbox_row, load_wake_refusal_streak, replace_inbox,
    save_wake_refusal_streak, upsert_inbox_row,
};
pub(crate) use query::set_conversation_context_usage;
pub use query::{
    ConversationCost, ConversationDetail, ConversationRow, CostRecord, CostSummary, about_this_conversation,
    archive_conversation, conversation_context_usage, conversation_cost, cost_summary, create_conversation,
    get_conversation, list_conversations, record_cost, rename_conversation,
};
pub(crate) use query::{
    StoredContent, StoredMessage, append_message, conversation_last_chat_memory, conversation_last_model,
    discard_conversation_if_empty, discard_conversation_keeping_cost, last_seq, list_messages,
    proactive_tokens_for_day, set_conversation_last_chat_memory, set_conversation_last_model,
};
#[cfg(test)]
pub(crate) use query::{delete_conversation, quiet_wakes_conversation};
pub use search::{ConversationSearchHit, search_conversations};
pub(crate) use turns::turn_opener_at;
pub use turns::{TurnContext, row_and_rest_of_turn, turn_context};

/// Opens `main.db` and migrates it. A file SQLite can't parse at all is set aside and the person told,
/// the way every state file of Cmdr's is (the app's `state_recovery`).
pub(crate) fn open_main_db(db_path: &Path) -> Result<AgentStore, AgentStoreError> {
    AgentStore::open(db_path, crate::from_app::from_app().set_aside_chats)
}

#[cfg(test)]
mod tests;
