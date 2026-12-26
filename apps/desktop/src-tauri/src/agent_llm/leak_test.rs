//! A gateway's key and custom header values must reach no log line, no error text (the rail, a
//! toast, an error report's own copy), no connection-check answer, and no `llm_log` file, on
//! every request path and every way it can fail. It sits with the agent's client, the topmost of those
//! paths; the rest are `crate::ai`'s. The servers here ECHO the request's headers into
//! their answers, the worst case: a misbehaving gateway reflecting them back.
//!
//! An error report bundles the app log and the error texts, so the two haystacks below cover it.
//! The log haystack is every record at Debug and up, which is what the log file keeps.
//! A timeout isn't driven (the probe waits 10 s): its branch logs nothing and carries no text.

use std::sync::Arc;

use futures_util::StreamExt;
use genai::chat::ChatOptions;
use tokio_util::sync::CancellationToken;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::genai_impl::GenaiAgentLlm;
use crate::agent::llm::types::{AgentMessage, AgentPart, AgentRole};
use crate::agent::llm::{AgentLlm, CallSettings};
use crate::ai::client::{AiBackend, chat_completion, chat_completion_stream};
use crate::ai::connection_check::{ModelListProtocol, probe_ai_endpoint_with};
use crate::ai::custom_headers::CloudCredentials;
use crate::ai::llm_log::{self, LlmLogContext};
use crate::test_support::capture_logs;

const KEY_MARKER: &str = "sk-LEAKMARKER-key";
const HEADER_MARKER: &str = "LEAKMARKER-header-value";
const AUTH_MARKER: &str = "Token LEAKMARKER-auth";

/// Every request header, echoed back as text.
fn echoed(request: &Request) -> String {
    request
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {}", value.to_str().unwrap_or("?")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// A server answering every request with `status` and `content_type`, its body echoing the
/// request's headers (inside a JSON error message when `json`).
async fn echo_server(status: u16, content_type: &'static str, json: bool) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(move |request: &Request| {
            let echo = echoed(request);
            let body = if json {
                serde_json::json!({ "error": { "message": format!("refused; you sent {echo}") } }).to_string()
            } else {
                format!("<html><body>Sign in. You sent {echo}</body></html>")
            };
            ResponseTemplate::new(status)
                .insert_header("content-type", content_type)
                .set_body_string(body)
        })
        .mount(&server)
        .await;
    server
}

/// A 302 to `target`, on another origin.
async fn redirect_server(target: &MockServer) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/v1/models", target.uri())))
        .mount(&server)
        .await;
    server
}

/// An address nothing listens on.
fn refused_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    format!("http://127.0.0.1:{port}/v1")
}

fn credentials_with_key() -> CloudCredentials {
    CloudCredentials::for_tests(
        KEY_MARKER,
        &[("Ocp-Apim-Subscription-Key", HEADER_MARKER), ("x-route", "eu")],
    )
}

fn credentials_with_custom_authorization() -> CloudCredentials {
    CloudCredentials::for_tests(
        "",
        &[("Authorization", AUTH_MARKER), ("cf-aig-authorization", HEADER_MARKER)],
    )
}

