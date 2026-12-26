//! What a translation answers: the structured query, or typed why there's none. The app calls the
//! model (`ai/search_translation.rs`).

use serde::{Deserialize, Serialize};

use super::{TranslateDisplay, TranslatedQuery};

/// Why the policy refused an AI request. Produced only by the app's `ManagedPolicy::ai_destination`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ManagedAiRefusal {
    /// `DisableAI`: no AI at all, local included.
    AiOff,
    /// `DisableCloudAI`, or an empty `AllowedCloudAIHosts`: on-device only.
    CloudAiOff,
    /// The request's host isn't in `AllowedCloudAIHosts`.
    HostNotAllowed,
}

/// Coarse, frontend-branchable classification of an AI translation failure.
///
/// Keep in lockstep with the `AiErrorKind` switch in
/// `apps/desktop/src/lib/ai/translate-error-toast.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AiTranslateErrorKind {
    /// AI is turned off (`provider = "off"`).
    Off,
    /// Cloud AI is picked but the user hasn't allowed it in Settings > AI.
    NoCloudConsent,
    /// Provider is selected but not usable yet (no key, local server down, wrong provider).
    NotConfigured,
    /// The provider rejected the API key (HTTP 401 / 403).
    AuthFailed,
    /// The provider is rate-limiting requests or the account is out of quota (HTTP 429).
    RateLimited,
    /// The request timed out.
    Timeout,
    /// Couldn't reach the provider (DNS / connection refused).
    Unavailable,
    /// The model returned no usable text (often a reasoning model burning the token budget).
    EmptyResponse,
    /// The provider returned some other HTTP error or otherwise misbehaved.
    ServerError,
    /// Couldn't parse the provider's response.
    ParseError,
    /// The configured provider value isn't recognized.
    UnknownProvider,
    /// The organization's managed policy refuses this AI request. [`AiTranslateError::managed`]
    /// says which rule.
    Managed,
    /// Cloud AI was turned off (or the policy narrowed) while the translation was out, so it was
    /// dropped. The person did that themselves: the dialogs go back to normal and say nothing.
    Stopped,
}

/// Typed error returned by `translate_search_query` / `translate_selection_query`.
///
/// `message` is a human-readable detail string for logs and the toast's secondary line; the
/// frontend chooses the headline + tone from `kind`, never by parsing `message`.
#[derive(Debug, Clone, Serialize, specta::Type, thiserror::Error)]
#[error("{kind:?}: {message}")]
#[serde(rename_all = "camelCase")]
pub struct AiTranslateError {
    pub kind: AiTranslateErrorKind,
    pub message: String,
    /// Which managed-policy rule refused, set exactly when `kind` is `Managed`.
    pub managed: Option<ManagedAiRefusal>,
}

impl AiTranslateError {
    pub fn new(kind: AiTranslateErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            managed: None,
        }
    }

    /// The organization's policy refused the request.
    pub fn from_refusal(refusal: ManagedAiRefusal) -> Self {
        Self {
            kind: AiTranslateErrorKind::Managed,
            message: format!("Refused by the organization's policy ({refusal:?})"),
            managed: Some(refusal),
        }
    }
}

/// Human-readable field values returned alongside the structured query.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TranslateResult {
    pub query: TranslatedQuery,
    pub display: TranslateDisplay,
    pub caveat: Option<String>,
    /// Short, breadcrumb-friendly title for this search (max 40 chars, sentence
    /// case). The LLM produces it; the frontend stores it on the snapshot and
    /// renders it in the search-results pane breadcrumb. `None` when the LLM
    /// omitted the label or the fallback path ran (raw-keywords retry); the
    /// frontend falls back to the original natural-language prompt.
    pub label: Option<String>,
}
