//! AI manager facade: lifecycle, status, provider config, and backend resolution.
//!
//! The thin coordinator over the AI subsystem's concern modules. It owns the
//! cross-cutting commands (`init` / `shutdown`, `get_ai_status`, `configure_ai`,
//! `get_ai_runtime_status`) and the provider-routing decision (`resolve_backend`),
//! and delegates the rest:
//!
//! - shared state + persistence + model info → [`super::state`]
//! - model download / uninstall → [`super::install`]
//! - llama-server process lifecycle → [`super::server`]
//! - cloud-endpoint probing + URL safety → [`super::connection_check`]
//! - cancellation registry → [`super::stream_registry`]
//!
//! Each concern module's Tauri commands are registered directly from there (`ipc.rs`):
//! the `#[tauri::command]` macro's generated helper items don't survive a `pub use`, so
//! re-exporting wouldn't make the IPC path work. The handful of plain-fn callers that
//! still reach in via `ai::manager::…` (`get_provider`, the stream-cancel registry) are
//! covered by the re-exports just below.
//!
//! Uses `is_local_ai_supported()` to gate local-only operations (requires Apple Silicon).

use super::custom_headers::CloudCredentials;
use super::process::{kill_process, kill_stale_llama_servers};
use super::state::{
    MANAGER, ServerEvent, ServerEvents, download_size_bytes, get_ai_dir, get_cloud_config, get_current_model,
    is_fully_installed, load_state, new_manager_state, save_state,
};
use super::{
    AiServerDown, AiServerReady, AiStarting, AiStatus, AiTranslateError, AiTranslateErrorKind, is_local_ai_supported,
};
use crate::ignore_poison::IgnorePoison;
use crate::managed_policy::{AiDestination, ManagedAiRefusal, ManagedPolicy};
use cmdr_fs::log_private::LogPrivate;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

// --- Re-exports keeping the `ai::manager::…` path stable for the facade's non-command
// callers. The Tauri command fns live in their concern modules and are registered from
// there (`ipc.rs`), because the `#[tauri::command]` macro's generated helper items don't
// travel through a `pub use`. These plain re-exports cover the rest:
// `get_provider` (commands/selection.rs) and the stream-cancellation registry (suggestions.rs).

pub(super) use super::install::cleanup_stale_partial_download;
use super::on_demand::LocalServerState;
use super::server::{begin_start, stop_server};
pub use super::state::get_provider;
pub use super::stream_registry::cancel_stream;
pub(super) use super::stream_registry::{register_stream, unregister_stream};

/// Initializes the AI manager. Called once on app startup.
///
/// Only sets up directories, cleans stale PIDs, and spawns the idle watcher
/// (`on_demand::watch_idle`). Does NOT start the server. Server start is triggered later by
/// `configure_ai` when the frontend pushes settings.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let ai_dir = get_ai_dir(app);
    let state = load_state(&ai_dir);

    let mut manager = MANAGER.lock_ignore_poison();
    let mut fresh = new_manager_state(ai_dir, state);
    fresh.events = Some(server_events(app.clone()));
    fresh.runtime_source = super::extract::RuntimeSource::locate(app);
    *manager = Some(fresh);

    // Belt-and-suspenders: stop ALL llama-server processes from our AI directory,
    // not just the tracked PID. Catches orphans from race conditions or crashes.
    if let Some(ref m) = *manager {
        kill_stale_llama_servers(&m.ai_dir);
    }

    // Clean up tracked PID from a previous session
    if let Some(ref mut m) = *manager
        && m.state.pid.is_some()
    {
        m.state.pid = None;
        m.state.port = None;
        save_state(&m.ai_dir, &m.state);
    }

    // Clean up stale partial downloads (older than 24 hours)
    if let Some(ref mut m) = *manager {
        cleanup_stale_partial_download(m);
    }
    drop(manager);
    tauri::async_runtime::spawn(super::on_demand::watch_idle(&MANAGER));

    log::debug!("AI manager: initialized (server start deferred until configure_ai)");
}

/// The webview side of the server's lifecycle events, around the app handle.
fn server_events<R: Runtime>(app: AppHandle<R>) -> ServerEvents {
    std::sync::Arc::new(move |event| {
        let _ = match event {
            ServerEvent::Starting => AiStarting.emit(&app),
            ServerEvent::Ready => AiServerReady.emit(&app),
            ServerEvent::Down => AiServerDown.emit(&app),
        };
    })
}

