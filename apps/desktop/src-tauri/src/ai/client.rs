//! HTTP client for AI chat completions.
//!
//! Wraps [`genai`](https://crates.io/crates/genai), which normalizes the wire format across
//! OpenAI / OpenAI Responses / Anthropic / Gemini / xAI / Groq / DeepSeek / Ollama / etc.
//!
//! Backend constructors:
//! - [`AiBackend::local_on_demand`] (`client/local.rs`): the managed on-device server. Each request
//!   leases it first (`on_demand::acquire`), loading the model when it's unloaded, and holds the
//!   lease until the request or its stream ends, so an idle unload never cuts an answer short.
//! - [`AiBackend::local`]: forces the OpenAI adapter at a fixed `http://127.0.0.1:<port>/v1/` (tests).
//! - [`AiBackend::remote`]: BYOK. `base_url` overrides the endpoint; the adapter comes from the
//!   model name via [`remote_model_iden`] — `claude-*`/`gemini-*` keep their native protocols,
//!   `gpt-*`/`o*`/`chatgpt-*` use OpenAI (incl. the Responses-API auto-routing), and every other
//!   OpenAI-compatible provider (Groq, OpenRouter, DeepSeek, …) is forced onto OpenAI
//!   chat-completions so `genai` doesn't mis-route it to Ollama.
//!
//! Every backend knows its [`AiDestination`], and each request function asks the managed policy
//! about it on a fresh read right before sending (`managed_policy/DETAILS.md`). Remote clients
//! also refuse to follow a redirect to a host the policy refuses.

use std::sync::Arc;
use std::sync::atomic::AtomicU16;
use std::time::{Duration, Instant};

use futures_util::stream::{BoxStream, StreamExt};
use genai::adapter::AdapterKind;
use genai::chat::{ChatMessage, ChatOptions, ChatRequest, ChatRole, ChatStreamEvent, StopReason, StreamEnd};
use genai::resolver::{AuthData, Endpoint, ServiceTargetResolver};
use genai::{Client, ModelIden, ServiceTarget};
use serde_json::{Value, json};

use super::custom_headers::CloudCredentials;
use super::llm_log::{self, CallLog, Fidelity, LlmLogContext, RequestInfo, ResponseInfo};
use crate::managed_policy::AiDestination;

/// A configured AI backend ready to receive [`chat_completion`] calls.
///
/// genai's `ClientBuilder::build` fails only while building its own reqwest client; both
/// backends hand it one, so the build can't fail.
mod routing;

mod classify;
mod http;
pub(in crate::ai) use http::policy_guarded_redirects;
use http::{keyless_authorization_override, local_http_client, policy_guarded_http_client};
mod local;
pub(super) use local::held_while_streaming;
mod silent_stream;
pub(crate) use classify::map_genai_error;
#[cfg(test)]
use classify::parse_retry_after;
pub(super) use classify::provider_error_message;
#[cfg(test)]
use classify::{ai_error_for_status, provider_error_detail};
pub(crate) use silent_stream::SilentStreamProbe;

#[cfg(test)]
use routing::is_openai_chat_reasoning_model;
use routing::{
    adjust_for_model, adjust_for_short_answer, remote_model_iden, replays_chat_reasoning_for_host,
    wants_top_level_cache_marker,
};

const GENAI_BUILD_WITH_REQWEST: &str = "genai builds without error when handed a reqwest client";

