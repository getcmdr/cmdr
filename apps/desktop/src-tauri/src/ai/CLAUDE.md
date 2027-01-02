# AI subsystem

Three modes: Off,
Cloud AI (BYOK, any OpenAI-compatible endpoint), and Local LLM (on-device llama-server, Apple Silicon only).
`ai.provider` alone says whether AI is on.

Frontend counterpart: `apps/desktop/src/lib/ai/CLAUDE.md`.

## Module map

The local-AI lifecycle is split by concern around ONE shared singleton: `state.rs` owns the
`Mutex<Option<ManagerState>>` and `ai-state.json`, and `manager.rs` (facade), `install.rs`, `server.rs`,
`connection_check.rs`, `runtime_fetch.rs`, `on_demand.rs` (idle unload), and `stream_registry.rs` borrow through its `MANAGER` lock; ❌ no second copy of that
state. `download.rs`, `extract.rs`, `runtime_pin.rs`, and `process.rs` are stateless leaves. Layers: `client` → `on_demand` → `server` → `runtime_fetch` → `state`, ❌ never upward.

`client.rs` is the cloud-side `genai` client (`AiBackend`; routing, error classing, transport in
`client/{routing,classify,http}.rs`), logged via `llm_log/CLAUDE.md`; `cloud_consent.rs`, `effects.rs` (stops above `ai`, handed in), `managed.rs` (MDM),
`model_capabilities.rs`, `api_keys.rs`, `custom_headers/`, `suggestions.rs`, `translate_error.rs`,
and the test-only `smoke_providers.rs`.

## Must-knows

- **Every LLM backend comes from `resolve_backend(app)` (managed policy, then cloud consent)**, and every request
  re-asks the policy (`check_managed_policy`): a backend outlives its resolution. `AiBackend::remote` stays
  `pub(in crate::ai)`. DETAILS.md § Managed policy.
- **Bump `CLOUD_AI_CONSENT_VERSION` on a material copy change, with a notice of exactly what changed** since the
  version each person agreed to (`change_since`). DETAILS.md § Cloud AI consent.
- **Only local AI requires Apple Silicon (and macOS 14+).** Gate only local paths (`start_ai_server`,
  `start_ai_download`, `begin_start`, `compute_ai_status`'s `Offer`) on `is_local_ai_supported()`: cloud AI runs on Intel.
- **Unknown model names fall onto OpenAI chat-completions** (`remote_model_iden`), never `genai`'s default Ollama
  adapter, which 404s against an OpenAI endpoint.
- **A stored key or custom header value never crosses IPC to a webview.** Commands take a PROVIDER ID and read it
  backend-side. ❌ Never add a secret-returning command or a key param back. `docs/security.md` § "AI API keys".
- **Every request path takes `CloudCredentials` (key + custom headers), ❌ never a bare key.** Headers ride as reqwest
  default headers, cross-origin redirects stop while any is set, and provider text is scrubbed in `map_genai_error`.
  DETAILS.md § Custom headers.
- **Don't relax the `http://` base-URL gate.** `validate_ai_base_url` rejects plaintext `http://` to a non-loopback
  host when a key or custom header is set (exfil to a "free proxy"). Loopback keeps `http://`.
- **A model id lives in `smoke_providers.rs` only** (refresh recipe in its header).
- **A red `gemini-smoke` means the model is gone; a WARN means Google flaked.** ❌ Never loosen it.
- **Classify a provider failure by status and headers, never its sentence.** `map_genai_error` must cover BOTH
  `genai` shapes: `Web{Adapter,Model}Call` AND the `WebStream` boxing an `HttpError`. Miss the stream one and
  every streaming failure is a `ServerError`.
- **`genai` needs `base_url` ending in `/`** (`build_client` appends it), or it 404s.
- **Spawn + `child_pid` assignment stay synchronous inside the MANAGER lock** (`spawn_and_track_server`): async
  orphans llama-servers. Keep `wait_for_server_health`'s stops.
- **Every local request holds a `LocalLease`** (`on_demand`) to its end, a stream's too, or an idle unload cuts it
  short. Internal stops use `server::stop_server`: the `stop_ai_server` command is the sticky Stop. DETAILS.md § Idle unload.
- **Every start runs `prepare_runtime` first**, which swaps in or verifies llama.cpp. ❌ Never write its files in place, or
  run one that matches neither the pin nor our signature. DETAILS.md § The downloaded runtime.
- **Two install flags both required** (`installed` AND size-verified `model_download_complete`).
- **`configure_ai` must NOT block** (it freezes startup). It and `start_ai_server` use `tauri::async_runtime::spawn`,
  not `tokio::spawn`: both may run before tokio is ready.
- **Cancellation needs the explicit `cancel_folder_suggestions` command** + `CancellationToken`, never `Channel::send`
  failure: `send` succeeds after the JS handler is GC'd.
- **A provider call registers BEFORE its gates** (`CallRegistration`), so turning cloud AI off ends it.
- **A failed suggestion stream ends in `Failed`**, never `Err`.

Read `DETAILS.md` before any non-trivial work here.
