//! A tool as a model meets it: what's declared to it, and what a call answers. Plain data; the call
//! itself (`AgentToolCall`) carries a provider's reasoning state, so it lives with the assistant's
//! message model (`agent::llm::types`).

use serde::{Deserialize, Serialize};

use super::ToolId;

/// A tool the agent declares to the provider. Built from a [`ToolId`] plus its
/// description and JSON schema. NEVER emitted with `strict: true` (
/// OpenAI strict mode also demands all-required, which genai does not enforce, so
/// an optional prop 400s); the genai mapping leaves strict unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDeclaration {
    pub name: ToolId,
    pub description: String,
    pub schema: serde_json::Value,
}

/// The result of executing a tool, fed back to the model. `elided` records that
/// the runtime collapsed this result to a stub for the context budget; the
/// content already reflects the elision when set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolResult {
    pub call_id: String,
    pub content: serde_json::Value,
    pub elided: bool,
}

impl AgentToolResult {
    /// True when this is a real answer rather than a refusal or a handler problem. Reads OUR
    /// OWN typed result keys (`available` / `problem`), never external wording.
    ///
    /// It lives on the type, not with any one caller, because four of them now judge the same
    /// question: the turn loop (whether to record a failed call), the wake watcher (whether a
    /// proposal landed), the repeat breaker's contract, and the tools view (whether to stamp a
    /// propose refusal's `readyForReview: false`). A second copy of these key names is a second
    /// thing to forget when a result shape grows.
    pub fn reports_a_problem(&self) -> bool {
        let refused = self.content.get("available") == Some(&serde_json::Value::Bool(false));
        refused || self.content.get("problem").is_some()
    }
}