/// Bundles a long-lived [`genai::Client`] with the model name to pass it. Build once
/// (cheap, but still a few allocations + one resolver-closure box) and reuse for the
/// lifetime of the configured provider.
pub struct AiBackend {
    client: Client,
    model: String,
    /// Where `client` sends, parsed once from the same endpoint `genai` calls, so the per-request
    /// policy check judges the exact URL.
    destination: AiDestination,
    /// Whether this endpoint takes a chat-completions turn's reasoning text back
    /// ([`replays_chat_reasoning_for_host`]). Native protocols ignore it.
    replays_chat_reasoning: bool,
    /// Caches only on a request-level `cache_control` ([`wants_top_level_cache_marker`]).
    top_level_cache_marker: bool,
    /// The logging context for this backend's calls, or `None` to skip logging (the default;
    /// unit-test backends and any path that hasn't opted in). Set by the caller via
    /// [`AiBackend::with_log_context`] once it knows which feature (and session) the call
    /// serves. The actual write is still gated on the `logLlmCalls` setting inside
    /// [`crate::ai::llm_log`], so a context alone never forces a write.
    log_ctx: Option<LlmLogContext>,
    /// The key and custom headers this backend sends, kept to scrub them out of a provider's
    /// error body ([`AiBackend::scrub`]): a misbehaving gateway may reflect the request's headers.
    /// Empty for the local server.
    credentials: Arc<CloudCredentials>,
    /// What a chat stream that ended with nothing at all asks next ([`SilentStreamProbe`]).
    /// `None` for the local server, which Cmdr launched itself.
    silent_stream_probe: Option<Arc<SilentStreamProbe>>,
    /// Set for the on-device server Cmdr manages ([`AiBackend::local_on_demand`]): the port it
    /// listens on right now, which each request's [`LocalLease`](crate::ai::on_demand::LocalLease) writes before sending (a server
    /// loaded again after an idle unload may listen elsewhere). `None` for every other backend.
    managed_local_port: Option<Arc<AtomicU16>>,
}

/// Test-only constructors and overrides (`remote_for_tests`, `with_chat_reasoning_replay`, …).
#[cfg(test)]
mod test_support;

impl AiBackend {
    /// Local llama-server on `127.0.0.1:<port>`. Forces the OpenAI chat-completions
    /// adapter regardless of model name.
    ///
    /// `pub(in crate::ai)`, like [`remote`](Self::remote): production code gets a backend only
    /// from `manager::resolve_backend`, which is where cloud consent is enforced.
    pub(in crate::ai) fn local(port: u16) -> Self {
        // Trailing slash is required: `genai` calls `Url::join("chat/completions")`,
        // which strips the last path segment when the base lacks `/`.
        let endpoint = format!("http://127.0.0.1:{port}/v1/");
        let resolver = make_resolver(endpoint, AuthData::from_single(""), ForceAdapter::OpenAi);
        let client = Client::builder()
            .with_reqwest(local_http_client())
            .with_service_target_resolver(resolver)
            .build()
            .expect(GENAI_BUILD_WITH_REQWEST);
        // Force the `openai::` namespace so `genai`'s adapter inference doesn't fall
        // back to Ollama for the bare `local-model` name. The resolver replaces the
        // rest, but adapter dispatch happens before the resolver runs.
        Self {
            client,
            model: String::from("openai::local-model"),
            destination: AiDestination::LocalServer,
            // Unverified: llama-server reads `reasoning_content` back for some chat templates,
            // but no local model has been run through a reasoning tool loop yet.
            replays_chat_reasoning: false,
            top_level_cache_marker: false,
            log_ctx: None,
            credentials: Arc::default(),
            silent_stream_probe: None,
            managed_local_port: None,
        }
    }

    /// Remote / cloud provider. The adapter is chosen from the model name: `claude-*` and
    /// `gemini-*` use their native protocols, `gpt-*` / `o*` / `chatgpt-*` use OpenAI (with
    /// `genai`'s gpt-5*/codex/pro → Responses-API auto-routing), and EVERYTHING ELSE is forced
    /// onto the OpenAI chat-completions adapter (see [`remote_model_iden`]).
    ///
    /// ❌ `pub(in crate::ai)` on purpose: a cloud backend built outside `manager::resolve_backend`
    /// would skip the cloud consent gate. Tests elsewhere use `remote_for_tests`.
    pub(in crate::ai) fn remote(credentials: CloudCredentials, base_url: String, model: String) -> Self {
        let endpoint = remote_endpoint(base_url);
        let endpoint_url = parse_endpoint(&endpoint);
        let host = endpoint_url.host_str();
        let top_level_cache_marker = host.is_some_and(|host| wants_top_level_cache_marker(host, &model));
        let model = remote_model_iden(&model, host);
        let replays_chat_reasoning = host.is_some_and(replays_chat_reasoning_for_host);
        let destination = AiDestination::Remote(endpoint_url);
        let resolver = make_resolver(
            endpoint.clone(),
            AuthData::from_single(credentials.api_key()),
            ForceAdapter::None,
        );
        let mut builder = Client::builder()
            .with_reqwest(policy_guarded_http_client(&credentials))
            .with_service_target_resolver(resolver);
        if let Some(authorization) = keyless_authorization_override(&credentials) {
            builder = builder.with_chat_options(ChatOptions::default().with_extra_headers(authorization));
        }
        let client = builder.build().expect(GENAI_BUILD_WITH_REQWEST);
        let credentials = Arc::new(credentials);
        let silent_stream_probe = Some(Arc::new(SilentStreamProbe {
            base_url: endpoint,
            credentials: credentials.clone(),
            destination: destination.clone(),
        }));
        // The resolver only overrides endpoint + auth; adapter dispatch happens from the model
        // name BEFORE the resolver runs (same reason `local` uses the `openai::` namespace).
        Self {
            client,
            model,
            destination,
            replays_chat_reasoning,
            top_level_cache_marker,
            log_ctx: None,
            credentials,
            silent_stream_probe,
            managed_local_port: None,
        }
    }

