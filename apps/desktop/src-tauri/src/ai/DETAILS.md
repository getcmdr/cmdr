# AI subsystem details

Pull-tier docs for `src-tauri/src/ai/`: architecture, flows, and decision rationale. Must-know invariants and gotchas
live in `CLAUDE.md`.

AI features powered by local LLM (llama-server) or remote LLM providers. Currently used for folder name suggestions and
natural-language search.

Frontend counterpart: `apps/desktop/src/lib/ai/CLAUDE.md` for the AI status surface, model picker, BYOK key
management, and the inline suggestion UI.

Three provider modes:
- **Off**: No AI features.
- **Cloud AI** (BYOK): OpenAI / Anthropic / Gemini / xAI / Groq / DeepSeek / OpenRouter / any OpenAI-compatible endpoint. Adapter is picked from the model name. Works on any hardware. Persisted as `ai.provider = "cloud"`; the Rust constructor is `AiBackend::remote(...)` because the same code path handles native Anthropic/Gemini protocols too.
- **Local LLM**: On-device llama-server. Requires Apple Silicon (aarch64).

## Key files

- **`mod.rs`**: Types (`AiStatus`, `AiState`, `DownloadProgress`, `ModelInfo`), model registry (`AVAILABLE_MODELS`, `DEFAULT_MODEL_ID`), `is_local_ai_supported()` gate
- **`api_keys.rs`**: Per-provider cloud API key storage. Delegates to `crate::secrets::store()` (macOS Keychain, Linux Secret Service, or encrypted-file fallback). One entry per provider under key `ai.apiKey.<providerId>`. Exposes `save_ai_api_key` / `get_ai_api_key_status` / `delete_ai_api_key` Tauri commands. Keys are NOT stored in `settings.json`, and there is deliberately no command that READS a key back to a webview (`docs/security.md` § "AI API keys"): `configure_ai` and `check_ai_connection` take a provider id and read it here via `read_for_backend`. A non-empty key is refused while the provider's custom headers carry `Authorization` (§ Custom headers).
- **`custom_headers/`**: A provider's custom HTTP headers (an enterprise gateway's), the `CloudCredentials` (key + headers) every request path takes, their secret-store entry, and the `save_ai_custom_headers` / `get_ai_custom_headers_status` commands. § Custom headers.
- **`client/http.rs`**: The HTTP transport: the remote and local reqwest clients (genai's defaults plus a backend's custom headers as default headers) and the redirect guard (the managed policy at every hop; same-origin only while custom headers are set).
### Local-AI lifecycle (split by concern around one shared singleton)

The local-AI machinery is decomposed so each file has one nameable responsibility; they coordinate around the single `ManagerState` owned in `state.rs`. The sibling modules borrow `&mut ManagerState` through the `MANAGER` lock rather than holding their own copy — keep it that way so the shared state stays coherent.