/// Shuts down the AI server. Called on app quit.
/// Fire-and-forget SIGKILL; the app is exiting so no need to reap the zombie.
pub fn shutdown() {
    let mut manager = MANAGER.lock_ignore_poison();
    if let Some(ref mut m) = *manager {
        if let Some(token) = m.start_cancel.take() {
            token.cancel();
        }
        if let Some(pid) = m.child_pid.take() {
            kill_process(pid);
        }
    }
}

/// Returns the current AI status.
#[tauri::command]
#[specta::specta]
pub fn get_ai_status() -> AiStatus {
    let manager = MANAGER.lock_ignore_poison();
    let Some(m) = manager.as_ref() else {
        return AiStatus::Unavailable;
    };
    compute_ai_status(
        &crate::managed_policy::current(),
        &m.provider,
        m.state.installed,
        super::on_demand::current_server_state(m).serves_requests(),
        m.state.dismissed_until,
        is_local_ai_supported(),
        current_unix_seconds(),
    )
}

/// Pure decision function for [`get_ai_status`]. Split out so the global `MANAGER` lock
/// and the compile-time `cfg!(target_arch)` gate don't have to participate in tests.
fn compute_ai_status(
    policy: &ManagedPolicy,
    provider: &str,
    installed: bool,
    serves_requests: bool,
    dismissed_until: Option<u64>,
    local_ai_supported: bool,
    now_secs: u64,
) -> AiStatus {
    if provider == "off" || policy.ai_destination(&AiDestination::LocalServer).is_err() {
        return AiStatus::Unavailable;
    }
    if installed && serves_requests {
        return AiStatus::Available; // running, loading, or loads on the next request
    }
    if installed {
        return AiStatus::Unavailable; // stopped, or its last start didn't work
    }
    // Not installed. Only offer the local-model download if the hardware can run it;
    // otherwise the user sees the toast, clicks Download, and only then discovers
    // `start_ai_download` rejects with "Local AI not supported on this hardware".
    // Cloud AI is unaffected: the frontend short-circuits this status path when
    // `ai.provider === "cloud"` (see `ai-state.svelte.ts::initAiState`).
    if !local_ai_supported {
        return AiStatus::Unavailable;
    }
    if let Some(until) = dismissed_until
        && now_secs < until
    {
        return AiStatus::Unavailable;
    }
    AiStatus::Offer
}

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Resolves the configured AI provider into either a ready-to-use [`AiBackend`](super::client::AiBackend) or
/// a reason why one couldn't be built.
///
/// Centralizes the provider-routing logic so callers (`suggestions.rs`,
/// `commands/search.rs`) just match on the variants and decide whether the case
/// should be hard-error or graceful-empty.
pub enum BackendResolution {
    /// `provider = "off"`: AI features are turned off.
    Off,
    /// `provider = "cloud"`, but the user hasn't turned on "Allow cloud AI" (or turned it off).
    /// Decided before any key or endpoint check: consent precedes setup.
    NoCloudConsent,
    /// Provider is set but missing config (e.g. local server not running, cloud key blank).
    /// Includes a human-readable reason suitable for error toasts.
    NotConfigured(&'static str),
    /// Backend is ready to use.
    Ready(super::client::AiBackend),
    /// Provider value isn't recognized.
    UnknownProvider(String),
    /// The organization's managed policy refuses this provider or endpoint. Decided before
    /// consent, key, and endpoint, so the user sees the reason they can't change themselves.
    Managed(ManagedAiRefusal),
}

/// The ONE place an LLM backend comes from, and so the one place the managed policy's typed
/// reason is produced (the client re-checks per request) and cloud consent is enforced
/// (`super::cloud_consent`). Taking the app handle is what makes that structural: no caller can
/// resolve a backend without the consent read, and `AiBackend::remote` is private to `ai/`.
/// Consent is read only when the provider is cloud, and outside the `MANAGER` lock.
pub fn resolve_backend<R: Runtime>(app: &AppHandle<R>) -> BackendResolution {
    let provider = get_provider();
    let cloud_consent = provider == "cloud" && super::cloud_consent::cloud_consent_from_app(app);
    let (credentials, base_url, model) = get_cloud_config();
    resolve_backend_inner(
        &crate::managed_policy::current(),
        &provider,
        local_server_state(),
        credentials,
        base_url,
        model,
        super::state::get_cloud_requires_api_key(),
        cloud_consent,
    )
}

/// Like [`resolve_backend`], but substitutes a dedicated `model_override` onto the
/// resolved CLOUD backend — the Ask Cmdr interactive slot's own model choice. `None` (or a
/// local provider, whose model is fixed) resolves exactly like [`resolve_backend`]. The
/// slot layers a model choice OVER the shared `ai/` provider config (readiness, keys, base
/// URL, consent, on/off all come from `resolve_backend`), so it never forks provider management
/// (agent decision D49).
pub fn resolve_backend_with_model<R: Runtime>(app: &AppHandle<R>, model_override: Option<&str>) -> BackendResolution {
    let base = resolve_backend(app);
    match model_override {
        Some(model) if !model.is_empty() && get_provider() == "cloud" => match base {
            // Rebuild the ready cloud backend with the slot's model; the adapter is still
            // chosen from the model name inside `AiBackend::remote`.
            BackendResolution::Ready(_) => {
                let (credentials, base_url, _model) = get_cloud_config();
                BackendResolution::Ready(super::client::AiBackend::remote(
                    credentials,
                    base_url,
                    model.to_string(),
                ))
            }
            other => other,
        },
        _ => base,
    }
}

impl BackendResolution {
    /// Maps a resolution onto the translate-command surface, where every
    /// non-ready case is a typed [`AiTranslateError`] the dialog toasts (the
    /// `kind` is what the frontend branches on). Used via
    /// [`resolve_translate_backend`].
    pub fn into_translate_result(self) -> Result<super::client::AiBackend, AiTranslateError> {
        use AiTranslateErrorKind as K;
        match self {
            BackendResolution::Ready(b) => Ok(b),
            BackendResolution::Off => Err(AiTranslateError::new(
                K::Off,
                "AI is not configured. Enable an AI provider in settings.",
            )),
            BackendResolution::NoCloudConsent => Err(AiTranslateError::new(
                K::NoCloudConsent,
                "Cloud AI isn't allowed in Settings > AI.",
            )),
            BackendResolution::NotConfigured(reason) => Err(AiTranslateError::new(K::NotConfigured, reason)),
            BackendResolution::UnknownProvider(p) => Err(AiTranslateError::new(
                K::UnknownProvider,
                format!("Unknown AI provider: {p}"),
            )),
            BackendResolution::Managed(refusal) => Err(AiTranslateError::from_refusal(refusal)),
        }
    }

