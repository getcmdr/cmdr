//! Everything handed to `tauri::Builder` before `setup` runs: the
//! `cmdr-media://` URI scheme, and every plugin including the three registered
//! conditionally and the one that tells each webview its platform and capabilities.
//!
//! This is the half of launch that is genuinely INDEPENDENT: no registration
//! here cares which one ran before it, and none of them observes app state.
//! The ORDERED spine of launch stays in `lib.rs::run`, where the sequence is
//! the point and a helper would hide it. That's the line to keep when adding
//! something: order-free registration here, anything that has to happen after
//! (or before) another step in `run`.

use crate::file_viewer;

/// Registers the media protocol and every plugin, in the one order that doesn't
/// matter.
pub fn configure(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = register_media_protocol(builder);
    let builder = register_mcp_bridge(builder);
    let builder = register_playwright(builder);
    let builder = register_updater(builder);

    builder
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(crate::downloads::global_shortcut::plugin_builder())
        .plugin(platform_plugin())
}

/// Hands every webview its platform and capabilities before any of its scripts run, as
/// `window.__CMDR_PLATFORM__` and `window.__CMDR_CAPABILITIES__` (`platform::frontend_init_script`).
///
/// A plugin's init script reaches every webview the app creates, the config's main window and each
/// one the frontend opens later (viewer, Settings, …), so no window can paint without it. It's an
/// init script rather than an IPC command because the frontend reads both synchronously, some of
/// it at module load. See `apps/desktop/src/lib/platform/DETAILS.md`.
///
/// The same reach readies each webview natively (`platform::prepare_webview`: on Windows, WebView2's
/// browser keys off) and gives it Cmdr's drop target where wry's won't do (Windows' OLE one,
/// `commands/file_system/drag/platform/`).
fn platform_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("cmdr-platform")
        .js_init_script(crate::platform::frontend_init_script())
        .on_webview_ready(|webview| {
            crate::platform::prepare_webview(&webview);
            crate::commands::file_system::install_drop_target(&webview);
        })
        .build()
}

/// The `cmdr-media://` async scheme the file viewer serves images and PDFs
/// through.
///
/// Registered before any window exists, which is correct: `viewer-*` windows are
/// created lazily and inherit the app-wide scheme. The handler is a thin shell
/// over `file_viewer::media_protocol`; access is gated by an unguessable
/// per-open token, not the path. See `file_viewer/media_protocol.rs`.
fn register_media_protocol(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder.register_asynchronous_uri_scheme_protocol(file_viewer::media_protocol::SCHEME, |ctx, request, responder| {
        let app = ctx.app_handle().clone();
        let window = ctx.webview_label().to_string();
        file_viewer::media_protocol::handle_request(app, window, request, responder);
    })
}

/// The MCP bridge, debug builds only, for security.
///
/// Two non-obvious things to keep in mind here:
///   1. The plugin's `Config::default()` is `bind_address: "0.0.0.0"`, which exposes
///      the WebSocket bridge (DOM inspection, JS execution, IPC monitoring) to anyone
///      on the LAN. We always force `127.0.0.1` so the bridge is localhost-only. This
///      is a security fix; do NOT remove it even when adding remote-device support.
///   2. The plugin has no public method to query the bound port, and its internal
///      `find_available_port` silently returns `base_port` on exhaustion (no error).
///      We therefore let `tauri-wrapper.js` allocate an ephemeral port up front via
///      `net.createServer().listen(0)`, pass it as `CMDR_MCP_BRIDGE_PORT`, AND have
///      the wrapper write `<data_dir>/tauri-mcp.port` BEFORE Tauri launches. After
///      plugin setup we run a 500 ms post-bind `TcpStream::connect` probe and
///      warn-log on mismatch so a silent fallback is visible in the logs.
///
/// See `docs/tooling/instance-isolation.md` § "Per-resource breakdown" (Tauri MCP
/// bridge port row) for the wrapper-writes-port-file contract.
#[cfg(debug_assertions)]
fn register_mcp_bridge(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let mut bridge_builder = tauri_plugin_mcp_bridge::Builder::new().bind_address("127.0.0.1");
    let expected_bridge_port: Option<u16> = std::env::var("CMDR_MCP_BRIDGE_PORT").ok().and_then(|v| v.parse().ok());
    if let Some(port) = expected_bridge_port {
        bridge_builder = bridge_builder.base_port(port);
    }
    let plugin = bridge_builder.build::<tauri::Wry>();

    if let Some(port) = expected_bridge_port {
        spawn_bridge_port_probe(port);
    }

    let builder = builder.plugin(plugin);
    if expected_bridge_port.is_some() {
        builder.plugin(bridge_answers_plugin())
    } else {
        builder
    }
}

#[cfg(not(debug_assertions))]
fn register_mcp_bridge(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder
}

/// Lets a script the bridge ran in any window send its result back.
///
/// Off macOS the bridge has no native evaluation: the page returns a result by invoking
/// `script_result`, which only the main window's capability grants (`mcp-bridge:default`), so every
/// call into Settings or a viewer timed out. Granted at runtime because a file in `capabilities/`
/// would widen release builds too.
#[cfg(debug_assertions)]
fn bridge_answers_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use tauri::Manager;
    tauri::plugin::Builder::new("cmdr-bridge-answers")
        .setup(|app, _| {
            app.add_capability(
                tauri::ipc::CapabilityBuilder::new("mcp-bridge-answers")
                    .window("*")
                    .permission("mcp-bridge:allow-script-result"),
            )?;
            Ok(())
        })
        .build()
}

