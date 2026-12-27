//! The `ai_search` tool: a natural-language query, translated by the configured model into a
//! structured search, then run exactly like `search` (`cmdr_agent_tools::read`).
//!
//! `search` itself lives in `cmdr-agent-tools` (#1993, M4); `ai_search` stays here because it
//! calls the model. It reaches the run and the shaping through the crate's `run_search` and
//! `shape_ai_search`, so the two tools answer with one typed result and one set of rules about its
//! counts and its coverage.

use crate::from_app::{from_app, log_error};
use std::time::Duration;

use serde_json::Value;

use super::{ToolError, ToolResult};
use crate::refusal_tokens::{self, RefusalToken};
use cmdr_agent_tools::read::{row_limit, run_search, shape_ai_search, wait_budget};
use cmdr_agent_tools::zone::summarize_query;
use cmdr_search::run::AnswerEnding;
use cmdr_search::translate::{AiTranslateError, ManagedAiRefusal, TranslateResult};
use cmdr_search::{PatternType, SearchQuery};

/// The least time worth starting `ai_search`'s widened retry with. Below it the
/// retry would report "still walking" over ground it barely touched, which is
/// noise on top of an answer that already said it found nothing.
const FALLBACK_FLOOR: Duration = Duration::from_secs(2);

/// Build a `SearchQuery` from a `TranslateResult`, merging in caller-provided scope
/// and the LLM-suggested scope, then applying system directory exclusions.
fn build_search_query_from_translate(
    translate_result: &TranslateResult,
    scope_str: Option<&str>,
    limit: u32,
) -> SearchQuery {
    // Start with LLM-suggested scope
    let mut include_paths: Option<Vec<String>> = translate_result.query.include_paths.clone();
    let mut exclude_dir_names: Option<Vec<String>> = translate_result.query.exclude_dir_names.clone();

    // Merge caller-provided scope (the explicit `scope` parameter from the MCP request)
    if let Some(scope) = scope_str {
        let parsed = cmdr_search::query::parse_scope(
            scope,
            cmdr_fs::tilde::home_folder().as_deref(),
            cmdr_fs::app_path::PathFlavor::HOST,
        );
        if !parsed.include_paths.is_empty() {
            include_paths.get_or_insert_with(Vec::new).extend(parsed.include_paths);
        }
        if !parsed.exclude_patterns.is_empty() {
            exclude_dir_names
                .get_or_insert_with(Vec::new)
                .extend(parsed.exclude_patterns);
        }
    }

    SearchQuery {
        name_pattern: translate_result.query.name_pattern.clone(),
        pattern_type: if translate_result.query.pattern_type == "regex" {
            PatternType::Regex
        } else {
            PatternType::Glob
        },
        min_size: translate_result.query.min_size,
        max_size: translate_result.query.max_size,
        modified_after: translate_result.query.modified_after,
        modified_before: translate_result.query.modified_before,
        is_directory: translate_result.query.is_directory,
        include_path_ids: None,
        tags: translate_result.query.tags.clone(),
        count_only: false,
        skip_index: false,
        include_paths,
        exclude_dir_names,
        limit,
        case_sensitive: translate_result.query.case_sensitive,
        exclude_system_dirs: translate_result.query.exclude_system_dirs,
        // The AI translator shapes filters, not ordering: an ai_search answer is
        // ranked by relevance like the dialog's.
        sort_by: None,
    }
}

/// The token for the managed-policy rule that refused. The rule is always set when the kind is
/// `Managed`; the fallback names the policy itself.
fn managed_ai_token(rule: Option<ManagedAiRefusal>) -> RefusalToken {
    match rule {
        Some(ManagedAiRefusal::AiOff) => refusal_tokens::AI_OFF,
        Some(ManagedAiRefusal::CloudAiOff) => refusal_tokens::CLOUD_AI_OFF,
        Some(ManagedAiRefusal::HostNotAllowed) => refusal_tokens::HOST_NOT_ALLOWED,
        None => refusal_tokens::MANAGED_BY_ORGANIZATION,
    }
}

/// The tool error for a translate refusal, chosen by the TYPED kind (no string-matching): the
/// not-set-up and not-allowed cases get a clear, actionable message instead of the
/// error-copy-rule-banned "failed".
fn translate_refusal(e: &AiTranslateError) -> ToolError {
    use cmdr_search::translate::AiTranslateErrorKind as K;
    match e.kind {
        K::Off | K::NotConfigured => ToolError::invalid_params(format!(
            "AI isn't set up yet. Configure an AI provider in {} > AI, then run ai_search again.",
            (from_app().window.settings_name)()
        )),
        // Only the user can allow it, in the app: an MCP client can't flip this switch.
        K::NoCloudConsent => ToolError::refused(
            refusal_tokens::CLOUD_AI_NOT_ALLOWED,
            "Cloud AI isn't allowed in Cmdr's settings.",
        ),
        // The organization's policy: nobody in the app can change it, so the client gets the
        // rule's own name to tell the user.
        K::Managed => ToolError::refused(
            managed_ai_token(e.managed),
            "Your organization's policy doesn't allow this AI request.",
        ),
        // Nobody waiting here switched it off, so the client hears why there's no answer.
        K::Stopped => ToolError::refused(
            refusal_tokens::CANCELLED,
            "Cloud AI was turned off or restricted while this search was being translated, so nothing was searched.",
        ),
        _ => ToolError::internal(format!("AI search couldn't run: {}", e.message)),
    }
}