    /// Maps a resolution onto the graceful-empty surface used by nice-to-have
    /// features (folder suggestions): the backend when ready, else `None` after
    /// logging the reason at debug. `context` labels the log line.
    pub fn ready_or_log(self, context: &str) -> Option<super::client::AiBackend> {
        match self {
            BackendResolution::Ready(b) => Some(b),
            BackendResolution::Off => {
                log::debug!("{context}: provider is off, returning empty");
                None
            }
            BackendResolution::NoCloudConsent => {
                log::debug!("{context}: cloud AI isn't allowed, returning empty");
                None
            }
            BackendResolution::NotConfigured(reason) => {
                log::debug!("{context}: backend not configured ({reason}), returning empty");
                None
            }
            BackendResolution::UnknownProvider(p) => {
                log::debug!("{context}: unknown provider '{p}', returning empty");
                None
            }
            BackendResolution::Managed(refusal) => {
                log::debug!("{context}: the organization's policy refuses it ({refusal:?}), returning empty");
                None
            }
        }
    }
}

/// Resolves the AI backend for a translate command, mapping every non-ready case
/// to a typed [`AiTranslateError`] the dialog can toast.
///
/// When `cloud_only`, rejects any provider other than `cloud` up front: selection
/// AI needs a cloud model (small local models can't reliably handle a 200+-name
/// folder sample plus the structured prompt). The frontend hides the AI chip when
/// `ai.provider !== 'cloud'`, so this gate is the belt-and-braces check for a
/// misconfigured frontend or an automation caller. Because a non-cloud provider
/// (including `off`) is rejected here, the cloud path only ever reaches
/// [`BackendResolution::into_translate_result`] with `Ready`/`NoCloudConsent`/`NotConfigured`/`Managed`.
pub fn resolve_translate_backend<R: Runtime>(
    app: &AppHandle<R>,
    cloud_only: bool,
) -> Result<super::client::AiBackend, AiTranslateError> {
    if cloud_only && get_provider() != "cloud" {
        return Err(cloud_only_refusal(&crate::managed_policy::current()));
    }
    resolve_backend(app).into_translate_result()
}

/// Why a cloud-only feature can't run on a non-cloud provider: the organization's reason when its
/// policy rules out every cloud host (so nobody is told to pick a provider they can't), else the
/// setup hint.
fn cloud_only_refusal(policy: &ManagedPolicy) -> AiTranslateError {
    match policy.any_cloud_refusal() {
        Some(refusal) => AiTranslateError::from_refusal(refusal),
        None => AiTranslateError::new(
            AiTranslateErrorKind::NotConfigured,
            "AI selection needs a cloud provider. Set one in Settings > AI.",
        ),
    }
}

/// Pure provider-resolution decision, split out so the global `MANAGER` lock doesn't have to
/// participate in tests (mirrors `compute_ai_status`).
///
/// The managed policy is checked FIRST, for every provider (`DisableAI` refuses even `off`, so a
/// caller names the organization's reason), then for cloud against the configured endpoint. Cloud
/// consent follows, before the key and endpoint: nothing about the service matters until the user
/// allowed sending to it. Local and off ignore it.
///
/// The empty-key → `NotConfigured` gate applies ONLY when the provider needs a key
/// (`requires_api_key`). Keyless OpenAI-compatible endpoints (Ollama, LM Studio, a custom
/// endpoint) legitimately have no key, so they resolve to `Ready` on a non-empty base URL.
#[allow(
    clippy::too_many_arguments,
    reason = "a pure decision over every input it reads, for tests"
)]
fn resolve_backend_inner(
    policy: &ManagedPolicy,
    provider: &str,
    local: LocalServerState,
    credentials: CloudCredentials,
    base_url: String,
    model: String,
    requires_api_key: bool,
    cloud_consent: bool,
) -> BackendResolution {
    // The organization's answer comes first: nothing about consent or setup matters when the
    // policy refuses, and the user should see the reason they can't change themselves.
    if let Err(refusal) = policy.ai_destination(&AiDestination::LocalServer) {
        return BackendResolution::Managed(refusal);
    }
    match provider {
        "off" => BackendResolution::Off,
        // An unloaded model is ready too: the backend loads it on the request (`on_demand`).
        "local" => match local {
            state if state.serves_requests() => BackendResolution::Ready(super::client::AiBackend::local_on_demand()),
            LocalServerState::NotInstalled => {
                BackendResolution::NotConfigured("The local model isn't installed. Download it in Settings > AI.")
            }
            LocalServerState::Failed => {
                BackendResolution::NotConfigured("The local model couldn't start. Try again in Settings > AI.")
            }
            _ => BackendResolution::NotConfigured("Local AI is stopped. Start it in Settings > AI."),
        },
        "cloud" => {
            if let Err(refusal) = policy.ai_destination(&super::client::remote_destination(&base_url)) {
                BackendResolution::Managed(refusal)
            } else if !cloud_consent {
                BackendResolution::NoCloudConsent
            } else if requires_api_key && !credentials.carries_secret() {
                // A gateway's custom headers stand in for a key (`CloudCredentials::carries_secret`).
                BackendResolution::NotConfigured("Cloud AI API key not configured. Add it in settings.")
            } else if base_url.is_empty() {
                BackendResolution::NotConfigured("Cloud AI endpoint not configured. Add it in settings.")
            } else {
                BackendResolution::Ready(super::client::AiBackend::remote(credentials, base_url, model))
            }
        }
        other => BackendResolution::UnknownProvider(other.to_string()),
    }
}