- **`state.rs`**: Owns the global `Mutex<Option<ManagerState>>` singleton and `ai-state.json` persistence (`load_state`/`save_state`), plus the facts derived from disk: `is_fully_installed`, `get_current_model`, and the `get_ai_model_info` command. Sizes cross IPC as bytes only; the frontend words them (`#lib/units`), so they follow the UI language and the binary/SI setting. `ManagerState` stores provider + cloud-AI config (`cloud_credentials`/`cloud_base_url`/`cloud_model`/`cloud_requires_api_key`), the tracked `child_pid`/`start_cancel`, the download/startup flags, and the `events` sink (`ServerEvent` / `ServerEvents` / `announce`, defined here beside the field that carries them, so every layer announces without naming another). The `pub fn` accessors (`get_port`/`get_provider`/`get_cloud_config`/`get_cloud_requires_api_key`) are the clean read seam other modules use.
- **`manager.rs`**: Thin facade / coordinator. Cross-cutting commands only: `init`/`shutdown`, `get_ai_status` (+ pure `compute_ai_status`), `configure_ai`, `get_ai_runtime_status`. Exposes `resolve_backend(app) -> BackendResolution` (+ pure `resolve_backend_inner`) so callers don't reinvent provider routing, and so the managed policy and cloud consent have one place to be enforced (§ Managed policy, § Cloud AI consent). Holds no state of its own.
- **`managed.rs`**: The AI side of the organization's managed policy (§ Managed policy): `local_ai_allowed` (the local-model gate), `apply_policy_change` (the immediate stops `policy_effects.rs` calls), and the `cloud_ai_host_verdicts(base_urls) -> Vec<Option<ManagedAiRefusal>>` command for the provider picker.
- **`effects.rs`**: What sits above `ai` and has to hear from it: `AiEffects`, the one list `lib.rs` connects at launch (`../ai_effects.rs`). Two stops (the running Ask Cmdr turns, the card's verdict), and two notices for the wake loop (its cached readiness, a configured provider).
- **`cloud_consent.rs`**: "Allow cloud AI". `CLOUD_AI_CONSENT_VERSION`, the fail-closed predicate `has_current_cloud_consent(conn, RevokePending, &ManagedPolicy)`, `cloud_consent_from_app` (what `resolve_backend` calls), and the four commands: `cloud_ai_consent_status`, `accept_cloud_ai_consent`, `revoke_cloud_ai_consent`, `cloud_ai_consent_revoke_pending_changed`. Each write refreshes the wake readiness and emits `CloudAiConsentChanged`. The record itself lives in `main.db` (`crates/cmdr-main-db/src/consent.rs`).
- **`install.rs`**: Acquiring/removing the on-disk model + binary: `start_ai_download`/`do_download` (extract → download → verify → hand off to `server` for the health-checked first launch), `cancel_ai_download`, the stale-partial cleanup, and `uninstall_ai`.
- **`server.rs`**: llama-server *process* orchestration over the stateless `process.rs` syscalls: `start_ai_server`/`stop_ai_server` (the person's Start and sticky Stop), `begin_start` (every non-install start), `stop_server` (every stop, no flag), `spawn_and_track_server` (sync, inside the lock — see the spawn-race must-know), `wait_for_server_health` + the `StartupOutcome` quiet-stop-vs-failure protocol, `handle_startup_outcome` / `record_startup_outcome` (the bookkeeping every start ends with, the installer's included), `cleanup_failed_server`, and the private `health_check` (a plain `GET /health`; `genai` doesn't expose it).
- **`connection_check.rs`**: Cloud-endpoint probing (`check_ai_connection` → the provider's model-list endpoint, returns `AiConnectionCheckResult { models, problem, … }`). The typed `ModelListProtocol`, picked by provider id, says how to ask, because the plain `Bearer` + `{base}/models` probe answered wrong for four presets (verified live 2026-10-26 with real and bad keys): Anthropic wants `x-api-key` + `anthropic-version` + `?limit=1000` (else 400); Gemini's native `v1/` wants `x-goog-api-key`, lists `models/…` names (we keep `generateContent` + `gemini-*` ones, as bare ids, since only those route natively), and says a bad key with 400 `API_KEY_INVALID` in `error.details[].reason`; OpenRouter's `/models` is public and 200s ANY key, so `/key` is asked first; Perplexity's base has no `/v1`, and its `/v1/models` lists agent-API models its chat endpoint doesn't serve, so it's a key check with no list. OpenAI-compatible and OpenRouter lists are sorted (OpenAI's ~140 come unordered); Anthropic keeps its newest-first order. Failures are the typed `AiConnectionProblem` (`invalidEndpoint` / `insecureEndpoint` / `unreachable` / `timedOut` / `keyRejected` / `providerRefused { status, detail }` / `notAnAiApi { answer, detail }`), so the UI owns the translated copy; `detail` is the provider's `error.message` via `provider_error_message`, with the key and any `Bearer` token scrubbed. `notAnAiApi` is "something answered, but not an AI API": a 200 that isn't JSON, any 404 or 405, or (for the OpenAI-shaped lists, not Gemini's native one) JSON at 200 that isn't `{ data: [...] }` or a bare array; its `detail` is `HTTP <status>, <media type>`, and the body's start is logged as `detail=` (`LogDetail`, so a report redacts it). Regression anchor `ERR-V6AR3`: a custom endpoint set to a GitHub Enterprise web root answered `/models` with its sign-in page, and the check said "Connected (model list not available)". It also refuses with `managed: Some(refusal)` when the organization's policy refuses the endpoint, then with `cloud_consent_missing: true` while cloud AI isn't allowed, both with no request, and owns the `validate_ai_base_url` BYOK-key plaintext-exfil gate (typed `EndpointRejection`, reused by `configure_ai`). Self-contained, mostly pure (`host_is_loopback`, `openai_model_ids`, `gemini_chat_model_ids`, `is_gemini_key_rejection`, `scrub_secrets`). The request half is `list_models`, shared with `model_capabilities.rs`; `openai_model_ids` also takes a bare top-level array (Together's documented shape, unverified live).
- **`endpoint_answer.rs`**: Pure: whether an HTTP answer came from an AI API at all (`NonApiAnswer`: `webPage`, `notJson`, `nothingHere`, `notAModelList`), by content type and body shape, never wording, plus the `HTTP 200, text/html` summary line. The one classifier the settings check and the chat path (`client/classify.rs`, the agent's silent-stream check) share, so all of them name the same answer the same way.
- **`model_capabilities.rs`**: Each cloud model's context window, longest reply, and reasoning knobs, as its provider's model list reports them. Parsed (`parse_catalog`) from the SAME body `connection_check::list_models` fetches, so a connection check stores a catalog at no extra request. Fields by provider (verified live 2026-10-27, `curl` per provider; recorded fixtures in `model_capabilities_fixtures/`): Anthropic `max_input_tokens` / `max_tokens` / `capabilities.effort.*` / `capabilities.thinking.types.*`; Gemini `inputTokenLimit` / `outputTokenLimit` / `thinking`; Groq `context_window` / `max_completion_tokens` / `supported_features`; Fireworks `context_length` (sometimes null); Mistral `max_context_length` / `capabilities.reasoning`; OpenRouter `context_length` / `top_provider.max_completion_tokens` / `supported_parameters` / `reasoning.{mandatory,supported_efforts,default_effort}`. OpenAI reports no window; DeepSeek, xAI, and Qwen are unverified for lack of a key (their documented lists carry only ids); Together is parsed from its documented bare-array shape, unverified. The typed record is `ModelCapabilities` (window, output, `ReasoningCapabilities`, `supported_parameters`), built to carry the effort picker too. The cache is in memory, keyed by (provider id, base URL); `refresh` starts ONE background fetch, gated on the managed policy and cloud consent like the connection check, and ONLY to a trusted endpoint (`Catalogs::trusted`): one a connection check got a list from, or the first endpoint `configure_ai` hands over in a run (read from `settings.json`, so committed). Decision/Why: a custom base URL reaches the backend on every keystroke, each prefix (`https://api.mycompany.co`) is a real host, and the fetch carries the stored key. Storing a catalog evicts every endpoint but it and the configured one. A key change needs no forced refresh: the connection check that follows it stores the new list. Never blocks a send: the first send after launch sizes from `cmdr_agent::chat::budget`'s family table. `AiModelCapabilitiesChanged` announces a stored catalog; `get_ai_model_limits(provider_id, base_url, model)` (`../commands/agent/model_limits.rs`, since the table and the Effort rules are the chat's) answers Settings › AI (window, output, whether the window came from the provider or the built-in table, and the Effort picker's menu from `cmdr_agent::chat::effort::effort_options`). An undated alias (`claude-opus-4-5`) finds its one dated snapshot; two snapshots under one alias answer nothing rather than guess.
- **`on_demand.rs`**: The local model's idle unload and on-demand load (§ Idle unload and on-demand load): `LocalLease` (one per request using the server), `acquire` (wait for the server, loading it first when unloaded; concurrent callers share one start), `watch_idle` (one per `ManagerState`, spawned by `manager::init`; unloads after `IDLE_UNLOAD_AFTER`), the pure `idle_step` / `local_server_state` decisions, `LeaseRefusal` (why `acquire` refused; `client/local.rs` maps it onto `AiError`), and the `LocalServerState` the Server row shows. Runs under the same `MANAGER` lock, taken as a parameter so tests use a private one (`on_demand_test.rs`).
- **Layering of the local-request path** (kept acyclic by `module-cycles`): `client` → `on_demand` → `server` → `state` / `process`. Nothing lower names anything higher: `on_demand` returns its own `LeaseRefusal` (not `AiError`), the server never spawns the idle watcher (it hears a start's end from `changes` like every waiter), and the health check lives in `server.rs` (not `client.rs`).
- **`stream_registry.rs`**: The `STREAM_CANCEL_TOKENS` registry of the calls that live inside `ai`. `stream_folder_suggestions` is in it under its request id (`register_stream`/`unregister_stream`/`cancel_stream`), because the frontend cancels it by name; a translation, a model-list refresh, and a connection check hold a `CallRegistration`, which leaves with them. `cancel_cloud` trips the ones that go to a cloud service (a consent revoke), `cancel_all` every one (a policy narrowing): each entry says whether the on-device model answers it (`set_on_device`), and counts as cloud until then. Deliberately separate from `ManagerState` (see the decision below).

Each concern module's Tauri commands are registered from their real module path in the `ipc.rs` manifest, not via `manager` — the `#[tauri::command]` macro emits hidden `__cmd__*`/`__specta__fn__*` items in the defining module that a `pub use` re-export wouldn't carry. `manager` re-exports only the plain-fn `ai::manager::…` callers that predate the split (`get_provider`, `cancel_stream`/`register_stream`/`unregister_stream`). Command wire names (and `bindings.ts`) are unchanged.
- **`download.rs`**: HTTP streaming download with Range-based resume, shared with the CLIP model install. Reports progress (200ms throttle) through the caller's callback only, so the LLM install emits `ai-download-progress` and the CLIP path emits nothing (a background CLIP upgrade once drove the local-AI UI). A file already at the expected size, or a 416 to a resume, counts as downloaded (the caller verifies); a 200 to a resume rewrites the file. Cooperative cancellation via function parameter (`Fn() -> bool`).
- **`extract.rs`**: Keeps the runtime in the AI data dir (the `llama-server` binary + dylibs) the one this app uses: `ensure_runtime` copies it out of `resources/ai/` (§ Runtime updates), `ensure_pinned_runtime` checks a downloaded one (§ The downloaded runtime). Every start runs one of them first. The bundle holds each dylib once, as a real file (`apps/desktop/scripts/DETAILS.md` § "The llama-server fetch").
- **`runtime_pin.rs`**: The runtime this app may download (`llama-runtime.json`, compiled in), and unpacking and recognizing exactly that one. **`runtime_files.rs`**: the runtime's file names. **`runtime_fetch.rs`**: downloading it, with the model or in the background. **`platform/`**: whether a runtime file carries our Developer ID. § The downloaded runtime.
- **`process.rs`**: Spawns child process with `DYLD_LIBRARY_PATH` set. Instant SIGKILL to stop (llama-server is stateless; macOS reclaims all GPU/mmap resources). `kill_process` for fire-and-forget (quit, orphans), `kill_and_reap_in_background` for normal operation (reaps zombie in bg thread). `kill_stale_llama_servers` for belt-and-suspenders orphan cleanup: `pgrep -x llama-server` names candidates, and only one whose executable path (`proc_pidpath`, Linux `/proc/<pid>/exe`) is our `ai/llama-server` is stopped, so a `tail -f` of the log or another app's llama-server is never signalled. It runs at every launch, which is also what stops the previous run's server when `ai-state.json` was set aside with its pid (`crate::state_recovery`). Port discovery via `bind(:0)`.
- **`client.rs`**: `genai`-backed chat client. `AiBackend` is a struct bundling a long-lived `genai::Client` with a model name; built via `AiBackend::local(port)` or `AiBackend::remote(credentials, base_url, model)`, both `pub(in crate::ai)` so production code outside `ai/` can only get a backend from `resolve_backend` (tests elsewhere use the `#[cfg(test)]` `remote_for_tests` / `local_for_tests`). For `remote`, the model name picks the adapter via the pure `remote_model_iden`: `claude-*` → Anthropic native, `gemini-*` → Gemini native, `gpt-*`/`o1*`/`o3*`/`o4*`/`chatgpt-*` → OpenAI (with `genai`'s `gpt-5*`/`*-codex`/`*-pro` → Responses-API auto-routing), and EVERYTHING ELSE is forced onto the OpenAI chat-completions adapter via the `openai::` namespace, except that the `api.deepseek.com` and `api.mistral.ai` hosts get genai's DeepSeek and Mistral dialects (`chat_dialect_for_host`), which carry reasoning their own way (`../agent_llm/DETAILS.md` § Reasoning round-trip). That last rule is load-bearing: `genai` falls back to its **Ollama** adapter for unrecognized model names, so a bare `openai/gpt-oss-20b` (Groq), `gpt-oss-120b` (Cerebras; genai leaves `gpt-oss*` out of its own `gpt-*` rule), `deepseek-chat`, or `google/gemma-…:free` (OpenRouter) would POST to Ollama's `/api/chat` against an OpenAI endpoint and 404 — every BYOK provider except Anthropic/Gemini speaks OpenAI chat-completions. Auto-omits `temperature`/`top_p` for the Anthropic adapter (every Claude from 4.7 on 400s a non-default value; reasons in `adjust_for_model`), for the OpenAI Responses adapter, and for chat-completions reasoning models (`o1*`, `o3*`, `o4*`, `chatgpt-*`, `gpt-5*` defense-in-depth) and substitutes `ReasoningEffort::Low`. The two prompt-only helpers add `adjust_for_short_answer` on top: `gpt-oss` gets low effort too (§ Gotchas). Local backend forces the OpenAI adapter via a `ServiceTargetResolver` pinning endpoint to `http://127.0.0.1:<port>/v1/`. Exposes `chat_completion` (full response), `chat_completion_with_empty_retry` (retries once with 4× the token budget on `EmptyResponse` — the translate commands use this), and `chat_completion_stream` (returns a `BoxStream<Result<String, AiError>>` of content chunks; reasoning/thought-signature/tool-call chunks filtered out). `AiError` is typed by HTTP status via the pure `ai_error_for_status` (401/403 → `AuthFailed`, 404 → `NotFound`, 413 → `RequestTooLarge`, 429 → `RateLimited`, 503 and Anthropic’s 529 → `Overloaded`, any other 4xx but 408 → `BadRequest`, else `ServerError`); a `None` `first_text()` → `EmptyResponse`. `Overloaded` carries the response's `Retry-After` (seconds or an HTTP date, uncapped), so Ask Cmdr's runtime can retry an overloaded provider for as long as it asked (`crates/cmdr-agent/src/chat/DETAILS.md` § A busy provider); nothing in `ai/` retries it, and translation folds it into the `RateLimited` toast, whose copy already says the provider is busy. The classifiers live in `client/classify.rs`. One 429 gets its own variant from the response HEADERS (`ai_error_for_response`): a request-limit cap of zero (`x-ratelimit-limit-req-minute` for Mistral, `x-ratelimit-limit-requests` for OpenAI-style hosts; `remaining` is never read) is `ModelNotInPlan`, the account's plan lacking the model, which a free Mistral workspace gets on `mistral-small-latest` on every call. The agent words it with the provider's name and points at Settings; translation folds it into the `RateLimited` toast, whose copy already says to check the plan. genai 0.7 carries the headers on both failure shapes (`HttpError.headers`, `ResponseFailedStatus.headers`), so no vendor patch. `NotFound` is the wrong-model-id case — a typo, or one the provider decommissioned — and also a base URL with the wrong path, since 404 can't tell them apart; it carries no toast of its own (it maps to the `ServerError` translate kind), and exists so the provider smokes can name a stale pin by variant rather than by matching prose. `BadRequest` (Gemini’s 400 for a bad key, a 400 or 422 for a model without tool support) is the provider refusing this request outright, which it will do again; it also maps to the `ServerError` translate kind, and exists so the agent’s wake loop can back off on it (`crates/cmdr-agent/src/wake/DETAILS.md` § Three) rather than retrying it like a 5xx. `RequestTooLarge` is a plan whose per-request cap sits below the prompt (Groq's free tier, 8,000 tokens a minute, sends it to every Ask Cmdr turn): the agent gives it its own rail copy naming the provider, and translation folds it into `ServerError` too. `map_genai_error` reaches the classifier from BOTH shapes `genai` uses: `WebAdapterCall`/`WebModelCall` for a one-shot call, and `WebStream` holding a boxed `HttpError` for a stream. The stream shape is easy to miss and load-bearing: while it was unhandled, every streaming failure fell to the catch-all, so a rejected key showed as a generic server error on the path the agent and folder suggestions use. The variant's detail string comes from the pure `provider_error_detail`, which extracts the JSON body's `error.message` (the human sentence OpenAI-style providers all use), falling back to the raw body capped at 400 chars — display only (the toast's secondary line, the Ask Cmdr error bubble), never control flow. **Not an AI API at all (`AiError::NotAnAiApi`, `ERR-V6AR3`)** comes three ways, all through `endpoint_answer.rs`'s classifier and both logging what answered as `detail=` (`LogDetail`, `Bearer` tokens scrubbed): (1) `ai_error_for_failed_response` turns a 404 or 405 whose body isn't JSON (a website's "Not Found" page) into it, while a JSON 404 stays `NotFound`; (2) a 2xx that isn't server-sent events reaches `map_genai_error` as genai's `StreamResponseNotSse` (boxed in `WebStream`, carrying status, content type, and up to 4 KiB of body), and `ai_error_for_not_sse` makes a page or plain text `NotAnAiApi("HTTP 200, text/html")`, while a JSON body (an API that ignored `stream: true`) stays a `ServerError` whose detail is that body; (3) a real stream that ends having said NOTHING asks `client/silent_stream.rs`'s `SilentStreamProbe` (a remote backend's endpoint and `CloudCredentials`, behind an `Arc`, handed out by `silent_stream_probe(adapter)` only for the OpenAI chat-completions and Responses adapters). It re-asks the managed policy, then `GET`s the model list through `connection_check::list_models` (no tokens, the turn is never re-sent): `webPage` / `notJson` / `notAModelList` there make the turn `NotAnAiApi("HTTP 200, text/html")`; a 404 (`nothingHere`: some real chat endpoints serve no list) or a working list leaves the turn's own "didn't finish", logged. The gateway shapes are pinned end to end through the real genai adapter in `../agent_llm/genai_impl/tests/gateway_shapes.rs` (verified on genai 0.7.6, 2026-12-01). Six `pub(crate)` seam methods serve the agent LLM (`agent_llm/genai_impl.rs`), which needs a multipart tool loop the prompt-only helpers can't express: `resolve_model` (the resolved adapter and bare model name, for the agent's per-provider reasoning posture and its reasoning origin stamp), `replays_chat_reasoning` (whether this chat-completions host takes reasoning text back: the `replays_chat_reasoning_for_host` allowlist), `wants_top_level_cache_marker` (whether a request that wants caching must say so at its top level: OpenRouter routing to Claude, `../agent_llm/DETAILS.md` § Prompt caching), and `exec_chat_stream_request` (runs a caller-built `ChatRequest` through this backend's adapter routing + `adjust_for_model`, returning the raw genai stream), and for the agent's cache refresh `exec_chat_request` (the same, answered whole) and `endpoint_url` (where the requests go, `None` for the local server). `map_genai_error` is `pub(crate)` so the agent maps `AiError` onto its own typed error from one shared status classifier. **`client.rs` is also the LLM-call-logging tap**: each dispatch function logs the outgoing `ChatRequest` and the response through `llm_log/CLAUDE.md` when the backend carries a context (`with_log_context`) and the `logLlmCalls` setting is on — the one seam both the agent and the legacy helpers pass through. Details, fidelity, privacy: `llm_log/DETAILS.md`.
- **The real-API provider smokes** (`client_real_{groq,fireworks,anthropic,openai,gemini}_test.rs`): `#[ignore]`-gated live calls through `AiBackend::remote`, one file per provider. They catch adapter-routing / auth / parse regressions the wiremock tests can't (it's what caught the Ollama-fallback bug above), plus the thing only a live call can see: a provider retiring the model we name. Each has a `<provider>-smoke` check lane (Go runner) that resolves the key from env or the sops `secret` helper and runs it with `--run-ignored only`, self-skipping without one. All are CI-only, so locally they run on demand (`pnpm check groq-smoke`); CI: `slow-checks.yml` has a step each. Mechanics and the CI-only rationale: `scripts/check/checks/DETAILS.md`.
  - **Why five and not one.** Groq alone only ever notices Groq's schedule. The set covers each distinct code path once: Groq and Fireworks the forced `openai::` namespace (Fireworks additionally the `accounts/…/models/…` id shape, which must survive namespacing and `Url::join` intact); Anthropic and Gemini the two non-OpenAI wire formats we ship; OpenAI all three of its legs (chat-completions, the Responses API, and the `o*` chat-completions reasoning models that reject `temperature`) — so those three tests are deliberately NOT interchangeable, and `client.rs`'s `the_two_openai_smoke_models_cover_different_branches` fails if a swap collapses them. Adding a sixth OpenAI-compatible host would buy nothing; every remaining gap is a protocol, not a vendor.
  - **Gemini's lane carries a THIRD outcome, because its free tier flaps.** The identical request answered 200, then `503 UNAVAILABLE`, then a **zero-byte-body 404**, then sustained 503s, inside a few minutes (verified 2026-09-04, repeated `curl` against `v1/models/gemini-3.5-flash-lite:generateContent`). So the lane can't read every failure as a decommission, and it can't quietly pass either. It splits them structurally, never by wording:
    - Google filled in its JSON error envelope (`{"error": {"code", "message", "status"}}`) on a 404 ⇒ it routed the request and is telling us the model is withdrawn ⇒ hard failure through `expect_ok`, naming `GEMINI` and the model-list URL. (verified 2026-09-04: the withdrawn `gemini-2.5-flash-lite` answers exactly that, pointing at `gemini-3.5-flash-lite`.)
    - Zero-byte body, 503, or a dead connection ⇒ Google never routed it ⇒ four attempts with 5/10/20 s backoff, then `smoke_providers::report_inconclusive`, which the lane turns into a **WARN**. Rationale in `scripts/check/checks/desktop-rust-provider-smoke.go`: a red lane on Google's load trains everyone to ignore the nightly, and a green one is the silent-skip trap again.
    - A bodyless 404 ALSO means "Google doesn't serve this path", so a wrong `base_url` reads identically to an outage (verified 2026-09-04: `/v1beta/openai/models/…:generateContent` and a version-less `/models/…:generateContent` both answer it while `v1` is healthy). Both suspects live in the same constant, so a lane that stays inconclusive night after night means "read `GEMINI`", not "wait it out".
  - **The inconclusive report travels through a file**, not stdout: nextest sets `success-output = "never"`, so a passing test's `println!` is discarded exactly when it matters. The lane creates a temp path, passes it as `CMDR_SMOKE_STATUS_FILE` (the same env var for every provider, so any lane can start reporting one), and warns if the file comes back non-empty. Run by hand with no such file, `report_inconclusive` panics rather than passing vacuously.
  - **Gemini's smoke must stay on the NATIVE adapter**, or the lane covers a path Groq already covers. `remote_model_iden` leaves `gemini-*` un-namespaced so `genai` POSTs `{base}models/{model}:generateContent`; two tests pin it, `smoke_gemini_routes_to_the_native_adapter` (asserts `AdapterKind::Gemini` from `resolve_model`, no network) and, keylessly, `client_unit_test::smoke_provider_models_route_to_their_intended_adapters`.
  - **Gotcha: a streaming failure arrives as a CHUNK, not as an error from `chat_completion_stream`.** `genai` hands back an `Ok` stream before the response status is known, so a chunk unwrapped outside the retry loop skips the triage above and reports every Gemini outage as a decommission — which is what an earlier shape of `smoke_gemini_stream` did against a deliberately wrong base URL. `stream_one` opens AND drains inside one retryable unit for that reason.
  - **`.config/nextest.toml` gives `test(ai::client_real_gemini_)` 150 s**, ahead of the general 60 s `ai::client_real_` override (nextest: first match per setting wins). The retries deliberately spend ~35 s waiting, which the shorter cap would SIGKILL mid-backoff — turning "Google was busy" into the red lane the retry exists to prevent.
  - **`smoke_providers.rs` owns every endpoint and model id.** A decommission is one line there, not a hunt across a test, a doc comment, and a unit assertion — which is what the 2026-08 Groq shutdown cost. Each constant carries a `(verified …)` anchor and the recipe for refreshing it, and `expect_ok` turns a failure into a message naming the provider, the dead model, the model-list URL, and the constant to edit. It branches on the typed `AiError::NotFound`, never on provider prose.
  - **`nextest.toml` grants `test(ai::client_real_)` 60 s.** The global 8 s cap can't hold a live LLM round trip now that every provider's small model reasons before answering; Groq only ever fit by being fast.
  - **A missing key is a SKIP, and a skip is green.** `GROQ_API_KEY` was never added to the repo secrets, so the nightly step reported SKIPPED for months while looking like coverage. Adding a lane is half the job; adding its secret is the other half.
- **`translate_error.rs`**: `AiTranslateError { kind, message, managed }` + `AiTranslateErrorKind` enum (`managed` carries the `ManagedAiRefusal` exactly when `kind` is `managed`), the typed error the two translate IPC commands return so the frontend branches on `kind` (not the message string). `From<AiError>` maps transport variants; the commands map `BackendResolution` non-ready cases. Mirror enum: `lib/ai/translate-error-toast.ts`.
- **`client_integration_test.rs`**: `wiremock`-based tests covering request shape per adapter (chat completions vs Responses API), parsing, error mapping. Always run in CI.
- **`client_streaming_test.rs`**: `axum`-based SSE mock server tests for `chat_completion_stream`: chunks arrive in order, empty streams end cleanly, drop-mid-stream closes the connection, HTTP 5xx maps to `ServerError`. Always run in CI. (Wiremock can't chunk-deliver SSE bodies. See Gotchas.)
- **`client_real_openai_test.rs`**: `#[ignore]`-gated smoke tests against `api.openai.com`, one per branch of `adjust_for_model` (plain chat, Responses, chat-completions reasoning), streaming included, against the `OPENAI*` pins in `smoke_providers.rs`. Run with `OPENAI_API_KEY=$(secret OPENAI_API_KEY) cargo nextest run --lib --run-ignored only ai::client_real_openai_test`. Costs ~$0.001 per full run.
- **`client_real_anthropic_test.rs`**: `#[ignore]`-gated smoke tests against `api.anthropic.com` (chat, streaming, and the key check's model list, against the `ANTHROPIC` pin in `smoke_providers.rs`). Anthropic's native streaming protocol differs from OpenAI's SSE shape; without this we'd only test the OpenAI lineage. Run with `ANTHROPIC_API_KEY=$(secret ANTHROPIC_API_KEY) cargo nextest run --lib --run-ignored only ai::client_real_anthropic_test`.
- **`client_real_gemini_test.rs`**: `#[ignore]`-gated smokes against `generativelanguage.googleapis.com/v1/` (adapter routing + chat + streaming). Free tier, so a run costs nothing but Google's patience. The retry / triage / inconclusive design and the empirical evidence behind it are in the smoke bullets above; read them before touching this file. Run with `GEMINI_API_KEY=$(secret GEMINI_API_KEY) cargo nextest run --lib --run-ignored only ai::client_real_gemini_test`.
- **`suggestions.rs`**: Builds few-shot prompt from listing cache, routes to configured backend, sanitizes response. Exposes `stream_folder_suggestions` + `cancel_folder_suggestions` Tauri commands and a `StreamingSanitizer` that runs the per-line sanitizer on streamed chunks (line-buffers across chunk boundaries, dedupes case-insensitively against existing names + already-emitted, caps at `MAX_SUGGESTIONS`).
- **`search_translation.rs`**: AI search's one call: a sentence in, search filters out (prompt and builders in `search/ai.rs`, parser in `cmdr_search::translate`). The `translate_search_query` command and the `ai_search` tool both run it.
- **`suggestions_streaming_test.rs`**: Tests for the `manager::register_stream`/`unregister_stream`/`cancel_stream` registry: concurrent ids don't interfere, double-cancel is idempotent, missing id is a no-op.

### Tauri commands

Core: `get_ai_status`, `get_ai_model_info`, `get_ai_runtime_status`, `configure_ai`, `start_ai_server`, `stop_ai_server`, `check_ai_connection`, `get_ai_model_limits`, `start_ai_download`, `cancel_ai_download`, `stream_folder_suggestions`, `cancel_folder_suggestions`. (`get_system_memory_info` lives in top-level `system_memory/`.)
API keys: `save_ai_api_key`, `get_ai_api_key_status`, `delete_ai_api_key` (in `api_keys.rs`). Custom headers: `save_ai_custom_headers`, `get_ai_custom_headers_status` (in `custom_headers/store.rs`).
Also: `uninstall_ai` (the Uninstall button in `AiLocalSection.svelte`). There's no separate opt-out flag: `ai.provider` is the single source of truth for whether AI is on. `configure_ai` takes it through `honored_provider` first: `local` on a build with no model runtime (`capabilities().local_ai` off: Linux, Windows) is `off`, the same answer the frontend's settings store reads (`apps/desktop/src/lib/settings/DETAILS.md`, "An enum OPTION takes it too"), so no state says "start the local server" where nothing can.

## Startup flow

```
Tauri setup()
  -> ai::manager::init()           <- sets up dirs, cleans stale PIDs. Does NOT start server.

Frontend loads
  -> initializeSettings()           <- loads settings from tauri-plugin-store
  -> configureAi({                  <- pushes AI config to backend. No key: the frontend
       provider, contextSize,          sends the provider id and never sees the key.
       cloudProviderId, cloudBaseUrl, cloudModel
     })
       -> backend: read_for_backend(cloudProviderId)  <- reads the key from the OS secret store,
                                                         reports a read failure back in the outcome
       -> backend: if provider === 'local' && model installed && local AI supported
                     && unloadWhenIdle off && no Stop && no failed start
                     (with unloadWhenIdle on, the first AI request loads it: § Idle unload)
            -> begin_start() -> spawn_and_track_server() (sync, inside lock, PID tracked immediately)
            -> wait_for_server_health() (async, polls up to 60s)
            -> emit 'ai-server-ready' when healthy
```

### Startup cancellation (quiet stop vs real failure)

`wait_for_server_health` runs detached while the user keeps interacting, so it must tell an
*intentional* stop apart from a *crash*. Each spawn mints a `CancellationToken` stored in
`ManagerState.start_cancel`; every intentional stop fires it before killing the process:
switching the provider away from local (`configure_ai`), `stop_ai_server`, `shutdown`, and a
superseding spawn (`spawn_and_track_server` cancels the prior token). The waiter's poll loop
`select!`s on the token with `biased` (cancel wins a same-tick tie with the death check) and
returns a three-way `StartupOutcome`: `Ready` (emit `ai-server-ready`), `Cancelled` (log at
debug, emit nothing), or `Failed` (log ERROR — which auto-reports). So toggling local AI on
and off, even rapidly, is silent; only a genuine startup failure surfaces an error.

Guardrail: don't collapse `StartupOutcome` back to a `Result` or drop the token wiring — a
deliberate stop mid-startup would then be logged as `process died during startup` and
auto-send an error report (the exact false alarm this replaced). `handle_startup_outcome`
clears `server_starting` only via `startup_task_owns_slot`, so a superseded task can't reset a
newer startup's flag.

## Idle unload and on-demand load

With the provider on Local LLM, `llama-server` holds ~3.5 GB plus ~0.1 MB per context token (~7 GB at 32k) for as long as it runs. `ai.localUnloadWhenIdle` (on by default) unloads it after five minutes without AI use and loads it again on the next request, which waits the ~4 s a load takes (getcmdr/cmdr#1418, after a user quit Cmdr over the RAM).

- **Every request leases the server.** `resolve_backend` hands out `AiBackend::local_on_demand()` (`client/local.rs`) for any state that can serve a request: `Running`, `Loading`, or `Unloaded`. Its three request paths (`chat_completion`, `chat_completion_stream`, `exec_chat_stream_request`) call `on_demand::acquire` after the policy check, and hold the `LocalLease` to the end of the call, or attached to the returned stream (`held_while_streaming`), so a streaming reply holds the model until the caller drops the stream, finished or cancelled. The lease also hands the current port to the backend's resolver, because a reloaded server listens on a fresh port.
- **Concurrent requests share one start.** `acquire` decides under the lock: lease a running server, start an unloaded one (`server::begin_start`, which sets `server_starting`), or wait while one is loading. Waiters subscribe to `ManagerState.changes` (a `tokio::sync::watch`) under the lock and re-decide on every bump; a start's end (ready, failed, cancelled) always bumps it (`server::record_startup_outcome`). Dropping a waiting request cancels only its wait. The health check's 60 s limit bounds every wait.
- **Idle means no lease and none ended in the last five minutes.** `last_used` moves when a lease ends and when the server becomes ready. `watch_idle`, ONE per `ManagerState` (spawned by `manager::init`), times whatever server is tracked: it holds while none is loaded or one is still loading, and a start's end (`record_startup_outcome` sets `last_used` and bumps `changes`) wakes it, however the server was started. It sleeps until `last_used + IDLE_UNLOAD_AFTER` or a `changes` bump, whichever comes first (no polling), and decides and stops in ONE critical section, so a lease can't slip in between the check and the kill. It holds one `changes` receiver from spawn, so it exits when its manager is gone or replaced (the channel closes).
- **The setting applies at once.** `configure_ai` takes `unload_when_idle` (the frontend's applier pushes it on change) and bumps `changes`: turning it on unloads a server already idle five minutes right away; turning it off holds the watcher and loads an unloaded model. With it on, launch doesn't start the server at all; the first request does.
- **A server that died after loading** reads as `Unloaded`, and the next request loads it again. Gotcha: `spawn_llama_server` drops its `Child`, so a server that exits on its own stays a zombie, and `kill(pid, 0)` calls a zombie alive. So liveness is `process::is_child_running` (`waitpid` with `WNOHANG`, which reaps it), and a reaped pid is never signalled again (`stop_server`, `forget_exited_server`, `cleanup_failed_server`): the system may have reused it.
- **Ask Cmdr's readiness reads the same answer** (`crates/cmdr-agent/src/chat/slot_status.rs` asks `LocalServerState::serves_requests`), so an unloaded model never shows "Local AI isn't running" and blocks the very send that would load it.
- **The Server row's state is the backend's** (`AiRuntimeStatus.serverState`, plus `unloadsInSecs` for "unloads in 4m"). The frontend maps each state to copy and a button; it decides nothing. `ai-server-down` (`AiServerDown`) joins `ai-starting` / `ai-server-ready` so the row and the global "AI starting…" notice follow an unload, a Stop, or a failed load.

### One model for Stop

Decision: **Stop means stopped.** After the person presses Stop, nothing starts the server again (no request, no launch-time config push, no toggle) until they press Start, switch to another provider and back, or relaunch. Requests get `NotConfigured` ("Local AI is stopped") at resolution, and `AiError::Unavailable` if one was already past it.

Why: the toggle already gives a "free the memory, load when needed" mode, and an idle unload IS that. If Stop meant "unload now, load on demand", it would quietly undo itself on the next request (for example a wake-loop turn the person never saw start), which is the one thing a Stop button must never do. So the two are kept apart in the UI too: an unloaded model offers **Load now**, never Stop, and a loaded or loading one offers **Stop server**. The same reasoning applies whatever the toggle says, so Stop works identically with it on or off.

- **A failed start is sticky the same way** (`start_failed`; the row reads "Couldn't start" with **Try again**). A broken model file would otherwise be relaunched, and error-reported, on every request. A crash after a successful load isn't a failed start: that one reloads on demand.
- **Internal stops aren't Stops.** `server::stop_server` sets no flag; only the `stop_ai_server` command does. The organization's `DisableAI` (`managed.rs`), a provider switch, an uninstall, and an idle unload all go through `stop_server`, so lifting the policy or switching back to local lets requests load the model again.

## Runtime updates

For an app that carries its runtime (`RuntimeSource::Bundled`). The staging, commit, and crash rules below also hold for a
downloaded one.

The server runs from a copy of the app's runtime in the AI data dir, so a Cmdr update with another llama.cpp has to
replace that copy. `extract::ensure_runtime` does, from `server::prepare_runtime`, inside `spawn_and_track_server`: under the
`MANAGER` lock, after the stale-server sweep, right before the spawn. That's the one function every start goes through
(launch, Start, on-demand load, the installer's), so none can miss it. `do_download` also runs it up front, so a problem
shows before the big download. Nobody else can hold the files: the instance lock allows one Cmdr per data dir, and a dev
build or worktree has its own.

- **What counts as current**: `llama-runtime.json` beside the runtime names the same release as the bundle's `.version`, and
  every file it lists is there at its recorded size. No record (an install from before it existed) is outdated. The
  sizes catch files that changed behind the record: an uninstall, or an older Cmdr copying its own runtime over. Any
  difference replaces, so a downgrade works the same way.
- **The replacement**: copy to `.llama-runtime-staging` with the record written last and synced, rename that folder to
  `.llama-runtime-ready` (the commit), then rename each file into place, drop the libraries the release doesn't list, and
  move the record last.
  - A crash or a failure (full disk, missing resource) before the commit leaves the old runtime untouched: the server
    starts on it, with a warning in the log, and the next start tries again. With no runtime to keep, the start fails.
  - A crash after the commit is finished by the next start before anything else. That needs only renames, so a full disk
    can't leave two releases mixed.
- **The updater rewrites the bundle under the running app**, file by file. It takes `.version` away first and writes it
  once the runtime is whole (`updater/DETAILS.md` § Key decisions), so a bundle without one is never copied, and a
  version that changed during a copy drops the copy. After an update, a working runtime stays until the relaunch, since
  the next app's may take other flags; with none to keep, the next app's is used.
- **The model is out of reach**: only `llama-server` and `*.dylib` are ever copied or removed.
- Decision: the files stay flat in `ai/`, rather than one folder per release with a pointer. Why: a Cmdr from before this looks
  for them there, and would otherwise read the install as gone after a downgrade.
- Decision: the copy runs inside the lock. Why: it takes about 14 ms, once per
  llama.cpp release, and the check that usually finds nothing to do 0.1 ms (the real b7815 files, debug build, M3 Max,
  internal SSD, 2027-01-02). The first start from fresh files also waits about 2 s while macOS scans them, outside the lock.
- **At a llama.cpp bump**: a Cmdr from before the record existed runs whatever it finds, so after a downgrade to one the
  newer server has to take its flags (`process.rs`) and still hold `libllama.0.dylib`.

## Provider routing

Centralized in `manager::resolve_backend(app) -> BackendResolution` (the pure decision is `resolve_backend_inner`, split out of the global lock so it's unit-testable, mirroring `compute_ai_status`):
- `Off`: provider is `"off"`.
- `NoCloudConsent`: provider is `"cloud"` and the user hasn't allowed cloud AI. Checked before the key and endpoint.
- `NotConfigured(reason)`: provider is set but missing config (local server stopped, its last start failed, or the model isn't installed; cloud endpoint blank; or a **key-requiring** cloud provider with a blank key). An unloaded local model is `Ready`: the request loads it.
- `Ready(AiBackend)`: backend ready to call `chat_completion` on.
- `UnknownProvider(name)`: provider value isn't recognized.
- `Managed(ManagedAiRefusal)`: the organization's policy refuses it. Decided FIRST, for every provider (§ Managed policy).

**The empty-key gate is keyed on `cloud_requires_api_key`, not on "key is blank".** Keyless OpenAI-compatible endpoints (Ollama, LM Studio) legitimately have no key, so they resolve to `Ready` on a non-empty base URL; only providers the frontend marks `requiresApiKey` (`cloud-providers.ts`, the custom endpoint included) get `NotConfigured` with neither a key nor a custom header (`CloudCredentials::carries_secret`: a gateway's headers stand in for a key). The frontend owns that fact and pushes it through `configure_ai`'s `cloud_requires_api_key` arg into `ManagerState`. Gating on "key blank" alone (the pre-issue-#29 bug) made every local endpoint look unconfigured even when fully set up.

Callers decide what to do per case. `suggestions.rs` returns empty on any non-Ready (folder suggestions are nice-to-have). The two translate commands (`commands/search.rs::translate_search_query`, over `search_translation.rs`, which the `ai_search` tool shares, and `commands/selection.rs::translate_selection_query`) return a typed `AiTranslateError { kind, message }` (in `translate_error.rs`) so the frontend can branch on `kind` and show a SPECIFIC toast (key rejected vs. out of quota vs. timed out vs. empty answer) without string-matching the message. The `kind` set maps both the `BackendResolution` non-ready cases (`off` / `noCloudConsent` / `notConfigured` / `unknownProvider` / `managed`) and the `AiError` transport variants (`authFailed` / `rateLimited` / `timeout` / `unavailable` / `emptyResponse` / `serverError` / `parseError`). Frontend counterpart: `lib/ai/translate-error-toast.ts`; keep the two enums in lockstep.

## Cloud AI consent

The canonical home for how "Allow cloud AI" works. Nothing reaches a cloud AI service (folder suggestions, search and
selection translation, MCP `ai_search`, Ask Cmdr's rail and wake turns, "Tell me about this", the connection check)
until the user turns the switch on. Local AI needs none: nothing leaves the Mac.

What the disclosure (`ai.cloudConsent.*`, rendered by `apps/desktop/src/lib/ai/AiCloudConsentToggle.svelte` in both
Settings > AI and onboarding) names, one item per feature: folder suggestions, search, select by description, "Tell me
about this" (its own list, one line per `cmdr_about::model::AboutDisclosure` token plus the look inside a file, in
`about-this-disclosure.ts`, a `Record` over the token so a new kind fails the typecheck until it has words), and Ask
Cmdr (its list, including `askCmdr.item.aboutThis` for the agent's lookup of the same facts, and the contents rule and
protected contents under it). "Tell me about this" sits outside the Ask Cmdr heading because its verdict runs with Ask
Cmdr off, so it carries its own "contents stay home" line.

- **One chokepoint.** Every LLM backend comes from `manager::resolve_backend(app)`, which reads consent only when
  `ai.provider` is `cloud` and answers `NoCloudConsent` before looking at the key or endpoint. Taking the `AppHandle`
  is what makes it structural: a caller can't resolve without the consent read, and `AiBackend::remote` is
  `pub(in crate::ai)`, so nothing outside `ai/` can build a cloud backend around it. `resolve_backend_with_model`
  (Ask Cmdr's slot) and `resolve_translate_backend` both go through it.
- **One predicate.** `cloud_consent::has_current_cloud_consent(conn, RevokePending, &ManagedPolicy)` is what every
  gate calls (`resolve_backend` through `cloud_consent_from_app`, the status command, and so the wake readiness
  snapshot). A policy that rules out every cloud host (`any_cloud_refusal`) answers "not allowed" whatever the record
  says, and `CloudAiConsentStatus.managed` names that refusal so the switch renders locked. The record itself is never
  touched, so removing the profile brings the user's own answer back. A host list doesn't count here: it narrows
  where cloud AI goes, not whether the user agreed.
- **Fails closed.** An absent record, a stale version, a store that never opened or won't open, and a held "no" all
  read as not allowed.
- **Versioned.** The record stores the accepted `CLOUD_AI_CONSENT_VERSION`. Bump it whenever the `ai.cloudConsent.*`
  disclosure copy changes materially (widening what any feature sends is exactly that), so everyone re-consents. A
  stale record reads exactly like no record (`a_consent_from_before_spreadsheets_is_stale_until_accepted_again`): the switch shows
  off, the Ask Cmdr rail shows its cloud-off gate, search and select by description answer the "Cloud AI is off"
  toast, and folder suggestions and Cmdr's own conversations stop quietly.
- **Every consent change ships with a short notice** saying exactly what changed since the version the person agreed to,
  because otherwise their switch is off for no visible reason. It says it's the only change only if that's true for that
  person, so look at every earlier version again at each bump: people skip versions, and "only four things are new" for
  someone one version back can be untrue for someone two back. Look again too when a line joins the list without a bump, which it
  may only while no release has carried the current version yet (nobody has agreed to it).
  - `change_since` (`cloud_consent.rs`) is the one place that maps an accepted version to a `CloudAiConsentChange`.
    Its arms name both the accepted and the current version, so a bump matches none, and
    `every_earlier_version_is_told_what_changed` fails until each has an answer. The words are a `Record` over that
    enum (`apps/desktop/src/lib/ai/cloud-consent-changes.ts`).
  - What each version added: 2 (0.59.0) Cmdr's own state, settings, and logs, and what Ask Cmdr can do; 3 (0.62.0) facts
    about files and "Tell me about this"; 4 spreadsheets, office documents, what the AI wrote on a "Tell me about this"
    card continued in Ask Cmdr, the server names in the person's SSH config (`list_ssh_hosts`, names only), and their own `CMDR.md`. That file isn't new to the provider: turns the person
    starts carried it under versions 2 and 3 too, with no line in the list. Turns Cmdr starts carry it only since
    version 4, so the notices say both. Version 1 shipped in 0.47.0 and stays on record for anyone who hasn't answered
    since, so it gets the `Several` notice, which claims no "only".
  - `CloudAiConsentStatus.changed` carries it, and only when the bump is why cloud AI is off: `None` with no record
    (never agreed, or turned off, which deletes it), under a held "no", under a policy that rules out every cloud host,
    and for a newer build's record. Both surfaces render on Cloud only, so local AI never sees it.
  - It shows above the switch, where every "cloud AI is off" link lands, and the Ask Cmdr rail's gate points there.
    How to word it: `docs/style-guide.md` § Writing.
- **Covered, not built.** The copy says what Cmdr MAY send, and version 4 names one kind no code reads yet: the text of
  office documents (Word files, presentations, and similar), for both Ask Cmdr and "Tell me about this". Named early so
  building it needs no second round of asking. ❌ Don't describe it as a feature anywhere until it exists. Building it
  needs no bump while it stays inside "some of the text in an office document": comments, tracked changes, and author
  names aren't named, so they'd need one. Spreadsheets are covered as sheet names and some rows.
- **Stored in `main.db`'s `meta` table** (`cloud_ai_consent_version`, `cloud_ai_consent_at`; `crates/cmdr-main-db/src/consent.rs`),
  because that store is durable, migrated, transactional, and inspectable, and the held-"no" machinery already lived
  around it. Ask Cmdr's old opt-in keys stay there, read-only by construction, read only by the one-time mapping onto
  `askCmdr.enabled`; they grant nothing.
- **A refused "no" is held.** When `main.db` refuses the revoke, the frontend writes `ai.cloudConsentRevokePending` to
  `settings.json` and calls `cloud_ai_consent_revoke_pending_changed`. `RevokePending::load` reads it fresh on every
  check, so the "no" holds at once and the retry only makes the store catch up.
- **Turning it off stops cloud AI immediately.** `revoke_cloud_ai_consent` clears the record, then cancels every
  in-flight Ask Cmdr turn (`cmdr_agent::chat::cancel::cancel_all`: rail, queued, and wake), every request of `ai`'s
  own that goes to a cloud service (`stream_registry::cancel_cloud`: folder suggestions, search and selection
  translations, model-list refreshes, connection checks), and the card verdict in flight (`about::stop_verdicts`), in
  that order. Then the wake loop's readiness is read again, then the windows hear, then the command answers. ❗ `ai` can't name the turns or the
  card, so `lib.rs` connects them (`effects::connect(ai_effects::all())`), ahead of the managed policy and of
  anything that could start a call. `../ai_effects_test.rs` runs a withdrawal through that list and holds the order and
  the connection; `crates/cmdr-agent/src/chat/runtime/tests.rs::withdrawing_cloud_ai_ends_a_running_turn` ends a real turn with it. A
  stop with nobody connected is an error in the log. A held "no" does the same. ❗ A call that passed the consent gate just
  before the "no" and has nothing registered yet is stopped too: a turn and a verdict carry the stops they saw before
  their gates (`chat::cancel::StopsSeen`, `about/verdict/limits.rs`), and `ai`'s own requests register before
  their gates, so the entry is there to trip; a suggestion stream reads its token before the stream's first poll, which
  is what sends the request (`genai`). `ai.provider` is untouched.
- **A suggestion or translation the on-device model answers goes on** when cloud AI is turned off: that switch isn't
  about it, and nothing leaves the Mac (`translate_test.rs::turning_cloud_ai_off_leaves_the_on_device_model_be`). ❗ A
  call says so only once its backend is past the gates, and takes it back before resolving the retry's, so one that may
  go to the cloud is always there for the "no" to find. Ask Cmdr turns and the card verdict still stop either way:
  their own registries don't know the backend.
- **A stopped translation is dropped, and says nothing.** `translate::translate_once` runs the call inside
  `CallRegistration::unless_stopped`, so the stop closes its connection, and answers `AiTranslateErrorKind::Stopped`: the
  dialogs go back to before the question with no toast, since the person did it themselves (`ai_search` tells its client,
  `data.refusal: "cancelled"`). ❗ The empty-answer retry is a second request: `chat_completion_with_empty_retry` sends it
  to a backend resolved right before it, so a "no" that's recorded and hasn't reached its stop yet holds there too. When
  the organization's policy is what ended it, the answer is that typed refusal, because the person has to hear whose rule
  it is. `translate_test.rs` holds all of this against a mock provider.
- **A stopped connection check answers `cloud_consent_missing: true`**, as one that was refused, which the settings take
  without a word. An organization's refusal is named, like a translation's.
- **The connection check is gated too.** `check_ai_connection` carries no user data, but it reaches the service, so
  without consent it answers `cloud_consent_missing: true` and sends nothing. It's gated whatever `ai.provider` says:
  the only thing it probes is a cloud endpoint being set up, and onboarding can probe before `configure_ai` has
  pushed the provider.
- **MCP can't flip it.** The record sits behind dedicated commands no MCP tool reaches; `set_setting` writes registry
  settings only, and `ai.cloudConsentRevokePending` is `mcpSettable: false`. `ai_search` refuses with a typed
  `data.refusal: "cloudAiNotAllowed"` (or the managed refusal's own name, § Managed policy).
- **Writes answer typed.** `accept_cloud_ai_consent` / `revoke_cloud_ai_consent` return
  `CloudAiConsentWriteError::{StoreUnavailable, StoreRefused}`; the frontend re-reads the status either way.

## Managed policy

How the organization's MDM profile (`managed_policy/DETAILS.md`, the canonical key catalog) reaches AI. One decision,
`ManagedPolicy::ai_destination(&AiDestination) -> Result<(), ManagedAiRefusal>`, asked from two places:

- **`resolve_backend`, for the reason.** `resolve_backend_inner` asks it FIRST: `LocalServer` for every provider (so
  `DisableAI` answers `Managed(AiOff)` even for `off`, and a caller names the organization's reason, not "turn AI on"),
  then the cloud endpoint (`client::remote_destination`, the exact URL `AiBackend::remote` will call), before consent,
  key, and endpoint checks. `Managed` maps to the `managed` translate kind (with the refusal), a quiet empty for
  suggestions, `SlotRefusal::Managed` → `AgentErrorKindView::ManagedByOrganization` for Ask Cmdr (the refusal rides beside it as
  `managed`, on the send refusal and the `failed` event), `ProviderGate::Off`
  for the wake loop (silent; the stored backlog stays), and MCP `ai_search`'s `data.refusal` (`aiOff` / `cloudAiOff` /
  `hostNotAllowed`). A cloud-only feature on a non-cloud provider (AI selection) answers the organization's refusal
  when no cloud host is allowed at all (`any_cloud_refusal`).
- **The client, as the backstop.** `AiBackend` carries its `destination` (`LocalServer` or `Remote(url)`, parsed once
  where the backend is built), and `chat_completion`, `chat_completion_stream`, and `exec_chat_stream_request` ask
  `for_egress()` (a fresh read) right before sending, refusing with `AiError::Managed`. An Ask Cmdr turn resolves its
  backend once and makes many requests, and `resolve_backend_with_model` rebuilds from a second config read, so only
  this check makes "the next request stops" hold for them. Mid-turn the refusal stays typed:
  `AgentLlmError::Managed` → `AgentErrorKind::ManagedByOrganization`, the same wire kind the slot refuses with (and a
  background wake logs it at info).
- **Redirects.** Remote backends send through `policy_guarded_http_client` (`genai::ClientBuilder::with_reqwest`), whose
  redirect policy stops at any hop the (cached) policy refuses. Without it, a 3xx from an allowed host reaches any host.
  The connection probe (`check_ai_connection`) uses the same policy (`client::policy_guarded_redirects`, one function):
  every HTTP client that talks to an AI endpoint must.
- **Local model.** Under `DisableAI`, `configure_ai` treats `local` like switching away (stops a running server, never
  spawns), `start_ai_server` and `start_ai_download` refuse, and `compute_ai_status` never offers the download.
  The download is egress: `start_ai_download` asks `for_egress()`, and so does `do_download` again before its
  post-download server start (a transfer takes minutes). `spawn_and_track_server`, the lowest "start" function, asks the
  cached policy under the `MANAGER` lock, so no caller can spawn `llama-server` under `DisableAI`: a change swaps the
  cache before `apply_policy_change` takes that lock, so a spawn either sees it or is stopped right after.
  Both commands reject with the typed `LocalAiError` (`Managed { refusal }`, `Unsupported`, `Cancelled`,
  `Failed { detail }`; exported through `ipc.rs`'s `.typ`, since generic commands aren't collected). A download that
  ends with the cancel flag set is `Cancelled`, whoever set it, so a policy-driven cancel is never a failure. The
  frontend logs `Managed` and `Cancelled` at info (`#lib/ai/local-ai-error.ts`).
  `DisableCloudAI` leaves all of that alone.
- **A change while running.** `policy_effects.rs` calls `managed::apply_policy_change`: ANY narrowing of
  the AI policy cancels every in-flight AI call
  (the same `stop_in_flight_calls` a consent revoke runs), `DisableAI` arriving also stops `llama-server` and cancels a model download, and the wake readiness
  is refreshed. It doesn't work out which call talks to which host: the event is rare, and the next request
  re-resolves and gets the typed reason.
- **The picker.** `cloud_ai_host_verdicts(base_urls)` answers per URL with the same decision, as the refusal itself
  (`None` when allowed), so the picker names the organization's actual reason; a URL crosses IPC, never a key.

## The downloaded runtime

`src-tauri/llama-runtime.json` is the switch. `null`: the app carries llama.cpp in `resources/ai/`. An object: it carries
none and downloads exactly the archive named there (`RuntimeSource::Pinned`). `runtime_pin_test.rs` refuses an app that
does both or neither. How an archive gets published and pinned: `docs/guides/releasing.md` § The local AI runtime.

- **What may run is decided by the signed app, never by a server.** The pin holds the archive's SHA-256 and each file's.
  The archive stays in memory (about 6 MB) until its hash matches, and those same bytes are unpacked, so nothing
  unverified is ever on the disk, and there's no partial file to resume: a download that stops starts over.
- **Unpacking** creates only the pinned names, as new plain files directly in the staging folder, each checked against its
  own hash. Links, paths, extra files, and repeats are refused even in an archive whose hash matches.
- **Every start checks again** (`ensure_pinned_runtime`), right before the spawn and under the `MANAGER` lock:
  - Every file matches the pin: it runs. Libraries the pin doesn't list are removed first.
  - Otherwise another version of Cmdr may have put it there (`is_from_an_earlier_cmdr`). Each file, and any library beside
    them, must carry our Developer ID (`cmdr_update_trust::verify_runtime_file`) or be one of the nine b7815 files that
    0.5.0 installed before releases signed them, known by SHA-256. It then runs as it is, offline too, for as long as it
    takes (`PinnedState::Older`), while the pinned one downloads for the next start.
  - Anything else never runs: the start fails, and the download it kicks off repairs the install.
  - ❌ **Never delete a runtime that fails the check**, nor anything when a setup is cancelled. The check can fail for its own
    reasons (a read problem, too many open files), and the model beside it is 2 GB.
- **macOS checks as well** (apart from 0.5.0's unsigned files): our files have the hardened runtime without exceptions, so `llama-server` loads only libraries of
  our team, and ignores `DYLD_*`. A library signed by anyone else ends it at launch. (Verified with 0.66.0's signed files
  and one library re-signed ad hoc, macOS 27.2, 2027-01-02.)
- **No quarantine, so no Gatekeeper prompt**: `LSFileQuarantineEnabled` isn't set, so files Cmdr writes carry no
  `com.apple.quarantine`. They're notarized anyway, so an MDM or a later macOS that asks Apple gets a yes. (Verified: a
  runtime packaged from 0.66.0's signed files unpacks and runs through this path, opt-in test
  `a_signed_archive_installs_and_runs`, macOS 27.2, 2027-01-02.)
- **The network**: `cmdr_http`, so proxies work; no redirects (a captive portal's), exactly the pinned size, 30 s of silence
  allowed. Setting up is cancelable throughout; the background download ends when local AI is turned off or deleted, and
  the last look at that shares the lock with the commit. 15 minutes at most. Both ask the managed policy first. A background download that
  doesn't work says so in the log and is tried again at the next start.
- **Size**: `AiRuntimeStatus::download_size_bytes` is the model plus the runtime, minus what's there. The setup's progress
  counts both as one download.
- **After a downgrade** to a Cmdr that carries its runtime, that one sees another release's record and copies its own.
- **At a llama.cpp bump**, `process.rs`'s flags have to work with the previous pin too, since it serves until the new one is
  here.
- Decision: pin bytes as well as the signature. Why: a signature alone lets an old, vulnerable build of ours back in.
- Cost per start: hashing 15 MB, about 10 ms in a release build (estimated from `shasum`, not measured there).

## Download/install event sequence

`do_download()` emits events for each install step so the frontend can show progress:
1. `ai-extracting` -- the runtime isn't there yet (instant when the app carries it)
2. `ai-download-progress` (repeated) -- the download with bytes/total/speed/eta: the pinned runtime if it's needed, then the model
3. `ai-verifying` -- file size verification after download completes
4. `ai-installing` -- server startup begins (health check polling)
5. `ai-install-complete` -- server is healthy and ready

The frontend (`AiSection.svelte`) tracks `installStep` state and displays "Step N of 4" labels.

## Custom headers

An enterprise gateway (Azure API Management, Cloudflare AI Gateway, Portkey, LiteLLM, Copilot on a `ghe.com` tenant)
wants more than `Authorization: Bearer <key>`. The custom provider (`setup.kind === 'byoEndpoint'` on the frontend)
takes a list of name + value headers; the backend is generic over the provider id, so any provider with a stored list
would send it.

- **`custom_headers/mod.rs`**: `CustomHeaders` (validated; only `validate` or a store read makes one), `validate` (the
  one validator, shared with the UI through the save command's typed per-row refusals), and `CloudCredentials` (key +
  headers). **`store.rs`**: the secret-store entry (`ai.customHeaders.<providerId>`, the whole list as JSON, names in
  the case typed), the two IPC commands, and `read_credentials_for_backend`.
- **Every request path takes `CloudCredentials`, ❌ never a bare key**, so none can carry one and forget the other:
  `AiBackend::remote` (all chat: `manager.rs::resolve_backend_inner` and `resolve_backend_with_model`, which serve Ask
  Cmdr, wake turns, the About card, folder suggestions, and both translate commands), `connection_check::list_models`
  (the settings check, `model_capabilities::fetch_catalog`, and `SilentStreamProbe::diagnose`, which holds the
  backend's `Arc<CloudCredentials>`), and `configure_ai` / `ManagerState`. `AiBackend::local` sends none.
- **Validation**: names are RFC 9110 tokens (`HeaderName::from_bytes`), values are `HeaderValue::from_str` (no CR, LF,
  or NUL), both trimmed; case-insensitive duplicates are refused; reserved names (`Host`, `Content-Length`,
  `Content-Type`, `Transfer-Encoding`, `Connection`, `Keep-Alive`, `Upgrade`, `TE`, `Trailer`, `Expect`,
  `Accept-Encoding`, `Proxy-*`) are refused in any case; a row with no name and no value is a blank and is skipped. A
  stored row that no longer parses is dropped on read with a warning naming no value.

**Decision**: the headers ride as reqwest DEFAULT headers on both clients (`client/http.rs::policy_guarded_http_client`
via genai's `WebConfig::with_default_headers`, and `list_models`' builder), not as `ChatOptions::with_extra_headers`.
**Why**: a default header reaches EVERY request the client makes (chat, streaming or not, every adapter), and reqwest
fills one only when the request didn't set that name, so the adapter's own auth header wins by construction. Extra
headers override instead, are chat-only, and Cmdr builds `ChatOptions` in four places (`suggestions.rs`,
`commands/search.rs`, `commands/selection.rs`, `genai_impl.rs::build_options`), easy to miss one. ❗ genai's `Headers` is
a case-sensitive map that `WebClient` appends pair by pair, so `authorization` beside the adapter's `Authorization` would
go out as TWO headers. `AuthData::RequestOverride` replaces ALL headers (the adapter's `Content-Type` too): not used.

**Decision**: a custom `Authorization` only without an API key. **Why**: no silent precedence. Both saves refuse the
pair (`CustomHeaderProblem::AuthorizationWithApiKey`, `AiApiKeyError::AuthorizationHeaderSet`), and as a backstop
`CloudCredentials::new` drops the custom one when a key exists. ❗ genai's OpenAI adapters send `Authorization: Bearer `
even for an EMPTY key (verified on genai 0.7.5, its OpenAI adapter's "adapter_shared.rs", 2026-12-04), which beats a default header,
so a keyless custom `Authorization` also goes out as a client-level `ChatOptions` extra header
(`keyless_authorization_override`), which genai merges over the adapter's by the exact name `Authorization`.

**Decision**: with custom headers set, both clients follow only same-origin redirects (scheme, host, port: the redirect
guard in `client/http.rs`). **Why**: reqwest strips only `Authorization`, `Cookie`, `Proxy-Authorization`, and
`WWW-Authenticate` on a cross-host hop, so an `Ocp-Apim-Subscription-Key` would ride a 3xx anywhere.

**Decision**: secrets are scrubbed from provider text where it's classified, in `map_genai_error(e, &credentials)`.
**Why**: a gateway may echo the request's headers into an error body, which then reaches the rail, the log
(`classify::not_an_ai_api`'s detail line), and a report. The body is scrubbed before it's logged or classified, and the
result again (`AiError::scrubbed`). genai's adapter streamers log that same body raw at Error, so
`logging::dispatch::never_logged` drops their lines and Cmdr logs its own scrubbed copy (`genai_impl.rs::map_stream_event`,
`client.rs::chat_completion_stream`). The regression net is `../agent_llm/leak_test.rs`, which sits with the topmost path.

Out of scope: gateways that mint short-lived tokens from a long-lived one (Copilot's own `copilot_internal` flow), and
MDM-pushed headers (a natural `managed.rs` follow-up).

## Key patterns

- Two install flags: `AiState.installed` AND `AiState.model_download_complete` -- both must be true.
- State persisted to `ai-state.json` in the app data dir (`~/Library/Application Support/.../ai/`).
- Stale PIDs from previous sessions are stopped on startup (alive -> SIGTERM/SIGKILL, dead -> state cleared).
- Stale partial downloads (>24 hours) cleaned up at startup.
- A missing runtime doesn't make an install incomplete while the app holds one (`is_fully_installed`): the next start puts it in place.
- Download guard: `download_in_progress` prevents concurrent downloads, and every start goes through the pure
  `install.rs::decide_start` so the latest choice wins. A start while an uncancelled download runs has nothing to add
  (`Ok`). A start while a CANCELLED download winds down (Local, then Off, then Local again quickly) waits on a `Notify`
  and then runs its own download, instead of returning `Ok` and leaving nothing running. A newer cancel while it waits
  (`download_cancels` moved) makes it give up as cancelled. The cancel flag is reset under the same lock that claims
  the download, ❌ never later in `do_download`, where a cancel landing in between would be wiped. Each start's promise
  reports its own download.
- Server logs written to `llama-server.log` in the AI dir for debugging.
- Cloud config (credentials, base_url, model, requires_api_key) stored in `ManagerState` so every request path reads it without settings files. The credentials (`CloudCredentials`: the key plus custom headers) come from the OS secret store (`api_keys.rs`, `custom_headers/`), read by `configure_ai`; `requires_api_key` mirrors the provider preset's `requiresApiKey` and drives the `resolve_backend` no-credentials gate, which a gateway's custom headers satisfy without a key.
- `configure_ai` is idempotent -- frontend calls it on startup and whenever any AI setting changes. Each push tells the wake loop: the run's first sends `WakeControl::ProviderConfigured` (the launch, which keeps the stored refusal streak), every later one `ProviderChanged` (lifts the backoff). `crates/cmdr-agent/src/wake/DETAILS.md` § Three.
- `ModelInfo` includes `kv_bytes_per_token` and `base_overhead_bytes` for frontend memory estimation.
- **Adding a local model**: add the GGUF to `AVAILABLE_MODELS` in `mod.rs` with those two fields, and set `DEFAULT_MODEL_ID` if it should be the default. A new default also changes the disk and memory sizes the Local LLM tooltip states (`settings.ai.tooltipLocal`: the RAM gauge's estimate at the default context size). Get the exact file size the entry needs with `curl -sIL "<url>" | grep -i content-length` — the download is only marked complete after that size verifies, so a wrong number means a truncated model never launches llama-server.

## Key decisions

**Decision**: Global `Mutex<Option<ManagerState>>` singleton instead of Tauri managed state.
**Why**: AI state needs to be accessed from both Tauri commands and internal init/shutdown paths. Tauri managed state requires an `AppHandle` to access, but `shutdown()` is called from the quit handler where threading constraints make it simpler to use a plain global. The `Option` allows lazy init -- `None` until `init()` runs.

**Decision**: Two separate install flags (`installed` + `model_download_complete`) rather than a single boolean.
**Why**: The download can be interrupted (crash, cancel, network loss). A partial 2 GB file on disk looks "installed" but is corrupt. `model_download_complete` is only set after file-size verification passes. This prevents launching llama-server with a truncated model, which would crash silently or produce garbage.

**Decision**: Frontend pushes AI config (provider, endpoint, model) to backend via `configure_ai`; Rust never reads it from `settings.json`. (The held consent revoke, § Cloud AI consent, is the one AI value read from that file, because it must hold before any push.)
**Why**: The frontend is the single source of truth for settings via `tauri-plugin-store`. Having Rust also read `settings.json` directly would create a second reader with potential format/timing mismatches.

**Decision**: `init()` only sets up directories and cleans stale PIDs. Server start is deferred to `configure_ai`.
**Why**: The frontend needs to load settings before the backend knows which provider to use. The ~500ms delay is negligible.

**Decision**: Port discovery via `bind(:0)` then pass to llama-server, instead of letting llama-server pick its own port.
**Why**: llama-server doesn't have a reliable way to report its chosen port back to the parent.

**Decision**: Bundle pre-extracted individual binaries in `resources/ai/` instead of a `.tar.gz` archive.
**Why**: Apple notarization inspects inside archives and rejects unsigned binaries.

**Decision**: Suggestion sanitization strips bullets, markdown, numbering, and deduplicates case-insensitively.
**Why**: Small LLMs (3B params) inconsistently follow formatting instructions.

**Decision**: Default provider is `local` (temporary). **Why**: Matches the current onboarding toast flow. Long-term
direction is to make OpenAI-compatible the primary recommended path, with local LLM as the secondary option for
privacy-focused users. The architecture doesn't fight this switch: it's just a default value change.

**Decision**: Use `genai` crate as the chat client instead of hand-rolled `reqwest` JSON.
**Why**: We hit two production bugs that were per-provider quirks: (1) GPT-5/o-series chat models reject any non-default `temperature` (HTTP 400), and (2) `gpt-*-pro` / `*-codex` models only respond on `/v1/responses`, not `/v1/chat/completions` (HTTP 404). Each new model adds another quirk. `genai` normalizes ~20 providers, auto-routes Responses-API models, and gives us Anthropic / Gemini / xAI / OpenRouter for free with the same code path. Tradeoff: a solo-maintainer crate (`Cargo.toml` is authoritative for the pin); mitigated by it being MIT/Apache-2.0 + small enough to patch, as we do.

**Decision**: Streaming uses `tauri::ipc::Channel<T>` per call, not the global `app.emit` pattern that downloads use.
**Why**: User can open the new-folder dialog, cancel, and reopen quickly. Two streams could overlap if we used a global event: listeners from the second open would see chunks from the first. Channel scopes the events to a single command invocation, eliminating the race. Tauri 2 docs explicitly recommend `Channel<T>` for streaming events from a command.

**Decision**: Streaming command `stream_folder_suggestions` always returns `Ok(())`; all signaling (suggestions, completion, cancellation, failure) goes through `Channel<SuggestionStreamEvent>`.
**Why**: Mixing IPC `Result<_, String>` with channel events would split the error contract. One signaling path is simpler for both Rust and TypeScript callers. `#[tauri::command]` requires the `Result` return type purely for syntactic reasons here.

**Decision**: Line-buffering and sanitization happen in Rust (`StreamingSanitizer`), not in the frontend.
**Why**: AGENTS.md principle "smart backend, thin frontend." Sanitization rules (markdown stripping, numbering detection, dedupe by case-insensitive existing-names + emit-history) are non-trivial; replicating them in TypeScript would create two authorities that drift. Frontend just renders strings.

**Decision**: Cancellation via explicit `cancel_folder_suggestions` command + `tokio_util::sync::CancellationToken`, not implicit drop detection on the Channel.
**Why**: Tauri 2's `Channel::send` is fire-and-forget into the IPC queue. It does NOT report frontend handler GC or webview destruction back to the backend. Without an explicit cancel signal, the backend would keep streaming after the user closes the dialog, billing cloud providers and pegging local-LLM compute. `CancellationToken::cancel` is itself idempotent, so the same token can be canceled by an explicit cancel call AND by an implicit `Channel::send` failure in the same tick. Both succeed.

**Decision**: Cancel-token registry (`STREAM_CANCEL_TOKENS`) is a separate `LazyLock<Mutex<HashMap>>` in `stream_registry.rs`, not part of `ManagerState`.
**Why**: Streaming task lifecycle is orthogonal to file-manager AI state. Keeping it isolated lets us drop entries on task end without holding the wider `MANAGER` lock and without inflating `ManagerState`.

## Gotchas

**Gotcha**: Only **local** AI requires Apple Silicon. Cloud AI (BYOK OpenAI / Anthropic / Gemini / any OpenAI-compatible endpoint) works on Intel Macs too. Don't gate the whole AI subsystem on `is_local_ai_supported()` — gate only the local-specific code paths (`start_ai_server`, `start_ai_download`, and the `Offer` branch of `compute_ai_status` in `manager.rs`). The frontend has its own short-circuit: `ai-state.svelte.ts::initAiState` returns early when `ai.provider === "cloud"` so the install toast never fires for cloud users, regardless of arch. A previous version of `get_ai_status` returned `Offer` on Intel because the default provider is `"local"`; users saw the download toast and only learned their hardware couldn't run it after clicking Download and hitting the `start_ai_download` rejection. Now `compute_ai_status` gates `Offer` on `local_ai_supported`.

**Gotcha**: `genai` requires `base_url` to end with `/`. Without the trailing slash, `Url::join("chat/completions")` strips the last segment and you'd hit `https://api.openai.com/chat/completions` (404) instead of `/v1/chat/completions`. `client.rs::build_client` normalizes by appending `/` if missing.

**Gotcha**: `configure_ai` / `check_ai_connection` reject a `cloud_base_url` whose scheme is plain `http://` when the host is non-loopback AND an API key or a custom header is set (`validate_ai_base_url` in `connection_check.rs`). This stops a BYOK key from being POSTed in an `Authorization: Bearer` header over plaintext to an arbitrary host (a real key-exfil path if a user pastes a malicious "free proxy" endpoint). Loopback hosts (`localhost`/`127.0.0.1`/`::1`) keep `http://` so the Ollama / LM Studio presets work, and no key and no headers is allowed over `http://` (no secret to leak). Don't remove the check or relax it to "warn only" — the rejection is the gate.

**Gotcha**: `genai` auto-routes `gpt-5*`, `*-codex`, `*-pro` to the Responses API, but `o1*`/`o3*`/`o4*`/`chatgpt-*` stay on Chat Completions even though they also reject custom `temperature`. We layer `is_openai_chat_reasoning_model()` on top to strip `temperature`/`top_p` and substitute `ReasoningEffort::Low` for those. The heuristic also matches `gpt-5*` as defense-in-depth in case `genai`'s routing rule changes. The o-series arms stay after OpenAI's own API drops them (`o3`, the last, retires 2026-12-11): Azure OpenAI, OpenRouter, and proxies keep serving those ids, and without the arms they'd get `temperature` and a 400. No live smoke covers this branch; the offline `o3_chat_reasoning_model_omits_temperature` mock does.

**Decision**: `chat_completion` and `chat_completion_stream` send `ReasoningEffort::Low` to `gpt-oss` (matched on the id's last path segment, so any host's prefix works), and keep `temperature` / `top_p`. **Why**: it thinks at medium by default, which could spend a translate call's 300 tokens and the 1,200-token retry with nothing left for the answer (a Groq nightly came back empty twice in a row at 200 and 800, 2026-11-06). Its hosts take the sampling knobs, unlike OpenAI's own reasoning models. Groq and Cerebras document `reasoning_effort: "low"` for it, and Ollama and Fireworks document the field in general (verified on each host's docs, 2026-12-22; not run live). This lives in `adjust_for_short_answer`, outside `adjust_for_model`, because the agent shares the latter and its `ProviderDefault` must stay the provider's own.

**Gotcha**: For reasoning models, `max_tokens` (`max_output_tokens` on Responses API) covers reasoning + visible answer combined. Real-world finding: at `ReasoningEffort::Low`, `gpt-5-mini` consumed all 40 tokens thinking and emitted no `output_text`, so `first_text()` returned `None`. Both translate commands now request `max_tokens=300` (search bumped from 200; selection already 300) AND call `chat_completion_with_empty_retry`, which on an `EmptyResponse` retries ONCE with 4× the budget (capped at 2000) — a provider-agnostic guard that reacts to the symptom instead of maintaining a never-complete reasoning-model name list. When the retry is still empty, `chat_completion` surfaces the typed `AiError::EmptyResponse`, which becomes a specific "the AI came back empty, try a faster model" toast. `suggestions.rs` (`max_tokens=150`) stays graceful-empty since folder suggestions are nice-to-have and don't use the retry helper. Picking a non-reasoning model (the default `gpt-4.1-mini`) sidesteps this entirely.

**Gotcha**: `tauri::async_runtime::spawn` is used in `configure_ai` and `start_ai_server` instead of `tokio::spawn`.
**Why**: These may run during Tauri setup before the tokio runtime is fully available. `tauri::async_runtime::spawn` uses Tauri's own runtime which is always ready at that point.

**Gotcha**: `stream_folder_suggestions` ends a failed stream with a bare `Failed` event, never an `Err` or a message.
**Why**: AI suggestions are a nice-to-have enhancement. Ending quietly hides the failure; the cause goes to the log.

**Gotcha**: `configure_ai` must NOT block. Only the health check runs async via `tauri::async_runtime::spawn`.
**Why**: Health check polling takes 5-60s. Blocking would freeze the frontend on startup.

**Gotcha**: The process spawn and `child_pid` assignment must happen synchronously inside the MANAGER lock.
**Why**: Previously, spawn happened inside an async task, creating a race window where a process existed but wasn't tracked in `child_pid`. Rapid provider switching (Local → OpenAI → Local → OpenAI) could orphan processes that survived app quit. Fixed by splitting into `spawn_and_track_server` (sync, inside lock) + `wait_for_server_health` (async).

**Gotcha**: `wait_for_server_health` kills the process on timeout or early death. Don't remove that cleanup.
**Why**: Without it, a process that fails health check would be orphaned (PID tracked but never cleaned up until explicit stop).

**Gotcha**: `Channel::send` returns `Err` only when the webview itself is gone (window closed); it succeeds silently after the JS-side handler is GC'd. Don't rely on send failure for liveness: use the explicit `cancel_folder_suggestions` command. Send-error in the streaming-suggestion `try_emit` callback triggers the cancel token as defense-in-depth implicit cancel.

**Gotcha**: Cancel via `tokio::select!` drops the in-flight `stream.next()` future. For `genai`'s reqwest-backed SSE this is the desired terminal action: closes the connection, cuts billing. Single-poll cancel-safety is the only model we rely on; we never resume a previously-canceled stream.

**Gotcha**: `wiremock` does not chunk-deliver SSE bodies in distinct frames; it writes the whole body in one HTTP response. That gives false confidence we'd be exercising multi-chunk parse paths. `client_streaming_test.rs` uses an `axum`-based mock SSE server with `tokio::time::sleep` between frames instead.

## Dependencies

External: `genai` (chat normalization), `reqwest` (download streaming + `health_check`), `tokio`, `tokio-util` (`CancellationToken`), `libc`, `futures_util`
Dev: `wiremock` (HTTP mock for `client_integration_test.rs`); `axum` is used in test-only mode for `client_streaming_test.rs`'s SSE mock.
Internal: `crate::ignore_poison::IgnorePoison`, `crate::file_system::get_file_at`