/// Execute the `ai_search` tool.
///
/// Single-pass flow: translate natural language → structured query → search.
pub async fn execute_ai_search<R: tauri::Runtime>(app: &tauri::AppHandle<R>, params: &Value) -> ToolResult {
    let natural_query = params.get("query").and_then(|v| v.as_str()).ok_or_else(|| {
        log::warn!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: missing 'query' parameter, returning error");
        ToolError::invalid_params("Missing 'query' parameter")
    })?;
    let limit = row_limit(params.get("limit").and_then(Value::as_u64));
    let scope_str = params.get("scope").and_then(|v| v.as_str());
    let total_t = std::time::Instant::now();
    log::info!(
        target: "cmdr_lib::tools::actions::search", "MCP ai_search: handler entered, query ({} chars), limit={limit}, scope: {}",
        natural_query.chars().count(),
        scope_str.map_or_else(|| "none".to_string(), |scope| format!("path={scope:?}"))
    );

    // ── Translate query ──────────────────────────────────────────────
    log::debug!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: calling translate_search_query");
    let t = std::time::Instant::now();
    let translate_result = match (from_app().translate)(natural_query.to_string()).await {
        Ok(tr) => {
            log::info!(
                target: "cmdr_lib::tools::actions::search", "MCP ai_search: translate_search_query succeeded in {:.1}s",
                t.elapsed().as_secs_f64()
            );
            tr
        }
        Err(e) => {
            log::warn!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: translate returned {:?}: {e}", e.kind);
            return Err(translate_refusal(&e));
        }
    };

    let query = build_search_query_from_translate(&translate_result, scope_str, limit);
    // allowed-log-private: the helper logs the query's shape, never its words
    log::info!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: translated to {}", translated_query_for_log(&query));

    // One budget for the whole call, however many searches it takes: the caller
    // is waiting on ONE tool call, and a fallback that got its own full budget
    // could double the wait it asked for.
    let budget = wait_budget(params.get("maxWaitSeconds").and_then(Value::as_u64));
    let host = crate::hosted::host(app);
    let deadline = std::time::Instant::now() + budget;

    log::debug!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: running search...");
    let t = std::time::Instant::now();
    let searched = run_search(&host, query.clone(), budget)
        .await
        .map_err(crate::hosted::tool_error)
        .inspect_err(|e| {
            // allowed-log-private: a `ToolError`'s agent-facing `String`, no typed value left to mark
            log_error!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: the search couldn't run: {}", e.message);
        })?;
    log::info!(
        target: "cmdr_lib::tools::actions::search", "MCP ai_search: search completed in {:.1}s, {} results (match_count={})",
        t.elapsed().as_secs_f64(),
        searched.answer.entries.len(),
        searched.answer.match_count
    );

    // ── Fallback: if 0 results and the LLM suggested searchPaths, retry without them ──
    // Only once the first run SETTLED: a run still walking hasn't finished
    // answering, so widening the scope on it would trade a partial answer for a
    // second walk over even more ground.
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let (searched, query) = if searched.answer.match_count == 0
        && matches!(searched.answer.ending, AnswerEnding::Settled(_))
        && remaining >= FALLBACK_FLOOR
        && translate_result
            .query
            .include_paths
            .as_ref()
            .is_some_and(|p| !p.is_empty())
    {
        log::info!(
            target: "cmdr_lib::tools::actions::search", "MCP ai_search: returned 0 results with {}, retrying full-drive search",
            // allowed-log-private: the helper logs the query's shape, never its words
            translated_query_for_log(&query)
        );
        let mut fallback_query = query;
        fallback_query.include_paths = None;
        fallback_query.include_path_ids = None;
        let t = std::time::Instant::now();
        let searched = run_search(&host, fallback_query.clone(), remaining)
            .await
            .map_err(crate::hosted::tool_error)
            .inspect_err(|e| {
                // allowed-log-private: a `ToolError`'s agent-facing `String`, no typed value left to mark
                log_error!(target: "cmdr_lib::tools::actions::search", "MCP ai_search: the fallback search couldn't run: {}", e.message);
            })?;
        log::info!(
            target: "cmdr_lib::tools::actions::search", "MCP ai_search: fallback full-drive search completed in {:.1}s, {} results",
            t.elapsed().as_secs_f64(),
            searched.answer.match_count
        );
        (searched, fallback_query)
    } else {
        (searched, query)
    };

    let match_count = searched.answer.match_count;
    let returned = searched.answer.entries.len();
    let result = shape_ai_search(
        &host,
        searched,
        translate_result.query.exclude_system_dirs != Some(false),
        translate_result.caveat.as_deref(),
        summarize_query(&query),
    );
    log::info!(
        target: "cmdr_lib::tools::actions::search", "MCP ai_search: completed in {:.1}s, returned={returned}, matched={match_count}",
        total_t.elapsed().as_secs_f64(),
    );
    crate::hosted::tool_result(result)
}