    /// The check a chat stream that ended with nothing at all earns ([`SilentStreamProbe`]), for
    /// a remote endpoint on an OpenAI-shaped protocol (chat completions or the Responses API).
    /// `None` for the local server and the native Anthropic and Gemini protocols, whose model
    /// lists answer in their own shapes.
    pub(crate) fn silent_stream_probe(&self, adapter: AdapterKind) -> Option<Arc<SilentStreamProbe>> {
        matches!(adapter, AdapterKind::OpenAI | AdapterKind::OpenAIResp)
            .then(|| self.silent_stream_probe.clone())
            .flatten()
    }

    /// What takes this backend's key and custom header values out of an error's provider text,
    /// owned so a `'static` stream can hold it. Every `genai` error this backend surfaces goes
    /// through [`map_genai_error`] with it.
    pub(crate) fn scrub(&self) -> Arc<CloudCredentials> {
        self.credentials.clone()
    }

    /// [`map_genai_error`] with this backend's secrets.
    fn map_error(&self, e: genai::Error) -> AiError {
        map_genai_error(e, &self.credentials)
    }

    /// The backstop behind `resolve_backend`'s own check: asks the policy on a fresh read whether
    /// this backend may still send. A backend outlives its resolution (an Ask Cmdr turn makes
    /// many requests on one), so a profile that arrives mid-turn stops the next request here.
    async fn check_managed_policy(&self) -> Result<(), AiError> {
        crate::managed_policy::for_egress()
            .await
            .ai_destination(&self.destination)
            .map_err(|refusal| {
                log::info!("AI request refused by the organization's policy ({refusal:?}); nothing sent");
                AiError::Managed(refusal)
            })
    }

    /// Attaches a logging context so this backend's requests and responses are recorded to
    /// disk (subject to the `logLlmCalls` setting). Callers set it once they know which
    /// feature and session the call serves — the agent per conversation, the one-shot helpers
    /// per job. Without it, this backend logs nothing.
    pub fn with_log_context(mut self, ctx: LlmLogContext) -> Self {
        self.log_ctx = Some(ctx);
        self
    }

    /// Whether the agent may send a chat-completions turn's reasoning text back to this endpoint
    /// ([`replays_chat_reasoning_for_host`]). The native protocols don't read it.
    pub(crate) fn replays_chat_reasoning(&self) -> bool {
        self.replays_chat_reasoning
    }

    /// Whether a request that wants caching must say so at its top level (OpenRouter to Claude).
    pub(crate) fn wants_top_level_cache_marker(&self) -> bool {
        self.top_level_cache_marker
    }

    /// Where this backend's requests go, or `None` for the on-device server.
    pub(crate) fn endpoint_url(&self) -> Option<&url::Url> {
        match &self.destination {
            AiDestination::LocalServer => None,
            AiDestination::Remote(url) => Some(url),
        }
    }

    /// Resolves the adapter and the bare model name this backend sends, without a network call.
    /// The agent LLM (`cmdr_agent::llm`) picks its per-provider reasoning posture from it, and
    /// stamps reasoning it captures with it, so a thread that switches model never replays one
    /// model's reasoning to another.
    pub(crate) async fn resolve_model(&self) -> Result<ModelIden, AiError> {
        let target = self
            .client
            .resolve_service_target(&self.model)
            .await
            .map_err(|e| self.map_error(e))?;
        Ok(target.model)
    }

