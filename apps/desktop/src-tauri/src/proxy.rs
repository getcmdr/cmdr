//! The app's side of the proxy routing in `cmdr-http`: the launch's warm-up, and telling the person,
//! once per launch, that a proxy setting Cmdr can't use is why it isn't connecting (#2340). Cmdr
//! refuses such a connection rather than going around the proxy (`crates/cmdr-http/DETAILS.md` § "A
//! broken address in a variable"), and to AI, the updater, and the server backends that looks like
//! any other connection that didn't work.
//!
//! `cmdr-http` reports every refusal; the first one becomes the notice. The main window drains it
//! through `take_refused_proxy`, at start and on the [`RefusedProxyQueued`] nudge, since the launch's
//! first request can beat the window. ❗ It names where the proxy is set, ❌ never its address, which
//! can hold a password. The words: `apps/desktop/src/lib/refused-proxy/`.

use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::ignore_poison::IgnorePoison;

/// Where the proxy Cmdr can't use is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RefusedProxySource {
    /// An environment variable, which Cmdr reads once, so a fix needs a restart.
    Variable {
        /// Its name, spelled as it's set (`HTTPS_PROXY`, or its lowercase twin).
        name: String,
    },
    /// The system's proxy settings, which Cmdr reads for each connection.
    SystemSettings,
}

impl From<cmdr_http::RefusedProxy> for RefusedProxySource {
    fn from(proxy: cmdr_http::RefusedProxy) -> Self {
        match proxy {
            cmdr_http::RefusedProxy::Variable(name) => Self::Variable { name: name.to_string() },
            cmdr_http::RefusedProxy::SystemSettings => Self::SystemSettings,
        }
    }
}

/// Typed `refused-proxy-queued` event: the notice is waiting. Carries nothing on purpose, like
/// `StateRecoveryQueued`: the main window drains it, so a nudge and a window start that race show it
/// once.
///
/// `Serialize` only beside the derive: nothing listens Rust-side.
#[derive(Debug, Clone, Serialize, specta::Type, Event)]
#[tauri_specta(event_name = "refused-proxy-queued")]
pub struct RefusedProxyQueued;

/// The launch's one notice: not needed yet, waiting for the window, or taken.
enum Notice {
    NotNeeded,
    Waiting(RefusedProxySource),
    Taken,
}

impl Notice {
    /// Queues the notice for the launch's first refusal. Answers whether this was it.
    fn note(&mut self, proxy: cmdr_http::RefusedProxy) -> bool {
        let first = matches!(self, Self::NotNeeded);
        if first {
            *self = Self::Waiting(proxy.into());
        }
        first
    }

    fn take(&mut self) -> Option<RefusedProxySource> {
        let Self::Waiting(source) = self else { return None };
        let source = source.clone();
        *self = Self::Taken;
        Some(source)
    }
}

static NOTICE: Mutex<Notice> = Mutex::new(Notice::NotNeeded);
static APP: OnceLock<AppHandle> = OnceLock::new();

/// Listens for refused proxies, then warms up a PAC file. Call once from `setup()`, after the logger
/// starts and before anything connects: the launch's first refusal is the one to tell about.
pub fn start(app: &AppHandle) {
    if APP.set(app.clone()).is_err() {
        return;
    }
    cmdr_http::on_refused_proxy(|proxy| {
        let first = NOTICE.lock_ignore_poison().note(proxy);
        if first
            && let Some(app) = APP.get()
            && let Err(e) = RefusedProxyQueued.emit(app)
        {
            log::warn!(target: "proxy", "The notice about a refused proxy didn't reach the window: {e}");
        }
    });
    // With a PAC file configured, run its slow first evaluation now, in the background, so the
    // launch's first requests (heartbeat, license, update check) don't miss its budget and go direct
    // (#810). No request goes to the host; a no-op without a PAC.
    cmdr_http::warm_up_pac("https://api.getcmdr.com");
}

/// The notice, if one is waiting. The main window's to call.
pub fn take() -> Option<RefusedProxySource> {
    NOTICE.lock_ignore_poison().take()
}

#[cfg(test)]
#[path = "proxy_test.rs"]
mod tests;
