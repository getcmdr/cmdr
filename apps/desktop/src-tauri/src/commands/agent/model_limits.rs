//! What Settings › AI shows under the model picker: a model's window, its longest reply, and the Effort
//! picker's menu. What the provider reports is `ai::model_capabilities`'; what fills its gaps, and what
//! Effort may offer, is the chat's own knowledge (`agent::chat::{budget, effort}`), so the two meet here.

use tauri::AppHandle;

use crate::agent::chat::budget::{WindowSource, known_window};
use crate::agent::chat::effort::{EffortLevel, KnowledgeSource, effort_options};
use crate::agent::chat::session::cloud_provider_tag;
use crate::agent::llm::types::ProviderTag;
use crate::ai::model_capabilities::{self, ModelCapabilities};

/// Where the window Settings › AI shows came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AiModelLimitsSource {
    /// The provider's own model list.
    Provider,
    /// Cmdr's built-in table: a verified floor that may have aged.
    BuiltInTable,
}

/// What Settings › AI shows under the model picker.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AiModelLimits {
    /// `None` when nothing knows the window, so the UI shows nothing rather than a guess.
    pub context_window_tokens: Option<u32>,
    /// Only ever the provider's figure: the table doesn't guess it.
    pub max_output_tokens: Option<u32>,
    pub source: Option<AiModelLimitsSource>,
    /// What the Effort picker may offer for this model (`agent::chat::effort::effort_options`).
    pub effort: AiEffortOptions,
}

/// One effort level the picker offers, cheapest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AiEffortLevel {
    Low,
    Medium,
    High,
    Max,
}

/// The Effort picker's menu for one model. The UI stores the pick in `ai.reasoningEfforts` as
/// `"recommended"` or a level's camelCase name; the backend maps a pick the model can't take to
/// the nearest one it can, so this menu is a courtesy, never the guard. There's no Off: thinking
/// stays on for users, and a stored `"off"` from an older build reads as Recommended.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AiEffortOptions {
    /// Whether the model reasons: `false` hides the picker, `None` means nothing knows (the
    /// picker then offers Recommended alone).
    pub reasons: Option<bool>,
    pub levels: Vec<AiEffortLevel>,
    /// What Recommended amounts to, when anything knows; `None` while the provider decides
    /// per request.
    pub recommended: Option<AiEffortLevel>,
    /// Where the levels came from: the provider's list, or Cmdr's built-in table.
    pub source: Option<AiModelLimitsSource>,
}

/// The window and longest reply of `model` on the provider being set up, for Settings › AI.
/// Reads the cache, falling back to the budget's family table. A stale catalog for a TRUSTED
/// endpoint refreshes in the background; an endpoint being typed waits for the connection check.
/// `AiModelCapabilitiesChanged` says when to ask again.
#[tauri::command]
#[specta::specta]
pub fn get_ai_model_limits(app: AppHandle, provider_id: String, base_url: String, model: String) -> AiModelLimits {
    model_capabilities::refresh(&app, &provider_id, &base_url);
    let reported = model_capabilities::lookup(&provider_id, &base_url, &model);
    limits_for(&model, reported.as_ref())
}

fn limits_for(model: &str, reported: Option<&ModelCapabilities>) -> AiModelLimits {
    let reported_window = reported.and_then(|c| c.context_window_tokens);
    let provider = cloud_provider_tag(model);
    let window = known_window(provider, model, 0, reported_window.map(|t| t as usize));
    AiModelLimits {
        context_window_tokens: window.and_then(|w| u32::try_from(w.tokens).ok()),
        max_output_tokens: reported.and_then(|c| c.max_output_tokens),
        source: window.map(|w| match w.source {
            WindowSource::Provider => AiModelLimitsSource::Provider,
            WindowSource::FamilyTable | WindowSource::LocalServer => AiModelLimitsSource::BuiltInTable,
        }),
        effort: effort_view(provider, model, reported),
    }
}

fn effort_view(provider: ProviderTag, model: &str, reported: Option<&ModelCapabilities>) -> AiEffortOptions {
    let level = |level: EffortLevel| match level {
        EffortLevel::Low => AiEffortLevel::Low,
        EffortLevel::Medium => AiEffortLevel::Medium,
        EffortLevel::High => AiEffortLevel::High,
        EffortLevel::Max => AiEffortLevel::Max,
    };
    let options = effort_options(provider, model, reported.map(|c| &c.reasoning));
    AiEffortOptions {
        reasons: options.reasons,
        levels: options.levels.into_iter().map(level).collect(),
        recommended: options.recommended.map(level),
        source: options.source.map(|source| match source {
            KnowledgeSource::Provider => AiModelLimitsSource::Provider,
            KnowledgeSource::BuiltIn => AiModelLimitsSource::BuiltInTable,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_shows_the_providers_window_or_the_tables_guess() {
        let reported = ModelCapabilities {
            context_window_tokens: Some(1_000_000),
            max_output_tokens: Some(128_000),
            ..ModelCapabilities::default()
        };
        let from_provider = limits_for("claude-sonnet-4-5", Some(&reported));
        assert_eq!(from_provider.context_window_tokens, Some(1_000_000));
        assert_eq!(from_provider.max_output_tokens, Some(128_000));
        assert_eq!(from_provider.source, Some(AiModelLimitsSource::Provider));

        let from_table = limits_for("gpt-4o-mini", None);
        assert_eq!(from_table.context_window_tokens, Some(128_000));
        assert_eq!(from_table.max_output_tokens, None, "the table never guesses the reply");
        assert_eq!(from_table.source, Some(AiModelLimitsSource::BuiltInTable));

        let unknown = limits_for("llama3.2", None);
        assert_eq!((unknown.context_window_tokens, unknown.source), (None, None));
    }
}