    /// Runs a full tool-capable streaming chat request and returns the raw `genai`
    /// stream, so the caller maps the events into its own delta type. Applies the
    /// same per-adapter option fixups as [`chat_completion_stream`] (see
    /// [`adjust_for_model`]).
    ///
    /// The prompt-only helpers above can't express a multipart tool loop (tool
    /// calls, tool responses, reasoning parts), so the agent's `AgentLlm` genai impl
    /// builds the `ChatRequest` itself and drives it through here — reusing this
    /// backend's adapter routing and endpoint resolution rather than duplicating them.
    pub(crate) async fn exec_chat_stream_request(
        &self,
        request: ChatRequest,
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, genai::Result<ChatStreamEvent>>, AiError> {
        self.check_managed_policy().await?;
        let lease = self.lease_local_server().await?;
        let target = self
            .client
            .resolve_service_target(&self.model)
            .await
            .map_err(|e| self.map_error(e))?;
        let effective_options = adjust_for_model(options, &target);
        // Log the assembled request (system + tools + history + envelope) before dispatch,
        // then tap the returned stream to log the assembled response on `End`.
        let logged = self.begin_request_log(&target, &request, Fidelity::RequestStruct);
        let res = self
            .client
            .exec_chat_stream(&self.model, request, Some(&effective_options))
            .await
            .map_err(|e| self.map_error(e))?;
        Ok(held_while_streaming(
            wrap_stream_with_response_log(res.stream, logged),
            lease,
        ))
    }

    /// [`exec_chat_stream_request`](Self::exec_chat_stream_request), answered whole rather than
    /// streamed: the same adapter routing, option fixups, policy check, and logging. For the
    /// agent's cache refresh, which Anthropic refuses as a stream.
    pub(crate) async fn exec_chat_request(
        &self,
        request: ChatRequest,
        options: &ChatOptions,
    ) -> Result<genai::chat::ChatResponse, AiError> {
        self.check_managed_policy().await?;
        let _lease = self.lease_local_server().await?;
        let target = self
            .client
            .resolve_service_target(&self.model)
            .await
            .map_err(|e| self.map_error(e))?;
        let effective_options = adjust_for_model(options, &target);
        let logged = self.begin_request_log(&target, &request, Fidelity::RequestStruct);
        let res = self
            .client
            .exec_chat(&self.model, request, Some(&effective_options))
            .await
            .map_err(|e| self.map_error(e))?;
        if let Some((handle, started)) = logged {
            handle.log_response(
                response_info_from_chat_response(&res, started),
                serde_json::to_value(&res).unwrap_or(Value::Null),
            );
        }
        Ok(res)
    }

    /// Serializes and records an outgoing request when this backend has a logging context and
    /// the `logLlmCalls` setting is on. Returns a handle + start time for the matching response
    /// log, or `None` when nothing should be logged. Never fails the call.
    fn begin_request_log(
        &self,
        target: &ServiceTarget,
        request: &ChatRequest,
        fidelity: Fidelity,
    ) -> Option<(CallLog, Instant)> {
        let ctx = self.log_ctx.as_ref()?;
        let info = RequestInfo {
            provider: provider_label(target.model.adapter_kind),
            model: target.model.model_name.to_string(),
            adapter_kind: format!("{:?}", target.model.adapter_kind),
            fidelity,
            user_message: latest_user_message(request).unwrap_or_default(),
        };
        let body = serde_json::to_value(request).unwrap_or(Value::Null);
        let handle = llm_log::log_request(ctx, info, body)?;
        Some((handle, Instant::now()))
    }
}

// region: --- LLM call logging helpers

/// Wraps a genai chat stream so the assembled response (streamed text, or the captured
/// content when the caller set capture options, plus stop reason and usage) is logged on
/// `End`. When `logged` is `None` (logging off or no context), the stream is returned
/// untouched with zero overhead. A stream dropped before `End` (cancellation) writes no
/// response file, which honestly reflects that nothing came back.
fn wrap_stream_with_response_log(
    stream: genai::chat::ChatStream,
    logged: Option<(CallLog, Instant)>,
) -> BoxStream<'static, genai::Result<ChatStreamEvent>> {
    let Some((handle, started)) = logged else {
        return stream.boxed();
    };
    let mut handle = Some(handle);
    let mut accumulated = String::new();
    stream
        .inspect(move |item| {
            if let Ok(event) = item {
                match event {
                    ChatStreamEvent::Chunk(chunk) => accumulated.push_str(&chunk.content),
                    ChatStreamEvent::End(end) => {
                        if let Some(handle) = handle.take() {
                            handle.log_response(
                                response_info_from_end(end, started),
                                response_body_from_end(end, &accumulated),
                            );
                        }
                    }
                    _ => {}
                }
            }
        })
        .boxed()
}