/// A translated query for the log: its shape and a scope the report redactor tokenizes, never
/// the pattern text, which is the user's own words (`search::summarize_query_for_diagnostics`).
fn translated_query_for_log(query: &SearchQuery) -> String {
    cmdr_search::query::summarize_query_for_diagnostics(query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// "PDFs tagged red" from an agent has to filter by the tag, as the dialog's own AI search does.
    #[test]
    fn the_tags_the_translator_named_reach_the_search() {
        use cmdr_search::translate::{TranslateDisplay, TranslatedQuery};
        let translated = TranslateResult {
            query: TranslatedQuery {
                name_pattern: None,
                pattern_type: "glob".to_string(),
                min_size: None,
                max_size: None,
                modified_after: None,
                modified_before: None,
                is_directory: None,
                include_paths: None,
                exclude_dir_names: None,
                case_sensitive: None,
                exclude_system_dirs: None,
                tags: vec!["red".to_string(), "urgent".to_string()],
            },
            display: TranslateDisplay {
                name_pattern: None,
                pattern_type: None,
                min_size: None,
                max_size: None,
                modified_after: None,
                modified_before: None,
                is_directory: None,
                include_paths: None,
                exclude_dir_names: None,
                case_sensitive: None,
            },
            caveat: None,
            label: None,
        };
        assert_eq!(
            build_search_query_from_translate(&translated, None, 10).tags,
            ["red", "urgent"]
        );
    }

    /// The translated query's words are the user's own; the log carries its shape and a scope
    /// the report redactor tokenizes, never the pattern text.
    #[test]
    fn the_translated_query_logs_its_shape_not_its_words() {
        let query: SearchQuery = serde_json::from_value(json!({
            "namePattern": "*test person medical*",
            "includePaths": ["/srv/data/Test"],
            "minSize": null, "maxSize": null, "modifiedAfter": null, "modifiedBefore": null, "isDirectory": null
        }))
        .expect("valid query");
        let line = translated_query_for_log(&query);
        assert!(!line.contains("person") && !line.contains("medical"), "{line}");
        assert!(line.starts_with("pattern=glob(21 chars)"), "{line}");
        assert!(
            line.contains(r#"path="/srv/data/Test""#),
            "the scope stays tokenizable: {line}"
        );
    }

    /// An MCP client can't flip the cloud AI switch, so it gets a typed answer it can act on
    /// (tell the user) rather than a sentence to parse.
    #[test]
    fn a_missing_cloud_consent_is_a_typed_refusal_for_the_client() {
        use cmdr_search::translate::AiTranslateErrorKind;
        let err = translate_refusal(&AiTranslateError::new(AiTranslateErrorKind::NoCloudConsent, "detail"));
        assert_eq!(err.code, ToolError::invalid_params("").code);
        assert_eq!(err.data, Some(json!({ "refusal": "cloudAiNotAllowed" })));
    }

    /// A client's `ai_search` that cloud AI went off under ends as a typed stop, never as a fault.
    #[test]
    fn a_translation_stopped_midway_is_a_typed_refusal_for_the_client() {
        use cmdr_search::translate::AiTranslateErrorKind;
        let err = translate_refusal(&AiTranslateError::new(AiTranslateErrorKind::Stopped, "detail"));
        assert_eq!(err.data, Some(json!({ "refusal": "cancelled" })));
    }

    /// The organization's policy reaches an MCP client as the refusal's own name, so a client can
    /// tell the user why, and that nobody in the app can change it.
    #[test]
    fn a_managed_rules_token_is_its_serde_name() {
        for rule in [
            ManagedAiRefusal::AiOff,
            ManagedAiRefusal::CloudAiOff,
            ManagedAiRefusal::HostNotAllowed,
        ] {
            let serde_name = serde_json::to_value(rule).expect("the rule serializes");
            assert_eq!(
                serde_name.as_str(),
                Some(managed_ai_token(Some(rule)).as_str()),
                "for {rule:?}"
            );
        }
    }

    #[test]
    fn a_managed_refusal_is_typed_by_its_rule() {
        for (refusal, reason) in [
            (ManagedAiRefusal::AiOff, "aiOff"),
            (ManagedAiRefusal::CloudAiOff, "cloudAiOff"),
            (ManagedAiRefusal::HostNotAllowed, "hostNotAllowed"),
        ] {
            let err = translate_refusal(&AiTranslateError::from_refusal(refusal));
            assert_eq!(err.code, ToolError::invalid_params("").code);
            assert_eq!(err.data, Some(json!({ "refusal": reason })));
        }
    }
}
