//! Whose reasoning a blob holds, and what's inside it. `../DETAILS.md` § Reasoning round-trip.

use genai::ModelIden;

use super::provider_tag_for;
use crate::agent::llm::types::{AgentPart, ProviderTag, ReasoningState};

/// The model a reasoning blob came from, and the model a request goes to. Reasoning replays
/// only to the model that produced it: a signature is a provider's own continuation token, so
/// an Anthropic signature sent to OpenAI as `encrypted_content` (or one Claude's to another)
/// is a 400, and DeepSeek's `reasoning_content` would 422 on Mistral. A thread that switches
/// model mid-way drops the old model's reasoning, which every provider accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReasoningOrigin {
    pub(super) provider: ProviderTag,
    /// The genai adapter, lowercase (`anthropic`, `deepseek`, `openai_resp`, …).
    pub(super) adapter: &'static str,
    /// The bare model name, without a genai namespace.
    pub(super) model: String,
    /// Whether a chat-completions endpoint takes reasoning text back (`AiBackend::
    /// replays_chat_reasoning`): Groq 400s on it, DeepSeek 400s without it. Not part of the
    /// stamp, since it's the endpoint's rule, not the reasoning's.
    pub(super) chat_reasoning: bool,
}

impl ReasoningOrigin {
    pub(super) fn of(model: &ModelIden) -> Self {
        Self {
            provider: provider_tag_for(model.adapter_kind),
            adapter: model.adapter_kind.as_lower_str(),
            model: model.model_name.namespace_and_name().1.to_string(),
            chat_reasoning: false,
        }
    }

    pub(super) fn with_chat_reasoning(mut self, replays: bool) -> Self {
        self.chat_reasoning = replays;
        self
    }

    /// Whether this endpoint gets reasoning back at all. The native protocols always do; a
    /// chat-completions one only when it's known to take it.
    pub(super) fn takes_reasoning(&self) -> bool {
        self.provider != ProviderTag::OpenAi || self.chat_reasoning
    }

    pub(super) fn stamp(&self) -> serde_json::Value {
        serde_json::json!({ "adapter": self.adapter, "model": self.model })
    }

    /// `blob` stamped with this origin.
    pub(super) fn reasoning_state(&self, mut blob: serde_json::Value) -> ReasoningState {
        if let Some(map) = blob.as_object_mut() {
            map.insert(ORIGIN_KEY.to_string(), self.stamp());
        }
        ReasoningState {
            provider: self.provider,
            blob,
        }
    }

    pub(super) fn reasoning_part(&self, blob: serde_json::Value) -> AgentPart {
        AgentPart::Reasoning(self.reasoning_state(blob))
    }

    /// Whether `state` may ride a request to this origin's model. A blob stored before the
    /// stamp existed carries only its provider family, so it replays within that family, as
    /// it always did.
    pub(super) fn may_replay(&self, state: &ReasoningState) -> bool {
        if !self.takes_reasoning() {
            return false;
        }
        match state.blob.get(ORIGIN_KEY) {
            Some(stamp) => *stamp == self.stamp(),
            None => state.provider == self.provider,
        }
    }
}

/// The reasoning blob is opaque outside the genai impl; these keys are its whole vocabulary.
/// Each blob holds ONE reasoning part, in the position it came: `thought_signatures` (a
/// signature: Anthropic's thinking-block half, OpenAI Responses `encrypted_content`, Gemini's
/// `thoughtSignature`), `reasoning_content` (reasoning text: Anthropic's thinking-block half,
/// chat-completions `reasoning_content`), or `custom` (a provider block genai keeps whole:
/// Anthropic `redacted_thinking`, OpenRouter `reasoning_details`), plus the `origin` stamp.
pub(super) const ORIGIN_KEY: &str = "origin";

pub(super) fn thought_signatures_blob(signatures: Vec<String>) -> serde_json::Value {
    serde_json::json!({ "thought_signatures": signatures })
}

pub(super) fn reasoning_content_blob(reasoning: String) -> serde_json::Value {
    serde_json::json!({ "reasoning_content": reasoning })
}

pub(super) fn custom_blob(data: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "custom": data })
}

pub(super) fn blob_custom(blob: &serde_json::Value) -> Option<serde_json::Value> {
    blob.get("custom").cloned()
}

pub(super) fn blob_thought_signatures(blob: &serde_json::Value) -> Option<Vec<String>> {
    let array = blob.get("thought_signatures")?.as_array()?;
    if array.is_empty() {
        return None;
    }
    Some(
        array
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect(),
    )
}

pub(super) fn blob_reasoning_content(blob: &serde_json::Value) -> Option<String> {
    blob.get("reasoning_content")?.as_str().map(str::to_string)
}
