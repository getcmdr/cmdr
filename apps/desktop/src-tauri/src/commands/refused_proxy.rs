//! The notice about a proxy Cmdr can't use. A pass-through to `crate::proxy`.

use crate::proxy::RefusedProxySource;

/// Where the proxy that stopped this launch's first refused connection is set, or `None` when
/// there's nothing (more) to say. The main window calls it at start and on the
/// `refused-proxy-queued` nudge; taking it empties it, so the notice shows once per launch.
#[tauri::command]
#[specta::specta]
pub fn take_refused_proxy() -> Option<RefusedProxySource> {
    crate::proxy::take()
}
