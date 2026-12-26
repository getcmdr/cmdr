//! Shared orchestration for the AI "translate" commands (drive search and
//! selection). The two pipelines keep their own prompts and response parsers;
//! what's shared here is everything around the chat call: the backend and its
//! gates, stopping it when cloud AI goes off, the empty-response retry, timing,
//! and the typed [`AiTranslateError`].

use genai::chat::ChatOptions;
use tauri::{AppHandle, Runtime};

use super::client::{self, AiBackend};
use super::llm_log::LlmLogContext;
use super::stream_registry::CallRegistration;
use super::{AiTranslateError, AiTranslateErrorKind, manager};

/// Which feature translates, and what that decides.
pub enum Translation {
    Search,
    Selection,
}

impl Translation {
    /// Names the caller in the logs.
    fn label(&self) -> &'static str {
        match self {
            Self::Search => "AI search",
            Self::Selection => "AI selection",
        }
    }

    /// The backend for ONE request, past the managed policy and cloud consent as they are now.
    fn backend<R: Runtime>(&self, app: &AppHandle<R>) -> Result<AiBackend, AiTranslateError> {
        let (cloud_only, log_context) = match self {
            Self::Search => (false, LlmLogContext::translate_search()),
            Self::Selection => (true, LlmLogContext::translate_selection()),
        };
        Ok(manager::resolve_translate_backend(app, cloud_only)?.with_log_context(log_context))
    }

    /// What a translation that was out and may not go on answers. The organization's rule is named,
    /// since nobody here can change it. Everything else is the person's own doing: [`Stopped`], which
    /// the dialogs take without a word.
    ///
    /// [`Stopped`]: AiTranslateErrorKind::Stopped
    fn ended<R: Runtime>(&self, app: &AppHandle<R>) -> AiTranslateError {
        match self.backend(app) {
            Err(refused) if refused.kind == AiTranslateErrorKind::Managed => refused,
            _ => AiTranslateError::new(
                AiTranslateErrorKind::Stopped,
                "Cloud AI was turned off or restricted while the translation was out.",
            ),
        }
    }
}

/// Runs one translate-style chat completion.
///
/// Resolves the backend, fires the request through [`client::chat_completion_with_empty_retry`], and
/// logs timing. The caller supplies the (pipeline-specific) system prompt, user query, and chat
/// options, and parses the returned raw response itself.
///
/// ❗ Registered BEFORE the backend's gates, so cloud AI going off at any moment after them drops the
/// request, and the retry resolves its own backend: consent is asked for again right before it.
pub async fn translate_once<R: Runtime>(
    app: &AppHandle<R>,
    translation: Translation,
    system_prompt: &str,
    user_query: &str,
    options: &ChatOptions,
) -> Result<String, AiTranslateError> {
    let call = CallRegistration::new();
    let backend = translation.backend(app)?;
    let label = translation.label();
    let t0 = std::time::Instant::now();

    let ask_again = || {
        if call.is_stopped() {
            return Err(translation.ended(app));
        }
        translation.backend(app).map_err(|_| translation.ended(app))
    };
    let request = client::chat_completion_with_empty_retry(&backend, system_prompt, user_query, options, ask_again);
    let answer = match call.unless_stopped(request).await {
        Some(answer) => answer,
        None => Err(translation.ended(app)),
    };

    match &answer {
        // No raw-response line: the reply restates the user's words (search keywords, a selection
        // pattern), and debug lines reach error reports. The length is all the log carries.
        Ok(response) => log::info!(
            target: "ai::translate",
            // allowed-log-private: `label` names the calling pipeline (`"AI search"`), not a user value
            "{label}: chat_completion returned {} chars in {:.1}s",
            response.len(),
            t0.elapsed().as_secs_f64()
        ),
        Err(e) if e.kind == AiTranslateErrorKind::Stopped => log::info!(
            target: "ai::translate",
            // allowed-log-private: `label` names the calling pipeline (`"AI search"`), not a user value
            "{label}: stopped after {:.1}s, cloud AI was turned off or restricted",
            t0.elapsed().as_secs_f64()
        ),
        Err(e) => log::warn!(
            target: "ai::translate",
            // allowed-log-private: `label` names the calling pipeline (`"AI search"`), not a user value
            "{label}: chat_completion failed after {:.1}s for a {}-char query: {e}",
            t0.elapsed().as_secs_f64(),
            user_query.chars().count()
        ),
    }
    answer
}
