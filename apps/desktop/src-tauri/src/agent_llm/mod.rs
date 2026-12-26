//! The assistant's model over the AI service the person set up: `ai`'s backend as an
//! [`AgentLlm`](crate::agent::llm::AgentLlm). It sits above both, since `ai` alone builds a backend (it asks the policy
//! and the consent there) and `agent` names nothing of the app.
//!
//! `host_wiring/agent/` hands it to the assistant. Depth: `DETAILS.md`.

pub(crate) mod genai_impl;

#[cfg(test)]
mod leak_test;
#[cfg(test)]
mod live_smoke_test;

use crate::agent::chat::effort::{ModelReport, ReasoningReport};
use crate::ai::model_capabilities::ModelCapabilities;

/// What the service's own list says about a model, in the assistant's words.
pub(crate) fn report_of(capabilities: ModelCapabilities) -> ModelReport {
    let reasoning = capabilities.reasoning;
    ModelReport {
        context_window_tokens: capabilities.context_window_tokens,
        max_output_tokens: capabilities.max_output_tokens,
        reasoning: ReasoningReport {
            supported: reasoning.supported,
            mandatory: reasoning.mandatory,
            effort_levels: reasoning.effort_levels,
            default_effort: reasoning.default_effort,
            thinking_modes: reasoning.thinking_modes,
        },
    }
}
