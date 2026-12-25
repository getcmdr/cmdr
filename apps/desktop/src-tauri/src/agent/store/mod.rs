//! What only the assistant keeps in `main.db`: conversations, messages, the FTS index, the cost meter,
//! the activity rows, and the wake inbox. SQL over connections [`crate::main_db`] opens; the schema and
//! its migrations live there. Full rationale: `DETAILS.md`.

pub mod activity;
mod events;
mod inbox;
mod query;
mod rows;
mod search;
pub mod thread_line;
mod turns;
mod wake_place;

#[cfg(test)]
pub use events::append_raw_event_row;
pub use events::{ConversationEvent, TurnLimit, TurnLimitKind, TurnStats, append_event};
pub use inbox::{
    StoredInboxRow, clear_inbox, load_inbox, load_inbox_row, load_wake_refusal_streak, replace_inbox,
    save_wake_refusal_streak, upsert_inbox_row,
};
pub use query::{
    ConversationCost, ConversationDetail, ConversationRow, CostDay, CostRecord, CostSummary, StoredContent,
    StoredMessage, about_this_conversation, append_message, archive_conversation, conversation_context_usage,
    conversation_cost, conversation_last_chat_memory, conversation_last_model, cost_summary, create_conversation,
    delete_conversation, discard_conversation_if_empty, discard_conversation_keeping_cost, get_conversation, last_seq,
    list_conversations, list_messages, proactive_tokens_for_day, quiet_wakes_conversation, record_cost,
    rename_conversation, set_conversation_context_usage, set_conversation_last_chat_memory,
    set_conversation_last_model,
};
pub use search::{ConversationSearchHit, SnippetPart, sanitize_fts_query, search_conversations};
pub use turns::{TurnContext, row_and_rest_of_turn, turn_context, turn_opener_at};
pub use wake_place::WakePlace;

#[cfg(test)]
mod tests;