/// The assistant's assembled reply for the response body: the captured content when present
/// (the agent sets capture options, so this holds text + tool calls), else the text we
/// accumulated from the chunk stream (the legacy streaming helper sets no capture options).
fn response_body_from_end(end: &StreamEnd, accumulated: &str) -> Value {
    let content = end
        .captured_content
        .as_ref()
        .and_then(|content| serde_json::to_value(content).ok())
        .unwrap_or_else(|| json!({ "text": accumulated }));
    json!({ "content": content, "response_id": end.captured_response_id })
}

fn response_info_from_end(end: &StreamEnd, started: Instant) -> ResponseInfo {
    ResponseInfo {
        prompt_tokens: end.captured_usage.as_ref().and_then(|u| u.prompt_tokens).map(clamp_u32),
        completion_tokens: end
            .captured_usage
            .as_ref()
            .and_then(|u| u.completion_tokens)
            .map(clamp_u32),
        stop_reason: end.captured_stop_reason.as_ref().map(stop_reason_label),
        latency_ms: started.elapsed().as_millis() as u64,
        fidelity: Fidelity::Assembled,
    }
}

fn response_info_from_chat_response(res: &genai::chat::ChatResponse, started: Instant) -> ResponseInfo {
    ResponseInfo {
        prompt_tokens: res.usage.prompt_tokens.map(clamp_u32),
        completion_tokens: res.usage.completion_tokens.map(clamp_u32),
        stop_reason: res.stop_reason.as_ref().map(stop_reason_label),
        latency_ms: started.elapsed().as_millis() as u64,
        fidelity: Fidelity::Parsed,
    }
}

/// The latest user turn's text, for the log slug. Reads our own assembled request, so this is
/// not error/state classification.
fn latest_user_message(request: &ChatRequest) -> Option<String> {
    request
        .messages
        .iter()
        .rev()
        .find(|message| matches!(message.role, ChatRole::User))
        .and_then(|message| message.content.joined_texts())
}

