//! AI search: a person's (or an agent's) sentence as search filters. One pass over the configured
//! model, for the dialog (`commands::search`) and the `ai_search` tool alike. The prompt and the
//! builders are `crate::search::ai`'s; the reply's parser is `cmdr_search::translate`'s.

use cmdr_search::translate::{self, TranslateDisplay, TranslatedQuery};
use genai::chat::ChatOptions;
use serde::Serialize;

use super::llm_log::LlmLogContext;
use super::manager;
use super::translate::translate_once;
use super::translate_error::AiTranslateError;
use crate::search::ai;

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

/// `commands::search::translate_search_query` for any runtime: the MCP `ai_search` tool drives the same cloud
/// call, so it resolves the backend (and so the cloud consent gate) the same way.
pub async fn translate_search_query_with<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    natural_query: String,
    current_type: Option<bool>,
) -> Result<TranslateResult, AiTranslateError> {
    let backend = manager::resolve_translate_backend(app, false)?.with_log_context(LlmLogContext::translate_search());
    let system_prompt = ai::classification_prompt(current_type);

    // The query's length only, never its text: this log line can reach an error report, and a
    // natural-language query often names the user's files or projects.
    log::debug!(
        target: "cmdr_lib::commands::search",
        "AI search: classification prompt ({} chars), query ({} chars)",
        system_prompt.len(),
        natural_query.chars().count()
    );

    // 300 tokens (not 200): reasoning models spend the budget thinking before any visible
    // answer, so a tight cap returns an empty response. See ai/CLAUDE.md § reasoning-model
    // token budget.
    let options = ChatOptions::default()
        .with_temperature(0.3)
        .with_max_tokens(300)
        .with_top_p(0.9);

    let response = translate_once(&backend, &system_prompt, &natural_query, &options, "AI search").await?;

    // Parse key-value response
    let parsed = translate::parse_llm_response(&response);

    // Fallback: if parser returned nothing useful, use raw query keywords
    let parsed = if parsed.is_empty() {
        log::info!(
            target: "cmdr_lib::commands::search",
            "AI search: LLM returned empty/garbage response, falling back to raw keywords"
        );
        let fallback_kw = translate::fallback_keywords(&natural_query);
        if fallback_kw.is_empty() {
            parsed
        } else {
            translate::ParsedLlmResponse {
                keywords: Some(fallback_kw),
                ..Default::default()
            }
        }
    } else {
        parsed
    };

    // Build deterministic query
    let query = ai::search_query(&parsed);
    let display = ai::translate_display(&parsed, &query);
    let caveat = translate::generate_caveat(&parsed, &query);
    let label = translate::build_label(&parsed);
    let translated_query = translate::build_translated_query(&query);

    Ok(TranslateResult {
        query: translated_query,
        display,
        caveat,
        label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_translate_result_serialization() {
        let result = TranslateResult {
            query: TranslatedQuery {
                name_pattern: Some("*.pdf".to_string()),
                pattern_type: "glob".to_string(),
                min_size: Some(1_048_576),
                max_size: None,
                modified_after: Some(1_735_689_600),
                modified_before: None,
                is_directory: None,
                include_paths: None,
                exclude_dir_names: None,
                case_sensitive: None,
                exclude_system_dirs: None,
                tags: Vec::new(),
            },
            display: TranslateDisplay {
                name_pattern: Some("*.pdf".to_string()),
                pattern_type: Some("glob".to_string()),
                min_size: Some(1_048_576),
                max_size: None,
                modified_after: Some("2025-01-01".to_string()),
                modified_before: None,
                is_directory: None,
                include_paths: None,
                exclude_dir_names: None,
                case_sensitive: None,
            },
            caveat: None,
            label: Some("Big PDFs from 2025".to_string()),
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("namePattern"));
        assert!(json.contains("patternType"));
        assert!(json.contains("2025-01-01"));
        assert!(json.contains("\"label\":\"Big PDFs from 2025\""));
    }
}