/// The local server's state, read under the lock (`on_demand::current_server_state`).
fn local_server_state() -> LocalServerState {
    let manager = MANAGER.lock_ignore_poison();
    manager
        .as_ref()
        .map_or(LocalServerState::Stopped, super::on_demand::current_server_state)
}

/// Runtime status of the AI subsystem, returned to frontend.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AiRuntimeStatus {
    /// What the Server row shows. `server_running` / `server_starting` are its two loaded cases,
    /// kept for the readers that only ask "is it up".
    pub server_state: LocalServerState,
    /// Seconds until the idle unload while the model is loaded and unused, else `None` (the
    /// setting is off, or a request is using it).
    pub unloads_in_secs: Option<u64>,
    pub server_running: bool,
    pub server_starting: bool,
    pub pid: Option<u32>,
    pub port: Option<u16>,
    pub model_installed: bool,
    pub model_name: String,
    pub model_size_bytes: u64,
    /// What setting up local AI would download now: the model and the runtime, minus what's there.
    pub download_size_bytes: u64,
    pub download_in_progress: bool,
    pub local_ai_supported: bool,
    pub kv_bytes_per_token: u64,
    pub base_overhead_bytes: u64,
}

/// Returns the full runtime status of the AI subsystem.
#[tauri::command]
#[specta::specta]
pub fn get_ai_runtime_status() -> AiRuntimeStatus {
    let model = get_current_model();
    let manager = MANAGER.lock_ignore_poison();
    match &*manager {
        Some(m) => {
            let server_state = super::on_demand::current_server_state(m);
            AiRuntimeStatus {
                server_state,
                unloads_in_secs: super::on_demand::unloads_in(m, server_state, tokio::time::Instant::now())
                    .map(|left| left.as_secs()),
                server_running: server_state == LocalServerState::Running,
                server_starting: server_state == LocalServerState::Loading,
                pid: m.child_pid,
                port: m.state.port,
                model_installed: is_fully_installed(m),
                model_name: model.display_name.to_string(),
                model_size_bytes: model.size_bytes,
                download_size_bytes: download_size_bytes(m, model),
                download_in_progress: m.download_in_progress,
                local_ai_supported: is_local_ai_supported(),
                kv_bytes_per_token: model.kv_bytes_per_token,
                base_overhead_bytes: model.base_overhead_bytes,
            }
        }
        None => AiRuntimeStatus {
            server_state: LocalServerState::Stopped,
            unloads_in_secs: None,
            server_running: false,
            server_starting: false,
            pid: None,
            port: None,
            model_installed: false,
            model_name: model.display_name.to_string(),
            model_size_bytes: model.size_bytes,
            download_size_bytes: model.size_bytes,
            download_in_progress: false,
            local_ai_supported: is_local_ai_supported(),
            kv_bytes_per_token: model.kv_bytes_per_token,
            base_overhead_bytes: model.base_overhead_bytes,
        },
    }
}