/// Runs every path against every failure shape, returning each error's and answer's text.
async fn every_path(credentials: CloudCredentials, texts: &mut Vec<String>) {
    let shapes = [
        echo_server(401, "application/json", true).await,
        echo_server(404, "text/html", false).await,
        echo_server(500, "application/json", true).await,
        echo_server(400, "application/json", true).await,
        echo_server(200, "text/html", false).await,
        echo_server(200, "application/json", true).await,
    ];
    let elsewhere = echo_server(200, "application/json", true).await;
    let redirect = redirect_server(&elsewhere).await;
    let mut urls: Vec<String> = shapes.iter().map(|s| format!("{}/v1", s.uri())).collect();
    urls.push(format!("{}/v1", redirect.uri()));
    urls.push(refused_url());

    for url in &urls {
        // The model list: the settings check, the capability refresh, the silent-stream probe.
        let answer =
            probe_ai_endpoint_with(url.clone(), credentials.clone(), ModelListProtocol::OpenAiCompatible).await;
        texts.push(format!("{answer:?}"));
        texts.push(serde_json::to_string(&answer).expect("serializes"));

        // The one-shot chat (folder suggestions, natural-language search and selection).
        let backend =
            AiBackend::remote_with_credentials_for_tests(credentials.clone(), url.clone(), "gateway-model".into())
                .with_log_context(LlmLogContext::folder_suggestions());
        if let Err(error) = chat_completion(&backend, "sys", "hi", &ChatOptions::default()).await {
            texts.push(format!("{error} / {error:?}"));
        }

        // The streamed one-shot chat.
        match chat_completion_stream(&backend, "sys", "hi", &ChatOptions::default()).await {
            Ok(mut stream) => {
                while let Some(item) = stream.next().await {
                    if let Err(error) = item {
                        texts.push(format!("{error} / {error:?}"));
                    }
                }
            }
            Err(error) => texts.push(format!("{error} / {error:?}")),
        }

        // Ask Cmdr's turn, silent-stream probe included.
        let llm = GenaiAgentLlm::new(
            AiBackend::remote_with_credentials_for_tests(credentials.clone(), url.clone(), "gateway-model".into())
                .with_log_context(LlmLogContext::folder_suggestions()),
        );
        let user = AgentMessage {
            role: AgentRole::User,
            parts: vec![AgentPart::Text("hi".into())],
            at: 1,
        };
        match llm
            .respond(
                "sys",
                &[],
                std::slice::from_ref(&user),
                CallSettings::default(),
                CancellationToken::new(),
            )
            .await
        {
            Ok(stream) => {
                for item in stream.collect::<Vec<_>>().await {
                    if let Err(error) = item {
                        texts.push(format!("{error} / {error:?}"));
                    }
                }
            }
            Err(error) => texts.push(format!("{error} / {error:?}")),
        }
    }
    let _keep_alive = Arc::new(elsewhere);
}

fn llm_log_files(dir: &std::path::Path) -> Vec<String> {
    let mut contents = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = cmdr_fs::dir_read::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                contents.push(text);
            }
        }
    }
    contents
}

#[test]
fn no_key_or_header_value_reaches_a_log_an_error_or_the_llm_log() {
    let dir = tempfile::tempdir().expect("tempdir");
    llm_log::init(dir.path());
    llm_log::set_enabled(true);

    let (texts, records) = capture_logs(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let mut texts = Vec::new();
            every_path(credentials_with_key(), &mut texts).await;
            every_path(credentials_with_custom_authorization(), &mut texts).await;
            texts
        })
    });
    // Every file lands on a thread of its own, so wait for all of them: a file not read below is a
    // leak not looked for. Numbers are handed out in call order, so one more call's number is the
    // count, and once that many files are there, none is on its way.
    let last = llm_log::RequestInfo {
        provider: "openai".into(),
        model: "gateway-model".into(),
        adapter_kind: "OpenAI".into(),
        fidelity: llm_log::Fidelity::RequestStruct,
        user_message: "the last call".into(),
    };
    let _last =
        llm_log::log_request(&LlmLogContext::folder_suggestions(), last, serde_json::json!({})).expect("logging is on");
    let session_dir = dir.path().join("llm-logs").join("folder-suggestions");
    crate::test_support::wait_until(std::time::Duration::from_secs(5), "every llm_log file to land", || {
        let Ok(entries) = cmdr_fs::dir_read::read_dir(&session_dir) else {
            return false;
        };
        // Only the ones written to their end: a file has its name before it has its text.
        let names: Vec<_> = entries
            .flatten()
            .filter(|entry| {
                std::fs::read(entry.path()).is_ok_and(|text| serde_json::from_slice::<serde_json::Value>(&text).is_ok())
            })
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        let count = names
            .iter()
            .find(|name| name.ends_with("the-last-call.json"))
            .and_then(|name| name.split('_').next()?.parse::<usize>().ok());
        count == Some(names.len())
    });

    assert!(!texts.is_empty() && !records.is_empty(), "the paths ran and logged");
    // What ships: the log file (and so a report) takes Debug and up, whatever `RUST_LOG` says
    // (`logging/dispatch.rs::file_chain`). genai's own `trace!` of a failed body only reaches a
    // developer's terminal under an explicit `RUST_LOG=genai=trace`.
    let haystacks = records
        .iter()
        .filter(|record| record.level <= log::Level::Debug)
        .map(|record| format!("[{} {}] {}", record.level, record.target, record.message))
        .chain(texts)
        .chain(llm_log_files(dir.path()));
    for haystack in haystacks {
        assert!(!haystack.contains("LEAKMARKER"), "a secret leaked: {haystack}");
    }
}
