//! The models an eval calls, and one streamed call to one.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent_llm::genai_impl::GenaiAgentLlm;
use crate::ai::client::AiBackend;
use crate::ai::connection_check::ListedModels;
use cmdr_agent::chat::effort::ModelReport;
use cmdr_agent::llm::AgentLlm;
use cmdr_agent::llm::types::{AgentDelta, AgentLlmError, AgentPart, AgentStopReason, CallSettings, ProviderTag};

/// A model class under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Class {
    Haiku,
    Sonnet,
    Opus,
    /// The bundled local model, on a llama-server the eval starts the app's way.
    Local,
}

impl Class {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "haiku" => Some(Class::Haiku),
            "sonnet" => Some(Class::Sonnet),
            "opus" => Some(Class::Opus),
            "local" => Some(Class::Local),
            _ => None,
        }
    }

    pub(crate) fn model(self) -> &'static str {
        match self {
            Class::Haiku => crate::ai::smoke_providers::ANTHROPIC.model,
            Class::Sonnet => crate::ai::smoke_providers::ANTHROPIC_SONNET_MODEL,
            Class::Opus => crate::ai::smoke_providers::ANTHROPIC_OPUS_MODEL,
            Class::Local => "local",
        }
    }

    pub(crate) fn provider(self) -> ProviderTag {
        match self {
            Class::Local => ProviderTag::Local,
            Class::Haiku | Class::Sonnet | Class::Opus => ProviderTag::Anthropic,
        }
    }
}

/// Anthropic's own word on its models, from its live list: what sizes a call the way the app sizes it.
pub(crate) struct Asked(ListedModels);

/// Asks Anthropic which models it serves, with `key`.
pub(crate) async fn ask_provider(key: &str) -> Asked {
    let listed = crate::ai::connection_check::list_models(
        crate::ai::smoke_providers::ANTHROPIC.base_url,
        &crate::ai::custom_headers::CloudCredentials::key_only(key),
        crate::ai::connection_check::ModelListProtocol::Anthropic,
    )
    .await
    .unwrap_or_else(|problem| panic!("the model list didn't answer: {problem:?}"));
    Asked(listed)
}

impl Asked {
    /// What the list says about `class`'s model, which it has to serve.
    pub(crate) fn report(&self, class: Class) -> Option<ModelReport> {
        let model = class.model();
        assert!(self.0.ids.iter().any(|id| id == model), "{model} isn't served");
        self.0.capabilities.get(model).cloned().map(crate::agent_llm::report_of)
    }
}

/// One model the eval talks to.
pub(crate) struct Caller {
    pub(crate) class: Class,
    pub(crate) llm: Box<dyn AgentLlm>,
    pub(crate) call: CallSettings,
}

impl Caller {
    pub(crate) fn cloud(class: Class, key: &str, call: CallSettings) -> Self {
        let backend = AiBackend::remote_for_tests(
            key.to_string(),
            crate::ai::smoke_providers::ANTHROPIC.base_url.to_string(),
            class.model().to_string(),
        );
        Self {
            class,
            llm: Box::new(GenaiAgentLlm::new(backend)),
            call,
        }
    }

    pub(crate) fn local(port: u16, call: CallSettings) -> Self {
        Self {
            class: Class::Local,
            llm: Box::new(GenaiAgentLlm::new(AiBackend::local_for_tests(port))),
            call,
        }
    }
}

/// Whether a failure is worth another try.
fn transient(error: &AgentLlmError) -> bool {
    matches!(
        error,
        AgentLlmError::RateLimited(_)
            | AgentLlmError::Overloaded { .. }
            | AgentLlmError::Unavailable
            | AgentLlmError::Timeout
            | AgentLlmError::Provider(_)
    )
}

/// One streamed call, timed. `Err` carries whether it may be retried.
pub(crate) struct Streamed {
    pub(crate) text: String,
    pub(crate) stop: AgentStopReason,
    pub(crate) usage: cmdr_agent::llm::types::AgentUsage,
    pub(crate) first_token: Option<Duration>,
    pub(crate) done: Duration,
}

pub(crate) async fn stream_once(
    llm: &dyn AgentLlm,
    system: &str,
    user: &str,
    call: CallSettings,
) -> Result<Streamed, AgentLlmError> {
    let messages = [cmdr_agent::llm::types::AgentMessage {
        role: cmdr_agent::llm::types::AgentRole::User,
        parts: vec![AgentPart::Text(user.to_string())],
        at: 0,
    }];
    let started = Instant::now();
    let mut stream = llm
        .respond(system, &[], &messages, call, CancellationToken::new())
        .await?;
    let mut text = String::new();
    let mut first_token = None;
    while let Some(item) = stream.next().await {
        match item? {
            AgentDelta::Text(piece) => {
                if first_token.is_none() && !piece.is_empty() {
                    first_token = Some(started.elapsed());
                }
                text.push_str(&piece);
            }
            AgentDelta::End { stop, usage, .. } => {
                return Ok(Streamed {
                    text,
                    stop,
                    usage,
                    first_token,
                    done: started.elapsed(),
                });
            }
            AgentDelta::ReasoningTick | AgentDelta::KeepAlive | AgentDelta::ToolCallStarted { .. } => {}
        }
    }
    Err(AgentLlmError::Provider("the stream ended with no End".to_string()))
}

/// [`stream_once`] with retries on a transient failure.
pub(crate) async fn stream_with_retries(
    llm: &dyn AgentLlm,
    system: &str,
    user: &str,
    call: CallSettings,
) -> (Result<Streamed, AgentLlmError>, u32) {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match stream_once(llm, system, user, call).await {
            Err(error) if transient(&error) && attempt < 6 => {
                let wait = Duration::from_secs(3 * 2u64.pow(attempt - 1));
                log::info!(target: "model_eval", "retrying after {error}, attempt {attempt}");
                // allowed-test-sleep: backoff before retrying a real provider's rate limit or overload
                tokio::time::sleep(wait).await;
            }
            other => return (other, attempt),
        }
    }
}