/// Lets the bridge's helper scripts run in a built debug app.
///
/// The MCP server puts its helper in the page as an inline `<script>` before its first call, and
/// the app's CSP blocks it, so every script fails with "WebView execution failed" (#1306).
/// `pnpm dev` never hits this: Vite serves those pages, without the CSP. Debug builds only, and
/// only when `CMDR_MCP_BRIDGE_PORT` asks for the bridge, so any other run keeps the shipped CSP.
#[cfg(debug_assertions)]
pub fn ready_for_bridge(mut context: tauri::Context<tauri::Wry>) -> tauri::Context<tauri::Wry> {
    if std::env::var_os("CMDR_MCP_BRIDGE_PORT").is_some() {
        allow_inline_scripts(&mut context.config_mut().app.security);
    }
    context
}

#[cfg(not(debug_assertions))]
pub fn ready_for_bridge(context: tauri::Context<tauri::Wry>) -> tauri::Context<tauri::Wry> {
    context
}

/// Adds `'unsafe-inline'` to the CSP's `script-src` and leaves the other directives alone.
///
/// Tauri must also stop adding its hashes and nonces there: with one present, browsers ignore
/// `'unsafe-inline'`.
#[cfg(debug_assertions)]
fn allow_inline_scripts(security: &mut tauri::utils::config::SecurityConfig) {
    use std::collections::HashMap;
    use tauri::utils::config::{CspDirectiveSources, DisabledCspModificationKind};

    let Some(csp) = security.csp.take() else { return };
    let mut directives: HashMap<String, CspDirectiveSources> = csp.into();
    directives
        .entry("script-src".to_string())
        .or_default()
        .push("'unsafe-inline'");
    security.csp = Some(directives.into());
    security.dangerous_disable_asset_csp_modification =
        DisabledCspModificationKind::List(vec!["script-src".to_string()]);
}

/// 500 ms after registration, try to connect on the expected port.
///
/// On success: log info. On failure: warn that the wrapper-written port file may
/// be stale (the plugin silently fell back to a different port; readers will
/// discover it on first request via `ECONNREFUSED`).
#[cfg(debug_assertions)]
fn spawn_bridge_port_probe(port: u16) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        match tokio::time::timeout(
            std::time::Duration::from_millis(500),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        {
            Ok(Ok(_)) => log::info!(
                target: "mcp::bridge",
                "tauri-MCP bridge bound to 127.0.0.1:{port}",
            ),
            Ok(Err(err)) => log::warn!(
                target: "mcp::bridge",
                "tauri-MCP bridge did not bind 127.0.0.1:{port} within 500 ms ({err}); the port file at <data_dir>/tauri-mcp.port may be stale",
            ),
            Err(_) => log::warn!(
                target: "mcp::bridge",
                "tauri-MCP bridge probe to 127.0.0.1:{port} timed out after 500 ms; the port file at <data_dir>/tauri-mcp.port may be stale",
            ),
        }
    });
}

/// The Playwright E2E socket bridge for direct webview injection.
///
/// The socket path is overridable via `CMDR_PLAYWRIGHT_SOCKET` so parallel E2E
/// shards can each spawn their own Tauri instance bound to a distinct socket.
/// Windows has no Unix socket, so the plugin listens on loopback TCP there, on
/// `CMDR_PLAYWRIGHT_PORT` (the plugin's own 6274 when unset). On Unix a socket
/// path, when given, wins over the port.
#[cfg(feature = "playwright-e2e")]
fn register_playwright(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let mut pw_config = tauri_plugin_playwright::PluginConfig::new();
    if let Ok(socket_path) = std::env::var("CMDR_PLAYWRIGHT_SOCKET") {
        pw_config = pw_config.socket_path(socket_path);
    }
    if let Some(port) = std::env::var("CMDR_PLAYWRIGHT_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
    {
        pw_config = pw_config.tcp_port(port);
    }
    builder.plugin(tauri_plugin_playwright::init_with_config(pw_config))
}

#[cfg(not(feature = "playwright-e2e"))]
fn register_playwright(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder
}

/// Tauri's updater plugin, off macOS only: there it runs the installer Cmdr's own updater
/// verified and staged (`updater/handoff.rs`), and nothing else. It makes no request of its own
/// (the webview holds no `updater:` permission), so it registers in every build, CI and E2E too;
/// `updater::skip_reason` is what keeps those off the update endpoint. macOS installs by syncing
/// into the bundle, so the plugin isn't registered there.
#[cfg(not(target_os = "macos"))]
fn register_updater(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder.plugin(tauri_plugin_updater::Builder::new().build())
}

#[cfg(target_os = "macos")]
fn register_updater(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::allow_inline_scripts;
    use std::collections::HashMap;
    use tauri::utils::config::{CspDirectiveSources, SecurityConfig};

    #[test]
    fn the_bridge_opens_script_src_to_inline_scripts_and_nothing_else() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.windows.conf.json")).expect("the config is JSON");
        let mut security: SecurityConfig =
            serde_json::from_value(config["app"]["security"].clone()).expect("a security config");
        let sources = |security: &SecurityConfig| -> HashMap<String, Vec<String>> {
            let directives: HashMap<String, CspDirectiveSources> =
                security.csp.clone().expect("the config sets a CSP").into();
            directives.into_iter().map(|(name, list)| (name, list.into())).collect()
        };

        let mut expected = sources(&security);
        expected
            .get_mut("script-src")
            .expect("the CSP names script-src")
            .push("'unsafe-inline'".to_string());
        allow_inline_scripts(&mut security);

        assert_eq!(sources(&security), expected);
        let kind = &security.dangerous_disable_asset_csp_modification;
        assert!(
            !kind.can_modify("script-src"),
            "a hash there would switch 'unsafe-inline' off"
        );
        assert!(kind.can_modify("style-src"));
    }
}