/// A stable provider label for the `gen_ai.system` metadata field.
fn provider_label(adapter: AdapterKind) -> String {
    match adapter {
        AdapterKind::Anthropic => "anthropic".to_string(),
        AdapterKind::Gemini => "gemini".to_string(),
        AdapterKind::OpenAIResp => "openai_responses".to_string(),
        AdapterKind::OpenAI => "openai".to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// A stable, lowercase stop-reason label for metadata (a descriptive log field, not control
/// flow — the runtime classifies stop reasons on typed variants, not this string).
fn stop_reason_label(reason: &StopReason) -> String {
    match reason {
        StopReason::Completed(_) => "completed",
        StopReason::MaxTokens(_) => "max_tokens",
        StopReason::ToolCall(_) => "tool_call",
        StopReason::ContentFilter(_) => "content_filter",
        StopReason::StopSequence(_) => "stop_sequence",
        StopReason::Other(_) => "other",
    }
    .to_string()
}

fn clamp_u32(count: i32) -> u32 {
    count.max(0) as u32
}

// endregion: --- LLM call logging helpers

#[derive(Debug, Clone, thiserror::Error)]
pub enum AiError {
    /// Server is unreachable (DNS / connect refused / no route).
    #[error("AI server unavailable")]
    Unavailable,
    /// Request timed out (server too slow, or local server unhealthy).
    #[error("AI request timed out")]
    Timeout,
    /// The provider rejected the API key (HTTP 401 / 403).
    #[error("AI provider rejected the API key: {0}")]
    AuthFailed(String),
    /// The provider is rate-limiting requests or the account is out of quota (HTTP 429).
    #[error("AI provider is rate-limiting or out of quota: {0}")]
    RateLimited(String),
    /// The account's plan doesn't include this model: a 429 whose request limit is zero
    /// (`plan_allows_no_requests`), as a free Mistral workspace answers `mistral-small-latest`.
    /// Every call gets it, so waiting changes nothing; picking another model or plan does.
    #[error("AI provider's plan doesn't include this model: {0}")]
    ModelNotInPlan(String),
    /// The provider won't take a request this big (HTTP 413). On Groq's free tier this is a
    /// tokens-per-minute cap below one Ask Cmdr prompt, so every call gets it and retrying
    /// changes nothing.
    #[error("AI provider won't take a request this big: {0}")]
    RequestTooLarge(String),
    /// The provider is overloaded right now (HTTP 503, as Gemini answers under "high demand", or
    /// Anthropic's 529 `overloaded_error`). Transient: the key and plan are fine, and the same
    /// request a few seconds later usually goes through. `retry_after` is the response's
    /// `Retry-After`, uncapped (the caller's retry policy caps it).
    #[error("AI provider is overloaded right now: {detail}")]
    Overloaded {
        detail: String,
        retry_after: Option<Duration>,
    },
    /// The provider has no such model, or the base URL points at a path it doesn't serve
    /// (HTTP 404). The commonest BYOK misconfiguration, and what a decommissioned model id
    /// looks like from our side — the `<provider>-smoke` lanes branch on this variant to
    /// tell a stale pin apart from an outage.
    #[error("AI provider has no such model or endpoint: {0}")]
    NotFound(String),
    /// Something at the endpoint answered, but not an AI API: a web page or plain text where an
    /// API would answer JSON (`super::endpoint_answer`). The base URL points at a website, a
    /// sign-in page, or a proxy. The string is the technical line (`HTTP 404, text/html`).
    #[error("the AI endpoint doesn't answer like an AI API: {0}")]
    NotAnAiApi(String),
    /// The call succeeded but the model produced no visible text. Common on reasoning models
    /// when `max_tokens` is fully consumed by reasoning before any answer is emitted.
    #[error("AI returned no text")]
    EmptyResponse,
    /// The provider rejected this request as one it won't serve: any 4xx without a variant of its
    /// own, apart from 408 (Gemini answers an invalid key with a 400; a model without tool support
    /// answers 400 or 422). Sending the same request again gets the same answer.
    #[error("AI provider rejected the request: {0}")]
    BadRequest(String),
    /// Server returned some other HTTP error (5xx, a 408) or otherwise misbehaved, network
    /// errors included.
    #[error("AI server error: {0}")]
    ServerError(String),
    /// Couldn't parse the response body.
    #[error("AI response parse error: {0}")]
    ParseError(String),
    /// The organization's managed policy refuses this backend's destination, so nothing was
    /// sent. The per-request backstop behind `resolve_backend`'s own check.
    #[error("AI request refused by the organization's policy ({0:?})")]
    Managed(crate::managed_policy::ManagedAiRefusal),
}

/// Sends a chat completion request to an AI backend.
///
/// `options` are the caller-supplied generation knobs, fixed up per adapter by
/// [`adjust_for_short_answer`]: reasoning-class models lose `temperature`/`top_p` and gain
/// `ReasoningEffort::Low` (see `routing::is_openai_chat_reasoning_model`), `gpt-oss` gains the low
/// effort only, and Anthropic loses `temperature` and `top_p`.
pub async fn chat_completion(
    backend: &AiBackend,
    system_prompt: &str,
    user_prompt: &str,
    options: &ChatOptions,
) -> Result<String, AiError> {
    backend.check_managed_policy().await?;
    // Held to the end of the call, so the model isn't unloaded mid-answer.
    let _lease = backend.lease_local_server().await?;
    let target = backend
        .client
        .resolve_service_target(&backend.model)
        .await
        .map_err(|e| backend.map_error(e))?;

    let effective_options = adjust_for_short_answer(options, &target);

    let req = ChatRequest::new(vec![
        ChatMessage::system(system_prompt.to_owned()),
        ChatMessage::user(user_prompt.to_owned()),
    ]);

    log::debug!(
        "AI chat_completion: sending request (adapter={:?}, model={})",
        target.model.adapter_kind,
        &*target.model.model_name // allowed-log-private: an AI model's name, not a user value
    );

    let logged = backend.begin_request_log(&target, &req, Fidelity::RequestStruct);
    let res = backend
        .client
        .exec_chat(&backend.model, req, Some(&effective_options))
        .await
        .map_err(|e| backend.map_error(e))?;

    if let Some((handle, started)) = logged {
        handle.log_response(
            response_info_from_chat_response(&res, started),
            serde_json::to_value(&res).unwrap_or(Value::Null),
        );
    }

    let text = res
        .first_text()
        // Common on reasoning models (`gpt-5*`, `o3*`, `*-pro`) when `max_tokens` gets
        // fully consumed by reasoning before any `output_text` is emitted. The HTTP call
        // succeeded; there's just no visible answer to return. Typed so callers can tell
        // the user to pick a simpler model or raise the token budget.
        .ok_or(AiError::EmptyResponse)?
        .to_owned();

    // Length only: a reply restates the user's words. The full exchange lives in the opt-in,
    // local-only LLM call log (`llm_log`).
    log::trace!("AI chat_completion: extracted content ({} chars)", text.chars().count());
    Ok(text)
}

/// Hard ceiling for the empty-response retry's token budget, so a pathological model can't make
/// us request an unbounded (and expensive) completion.
const EMPTY_RETRY_TOKEN_CEILING: u32 = 2000;
/// Multiplier applied to `max_tokens` on the empty-response retry.
const EMPTY_RETRY_TOKEN_FACTOR: u32 = 4;

/// Returns a clone of `options` with `max_tokens` multiplied by `factor` (capped at `ceiling`).
/// Pure, so the budget math is unit-tested. A missing `max_tokens` defaults to the ceiling on
/// retry — if the caller didn't cap it, the first attempt already had room, so go straight to the
/// ceiling rather than guessing a base.
fn with_bumped_max_tokens(options: &ChatOptions, factor: u32, ceiling: u32) -> ChatOptions {
    let mut opts = options.clone();
    let bumped = match opts.max_tokens {
        Some(current) => current.saturating_mul(factor).min(ceiling),
        None => ceiling,
    };
    opts.max_tokens = Some(bumped);
    opts
}

/// Like [`chat_completion`], but retries ONCE with a larger token budget when the model returns
/// no visible text ([`AiError::EmptyResponse`]).
///
/// This is the provider-agnostic guard against reasoning models (`gpt-5*`, `o*`, DeepSeek
/// `*-reasoner`, Qwen `qwq`, …) spending the whole budget on hidden reasoning before emitting an
/// answer. Rather than maintain a model-name list that's never complete, we react to the symptom:
/// an empty answer means "retry with room to think AND answer". One retry only — if it's still
/// empty, the budget isn't the problem and we surface `EmptyResponse` so the UI can suggest a
/// faster model. Every other error (and a success) passes straight through with no extra call.
///
/// The retry is a request of its own, seconds after the first, so it goes to the backend `ask_again`
/// answers right before it, or nowhere when that refuses.
pub async fn chat_completion_with_empty_retry<B, E>(
    backend: &AiBackend,
    system_prompt: &str,
    user_prompt: &str,
    options: &ChatOptions,
    ask_again: impl FnOnce() -> Result<B, E>,
) -> Result<String, E>
where
    B: std::borrow::Borrow<AiBackend>,
    E: From<AiError>,
{
    match chat_completion(backend, system_prompt, user_prompt, options).await {
        Err(AiError::EmptyResponse) => {
            let backend = ask_again()?;
            let bumped = with_bumped_max_tokens(options, EMPTY_RETRY_TOKEN_FACTOR, EMPTY_RETRY_TOKEN_CEILING);
            log::info!(
                "AI chat_completion: empty response, retrying once with max_tokens={:?} (was {:?})",
                bumped.max_tokens,
                options.max_tokens
            );
            Ok(chat_completion(backend.borrow(), system_prompt, user_prompt, &bumped).await?)
        }
        other => Ok(other?),
    }
}

/// Streams a chat completion. Returns a boxed stream of content chunks.
///
/// Same per-adapter option fixups as [`chat_completion`] (see [`adjust_for_short_answer`]). Reasoning,
/// thought-signature, and tool-call chunks are filtered out; callers only see the
/// visible text content. Stream ends when `genai` emits `End` or errors; an empty
/// stream (zero chunks) is valid and matches the same graceful-degradation contract
/// as `chat_completion`'s "AI returned no text" case.
///
/// Cancellation: drop the returned stream. The `genai::ChatStreamResponse`'s reqwest
/// body is closed, billing stops on cloud providers, local-LLM compute is freed.
pub async fn chat_completion_stream(
    backend: &AiBackend,
    system_prompt: &str,
    user_prompt: &str,
    options: &ChatOptions,
) -> Result<BoxStream<'static, Result<String, AiError>>, AiError> {
    backend.check_managed_policy().await?;
    let lease = backend.lease_local_server().await?;
    let target = backend
        .client
        .resolve_service_target(&backend.model)
        .await
        .map_err(|e| backend.map_error(e))?;

    let effective_options = adjust_for_short_answer(options, &target);

    let req = ChatRequest::new(vec![
        ChatMessage::system(system_prompt.to_owned()),
        ChatMessage::user(user_prompt.to_owned()),
    ]);

    log::debug!(
        "AI chat_completion_stream: opening stream (adapter={:?}, model={})",
        target.model.adapter_kind,
        &*target.model.model_name // allowed-log-private: an AI model's name, not a user value
    );

    let logged = backend.begin_request_log(&target, &req, Fidelity::RequestStruct);
    let res = backend
        .client
        .exec_chat_stream(&backend.model, req, Some(&effective_options))
        .await
        .map_err(|e| backend.map_error(e))?;

    // Tap the response side (logs the assembled reply on `End`), then map
    // ChatStreamEvent → Option<String>: keep only visible content; drop reasoning,
    // thought-signature, tool-call chunks; pass through errors mapped to AiError.
    let scrub = backend.scrub();
    let stream = wrap_stream_with_response_log(res.stream, logged).filter_map(move |item| {
        let scrub = scrub.clone();
        async move {
            match item {
                Ok(ChatStreamEvent::Chunk(chunk)) => Some(Ok(chunk.content)),
                Ok(ChatStreamEvent::Start | ChatStreamEvent::Heartbeat | ChatStreamEvent::End(_)) => None,
                Ok(ChatStreamEvent::ReasoningChunk(_) | ChatStreamEvent::ThoughtSignatureChunk(_)) => None,
                Ok(ChatStreamEvent::ToolCallChunk(_)) => None,
                Err(e) => {
                    // genai's own line for this is dropped (`logging::dispatch::never_logged`): it
                    // carries the raw body. This one is scrubbed of the key and custom header values.
                    let error = map_genai_error(e, &scrub);
                    log::warn!("AI chat_completion_stream: the stream ended with an error: {error}");
                    Some(Err(error))
                }
            }
        }
    });

    Ok(held_while_streaming(stream, lease))
}

/// The endpoint [`AiBackend::remote`] hands `genai` for `base_url`. Without a trailing `/` the
/// `Url::join` quirk above silently drops `/v1`.
fn remote_endpoint(base_url: String) -> String {
    if base_url.ends_with('/') {
        base_url
    } else {
        format!("{base_url}/")
    }
}

/// Where [`AiBackend::remote`] would send for `base_url`, so `resolve_backend` judges the exact
/// URL the backend will call.
pub(super) fn remote_destination(base_url: &str) -> AiDestination {
    AiDestination::Remote(parse_endpoint(&remote_endpoint(base_url.to_string())))
}

/// An endpoint that doesn't parse has no host a host list could allow (and `genai` can't reach it
/// either), so it stands in as a hostless URL.
fn parse_endpoint(endpoint: &str) -> url::Url {
    url::Url::parse(endpoint).unwrap_or_else(|_| url::Url::parse("invalid:").expect("a constant, valid URL"))
}

/// Tells `genai`'s `ServiceTargetResolver` whether to force a specific adapter.
#[derive(Clone, Copy)]
enum ForceAdapter {
    None,
    OpenAi,
}

/// Builds a `ServiceTargetResolver` that overrides endpoint + auth, optionally also
/// pinning the adapter (for the local llama-server, where we want OpenAI chat
/// completions regardless of the model name passed in).
fn make_resolver(endpoint: String, auth: AuthData, force_adapter: ForceAdapter) -> ServiceTargetResolver {
    let endpoint: Arc<str> = Arc::from(endpoint);
    let auth = Arc::new(auth);
    ServiceTargetResolver::from_resolver_fn(move |st: ServiceTarget| -> genai::resolver::Result<ServiceTarget> {
        let model = match force_adapter {
            ForceAdapter::OpenAi => ModelIden::new(AdapterKind::OpenAI, "local-model"),
            ForceAdapter::None => st.model,
        };
        Ok(ServiceTarget {
            endpoint: Endpoint::from_owned(endpoint.clone()),
            auth: (*auth).clone(),
            model,
        })
    })
}

#[cfg(test)]
#[path = "client_unit_test.rs"]
mod client_unit_test;
