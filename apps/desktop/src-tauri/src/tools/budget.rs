//! How large one tool result may be: the tools' own rule, the same for every caller, since a handler
//! doesn't know who asked. How large a whole prompt may get is `agent::chat::budget`'s. The estimator
//! both measure with is `cmdr_agent_tools`' (`estimate_tokens_str`).

use cmdr_agent_tools::estimate_tokens_str;
use serde_json::Value;

/// The most estimated tokens ONE tool result may spend on its items: half of the smallest prompt
/// budget a chat runs on (`agent::chat::budget::DEFAULT_PROMPT_TOKEN_BUDGET`, which holds the two
/// together at compile time). A result at the ceiling still leaves the conversation around it room to
/// fit.
///
/// Deliberately NOT derived from a turn's resolved budget: `agent::chat::budget`'s header says why the
/// asymmetry is load-bearing.
///
/// A tool over the ceiling returns FEWER items plus `returned` / `total` / `truncated: true`, never a
/// silent cut: see [`fit_to_result_budget`](super::fit_to_result_budget).
pub const MAX_TOOL_RESULT_TOKENS: usize = 8_000;

/// Estimate a JSON value's token size as the model would read it (serialized form).
pub fn estimate_tokens_of_value(value: &Value) -> usize {
    estimate_tokens_str(&value.to_string())
}
