//! Real-API smoke test against Groq (OpenAI-compatible, free tier). The cheapest of the
//! real-provider gates: it exercises OUR `AiBackend::remote` + `chat_completion` code against
//! a live OpenAI-compatible endpoint, so a regression in adapter routing, auth, or response
//! parsing fails here instead of silently in production (the wiremock tests can't catch a
//! real-API contract drift, and they can't catch a provider retiring a model either).
//!
//! `#[ignore]`-gated: needs a valid `GROQ_API_KEY`. The `groq-smoke` check in the Go check
//! runner resolves the key (env var, else the sops `secret` helper) and runs this with
//! `--run-ignored only`, skipping cleanly when no key is available (contributors without a
//! key, CI without the secret).
//!
//! Endpoint and model id live in `smoke_providers.rs`, not here.
//!
//! Run manually:
//! ```sh
//! GROQ_API_KEY=$(secret GROQ_API_KEY) \
//!   cargo nextest run --lib --run-ignored only ai::client_real_groq_test
//! ```

use genai::chat::ChatOptions;

use super::client::{AiBackend, AiError, chat_completion_with_empty_retry};
use super::smoke_providers::{GROQ, api_key, expect_ok};

#[tokio::test]
#[ignore = "real API call: set GROQ_API_KEY to run"]
async fn smoke_groq_translate_shaped_completion() {
    let backend = AiBackend::remote_for_tests(api_key(&GROQ), GROQ.base_url.to_string(), GROQ.model.to_string());

    // Mirror the translate commands' option shape (temperature + capped tokens + the
    // empty-retry wrapper), so this exercises the same path Search/Selection use. Keep the 300
    // tokens equal to theirs: every Groq production chat model reasons, and reasoning eats the
    // budget before any text appears, so an empty answer here is one users get too. The fix for
    // that is `adjust_for_short_answer`'s low effort, ❌ not a bigger budget in this test.
    let options = ChatOptions::default()
        .with_temperature(0.3)
        .with_max_tokens(300)
        .with_top_p(0.9);

    let system = "You output one line in the form `keyword: value`. No prose.";
    let user = "files named report from last week";

    let response = expect_ok(
        &GROQ,
        GROQ.model,
        chat_completion_with_empty_retry(&backend, system, user, &options, || Ok::<_, AiError>(&backend)).await,
    );

    assert!(
        !response.trim().is_empty(),
        "Groq returned an empty completion: {response:?}"
    );
}