/// Outcome of a [`configure_ai`] call. Carries the secret-store failure (if any) rather than
/// failing the whole call: the rest of the config still applies, and the frontend needs the typed
/// error to tell the user their keyring is locked.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureAiOutcome {
    /// Set when the provider's key exists but couldn't be read from the OS secret store.
    pub secret_store_error: Option<super::api_keys::AiApiKeyError>,
}

/// The provider this build can honor. `local` on a build that ships no model runtime (a
/// `settings.json` carried over from a Mac) is `off`: nothing can start a server there, so holding
/// `local` would answer every AI call with "start it in settings" and no setting to start it in.
/// The frontend's settings store reads the value the same way (`unofferedOption`), so the two agree.
fn honored_provider(provider: String, local_ai_offered: bool) -> String {
    match provider.as_str() {
        "local" if !local_ai_offered => "off".to_string(),
        _ => provider,
    }
}

/// Whether `configure_ai` already ran in this process: its first call is the launch, which the
/// wake loop tells apart from a settings change (`WakeControl::ProviderConfigured`).
static CONFIGURED_THIS_RUN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Stores provider + context size + idle-unload setting + cloud config in manager state.
/// If provider is `local`, the model is installed, the hardware is supported, and the model
/// should stay loaded (`unload_when_idle` off, no Stop, no failed start), starts the server in a
/// background task; with `unload_when_idle` on it loads on the first request instead. If provider
/// is NOT `local` and a server is running, stops it. A changed `unload_when_idle` applies at once:
/// the idle watcher re-decides, and turning it off loads an unloaded model. Returns immediately.
///
/// Takes a provider ID, NOT a key: the BYOK key and any custom headers are read here from the OS
/// secret store, so they never travel through a webview. See `api_keys.rs` and `custom_headers/`.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::too_many_arguments,
    reason = "an IPC command's flat argument list is its wire shape (`tauri-commands/settings.ts::configureAi`)"
)]
pub fn configure_ai<R: Runtime>(
    app: AppHandle<R>,
    provider: String,
    context_size: u32,
    cloud_provider_id: String,
    cloud_base_url: String,
    cloud_model: String,
    cloud_requires_api_key: bool,
    unload_when_idle: bool,
) -> Result<ConfigureAiOutcome, String> {
    let provider = honored_provider(provider, crate::platform::capabilities().local_ai);
    log::debug!(
        "AI configure: provider={provider}, context_size={context_size}, cloud_provider={cloud_provider_id}, base_url={base_url}, model={cloud_model}, requires_api_key={cloud_requires_api_key}, unload_when_idle={unload_when_idle}",
        base_url = LogPrivate::host(&cloud_base_url),
    );

    let (cloud_credentials, secret_store_error) =
        super::custom_headers::read_credentials_for_backend(&cloud_provider_id);

    // Guard the BYOK key and custom headers against plaintext exfiltration before we store
    // config that every cloud request will later send them with. Only enforced for the cloud
    // provider with a non-empty base URL.
    if provider == "cloud" && !cloud_base_url.is_empty() {
        super::connection_check::validate_ai_base_url(&cloud_base_url, &cloud_credentials)
            .map_err(|e| e.to_string())?;
    }

    // Under the organization's `DisableAI` the local server never runs, whatever the provider:
    // treated exactly like switching away from local. Cached read: this must not block.
    let local_allowed =
        provider == "local" && super::managed::local_ai_allowed(&crate::managed_policy::current()).is_ok();

    // Single lock: decide, stop, spawn (no race window for orphan processes)
    {
        let mut manager = MANAGER.lock_ignore_poison();
        let Some(ref mut m) = *manager else {
            return Ok(ConfigureAiOutcome { secret_store_error });
        };

        // Switching away from local: cancel any in-flight startup (so its waiter exits
        // quietly instead of reporting the deliberate stop as a failure) and stop a
        // running server.
        if !local_allowed && m.child_pid.is_some() {
            log::info!("AI configure: provider changed away from local (or local AI is managed off), stopping server");
        }
        if !local_allowed {
            stop_server(m);
        }
        // Coming back to local starts fresh: a Stop or a failed start belonged to the last visit.
        if provider == "local" && m.provider != "local" {
            m.manually_stopped = false;
            m.start_failed = false;
        }

        m.provider = provider.clone();
        m.context_size = context_size;
        m.cloud_provider_id = cloud_provider_id.clone();
        m.cloud_credentials = cloud_credentials;
        m.cloud_base_url = cloud_base_url.clone();
        m.cloud_model = cloud_model;
        m.cloud_requires_api_key = cloud_requires_api_key;
        m.unload_when_idle = unload_when_idle;
        // Wakes the idle watcher, so a flipped setting applies now, not at the next deadline.
        m.changes.send_replace(());

        // Spawn server synchronously so child_pid is set before the lock is released.
        // Only the health check (up to 60s) runs async.
        let stays_loaded = !m.unload_when_idle && !m.manually_stopped && !m.start_failed;
        if local_allowed && stays_loaded && is_local_ai_supported() && is_fully_installed(m) && m.child_pid.is_none() {
            match begin_start(m) {
                Ok(()) => {}
                Err(super::server::LocalAiError::Managed { refusal }) => {
                    log::info!("AI configure: the organization's policy refuses local AI ({refusal:?}), not starting");
                }
                Err(e) => crate::log_error!("AI configure: couldn't spawn server: {e:?}"),
            }
        }
    }

    // The wake loop gates on whether a provider can answer, and it caches that rather than
    // asking per live batch. This is the one place the answer can move.
    super::effects::readiness_moved();
    // Readiness only speaks when a gate MOVES, and a bad key swapped for a good one (or a retired
    // model for a served one) is `Ready` both times. This lifts the backoff the old provider earned.
    // ⚠️ The run's FIRST push is the launch configuring the settings it quit with, not a change, so
    // it keeps the refusal streak the wake loop stored (and with it the corner's notice).
    let first_this_run = !CONFIGURED_THIS_RUN.swap(true, std::sync::atomic::Ordering::Relaxed);
    super::effects::provider_configured(if first_this_run {
        super::effects::ProviderPush::AtLaunch
    } else {
        super::effects::ProviderPush::Changed
    });

    // The endpoint Cmdr starts with is committed (read from `settings.json`), so its windows are
    // fetched in the background; a later one (maybe a base URL mid-typing) waits for a connection
    // check to vouch for it. Gated on policy and consent there.
    super::model_capabilities::configured(&app, &cloud_provider_id, &cloud_base_url, provider == "cloud");

    Ok(ConfigureAiOutcome { secret_store_error })
}

#[cfg(test)]
#[path = "manager_test.rs"]
mod tests;
