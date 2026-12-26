//! Settings-related commands.

use cmdr_listing::host::ScratchVisibility;
use tauri::{AppHandle, Manager};

use crate::file_system::{set_smb_concurrency, update_debounce_ms};
use crate::ignore_poison::IgnorePoison;
use crate::menu::{
    MenuState, command_id_to_menu_id, frontend_shortcut_to_accelerator, rebound_bar_key, rebuild_view_mode_items,
    update_menu_item_accelerator,
};
use crate::network::mdns_discovery::update_resolve_timeout;

/// Check if a port is available for binding.
#[tauri::command]
#[specta::specta]
pub fn check_port_available(port: u16) -> bool {
    crate::net::is_port_available(port)
}

/// Find an available port starting from the given port.
/// Scans up to 100 ports from the start port.
#[tauri::command]
#[specta::specta]
pub fn find_available_port(start_port: u16) -> Option<u16> {
    crate::net::find_available_port(start_port)
}

/// Updates the file watcher debounce duration in milliseconds.
/// This affects newly created watchers; existing watchers keep their original duration.
#[tauri::command]
#[specta::specta]
pub fn update_file_watcher_debounce(debounce_ms: u64) {
    update_debounce_ms(debounce_ms);
}

/// Returns the absolute path the frontend's `tauri-plugin-store` should load for
/// a given store file (for example `settings.json`, `shortcuts.json`,
/// `app-status.json`), but ONLY when this is an isolated
/// instance (dev, per-worktree dev, or E2E — anything that sets
/// `CMDR_DATA_DIR`). Returns `None` for production so each store keeps resolving
/// via `BaseDirectory::AppData` exactly as before.
///
/// Why this exists: `tauri-plugin-store` resolves a bare store name against
/// Tauri's `app_data_dir()` (identifier-driven), which ignores `CMDR_DATA_DIR`.
/// The Rust-side data dir (`resolved_app_data_dir`) already honors
/// `CMDR_DATA_DIR`, so without this the frontend stores and the backend read
/// *different* files in any isolated instance. In E2E that means the suite reads
/// the developer's real `~/Library/Application Support/com.veszelovszki.cmdr/…`
/// files — so a locally-flipped setting (for example
/// `fileExplorer.suppressQuickLookHint`) or a remapped shortcut leaks into tests
/// and makes them fail on that machine while passing in CI (which has no such
/// file). Pointing each store at the resolved data dir closes that gap.
/// Production is unaffected: `CMDR_DATA_DIR` is unset there, so this returns
/// `None` and the store path is byte-identical to before.
///
/// Security: `store_name` crosses the IPC boundary from the frontend. The
/// returned path must always land *inside* the resolved data dir, so we reject
/// anything that isn't a plain filename — see `sanitize_store_name`. A rejected
/// name yields `None`, which the frontend treats exactly like production (it
/// falls back to the bare name), so a bad input can never escape the data dir.
#[tauri::command]
#[specta::specta]
pub fn get_isolated_store_path(store_name: String) -> Option<String> {
    std::env::var("CMDR_DATA_DIR").ok().filter(|s| !s.is_empty())?;
    let name = sanitize_store_name(&store_name)?;
    // The same answer Rust's own stores and the startup recovery check take, so all three name
    // one file. It creates nothing: the store plugin's save makes the folder.
    Some(crate::config::plugin_store_path(name).to_string_lossy().into_owned())
}

/// Validates that `store_name` is a single plain filename safe to join onto the
/// data dir, returning it unchanged on success. Rejects absolute paths, any name
/// containing a path separator (`/` or `\`) or a `..` component, and the special
/// `.`/`..` names — anything that could let the joined path escape the data dir.
/// We don't strip to the last component; a name with separators is a frontend
/// bug or an attack, so we reject outright rather than silently reinterpret it.
fn sanitize_store_name(store_name: &str) -> Option<&str> {
    let trimmed = store_name.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") || trimmed == "."
    {
        return None;
    }
    // Final guard: the OS-level parse must yield exactly one normal component.
    let mut components = std::path::Path::new(trimmed).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(c)), None) if c == trimmed => Some(trimmed),
        _ => None,
    }
}

/// Updates the mDNS service resolve timeout in milliseconds.
/// This affects future service resolutions; ongoing resolutions keep their original timeout.
#[tauri::command]
#[specta::specta]
pub fn update_service_resolve_timeout(timeout_ms: u64) {
    update_resolve_timeout(timeout_ms);
}

/// Let Cmdr open direct smb2 connections to SMB shares, or not. Off also closes the ones
/// there are, whatever is running on them. Pushed live from the frontend whenever
/// `network.directSmbConnection` changes.
#[tauri::command]
#[specta::specta]
pub fn set_direct_smb_connection(enabled: bool) {
    crate::network::smb_direct_switch::set_direct_connections_enabled(crate::network_host::network(), enabled);
}

/// Show or hide other apps' macOS safe-save scratch (`*.sb-*`) on every drive
/// (`advanced.showSafeSaveFiles`). Pushed live from the frontend on change.
#[tauri::command]
#[specta::specta]
pub fn set_show_safe_save_files_cmd(show: bool) {
    let listings = crate::listing_host::listings();
    listings.set_scratch_visibility(ScratchVisibility {
        show_safe_save_files: show,
        ..listings.scratch_visibility()
    });
}

/// Show or hide the temporary files Cmdr writes while copying
/// (`advanced.showStagingTempFiles`). Pushed live from the frontend on change.
/// Only affects scratch files a RUNNING operation owns: leftovers from an
/// interrupted transfer stay visible either way (`cmdr_fs::staging`).
#[tauri::command]
#[specta::specta]
pub fn set_show_staging_temp_files_cmd(show: bool) {
    let listings = crate::listing_host::listings();
    listings.set_scratch_visibility(ScratchVisibility {
        show_staging_temps: show,
        ..listings.scratch_visibility()
    });
}

/// Update the SMB concurrency limit used by `SmbVolume::max_concurrent_ops()`.
/// Clamped to `1..=32` by `set_smb_concurrency`. Pushed live from the frontend
/// whenever `network.smbConcurrency` changes.
#[tauri::command]
#[specta::specta]
pub fn set_smb_concurrency_cmd(value: u16) {
    set_smb_concurrency(value as usize);
}

/// The person's `network.timeout`, pushed live from the frontend whenever it changes: the timeout
/// every SMB share listing that names none gets (`network::smb_cache`).
#[tauri::command]
#[specta::specta]
pub fn set_network_timeout(timeout_ms: u64) {
    crate::network::smb_client::set_list_shares_timeout_ms(timeout_ms);
}

/// The person's `network.shareCacheDuration`, pushed live from the frontend whenever it changes:
/// how long an SMB share listing that names no TTL stays cached (`network::smb_cache`).
#[tauri::command]
#[specta::specta]
pub fn set_share_cache_duration(duration_ms: u64) {
    crate::network::smb_client::set_share_cache_ttl_ms(duration_ms);
}

/// The person's "Keep SMB shares inside Cmdr only" switch
/// (`network.smbInAppOnly`), pushed live from the frontend whenever it
/// changes. It reaches connects Cmdr starts from then on; shares already
/// connected keep the mount they have.
#[tauri::command]
#[specta::specta]
pub fn set_smb_in_app_only(enabled: bool) {
    crate::network::smb_switches::set_smb_in_app_only(enabled);
}

/// The person's "Always require SMB encryption" switch, pushed live from the frontend
/// whenever `network.requireSmbEncryption` changes. ORed with the managed policy, it reaches
/// every SMB session built from then on (`network::smb_encryption`).
#[tauri::command]
#[specta::specta]
pub fn set_require_smb_encryption(value: bool) {
    crate::network::smb_encryption::set_user_choice(
        value,
        crate::network::smb_encryption::PolicyRequires(crate::managed_policy::current().smb_encryption_required()),
        &crate::network_host::network().host,
        &crate::network_host::network().live,
    );
}

/// The person's Quick Look size limit (`advanced.quickLookSizeLimitMb`, decimal MB), pushed live
/// from the frontend whenever it changes: the biggest file Quick Look copies out to
/// preview (`apps/desktop/src-tauri/src/quick_look/platform/macos/size_limit.rs`; a no-op where there's no panel).
#[tauri::command]
#[specta::specta]
pub fn set_quick_look_size_limit_mb(mb: u64) {
    crate::quick_look::platform::set_size_limit_mb(mb);
}

/// Turn LLM call logging on or off. When on, every AI model request and response is written
/// to `{app data dir}/llm-logs/` for debugging (local only, never transmitted). Pushed live
/// from the frontend whenever `advanced.logLlmCalls` changes; runtime-toggleable, no restart.
#[tauri::command]
#[specta::specta]
pub fn set_log_llm_calls(enabled: bool) {
    crate::ai::llm_log::set_enabled(enabled);
}

/// Live-applies the operation log's on/off switch (`operationLog.enabled`). Off stops
/// journaling NEW operations, so they can't be undone; an operation already running
/// keeps the decision it started with, and existing history stays readable and
/// prunable (`cmdr-operation-log`'s `recording.rs`). Runtime-toggleable, no restart.
#[tauri::command]
#[specta::specta]
pub fn set_operation_log_enabled(enabled: bool) {
    crate::operation_log_host::operation_log().set_recording(enabled);
}

/// Live-applies the master "Index image contents" toggle (`mediaIndex.enabled`) for
/// the media-ML enrichment subsystem. Enabling clears any prior memory-watchdog stop
/// so enrichment resumes AND kicks an immediate pass for every ready volume, so work
/// starts the moment the user flips it on rather than waiting for the next scan
/// completion (mirrors `media_index_set_network_volume_enabled`).
/// Runtime-toggleable, no restart.
#[tauri::command]
#[specta::specta]
pub fn set_image_index_enabled(app: AppHandle, enabled: bool) {
    cmdr_index::media_index::gate::set_enabled(enabled);
    if enabled {
        crate::commands::media_index::kick_all_ready_passes_for(&app);
    }
}

/// Updates the in-RAM log-storage cap and runs an eager prune so the user sees excess files
/// disappear immediately when they lower the cap.
///
/// Note: the actual rotation strategy is fixed at app start (`RotatingFile` is constructed
/// once with its keep-N value). Restart-to-apply is therefore unavoidable for
/// `0 ↔ non-zero` transitions and for raising the cap above the previously baked-in value.
/// The frontend toasts a "restart required" notice for those cases.
///
/// `value` is in MB. `0` means "log storage disabled".
#[tauri::command]
#[specta::specta]
pub fn set_max_log_storage_mb(value: u64) -> Result<(), String> {
    use crate::logging;

    let new_keep = if value == 0 { 0 } else { value.div_ceil(50) as usize };
    logging::set_keep_count(new_keep);

    // Eager-prune is purely cosmetic: files would also vanish on the next rotation, but
    // the user just changed a setting, so we should show the effect now.
    if let Some(dir) = logging::log_dir() {
        match logging::eager_prune(dir, new_keep) {
            Ok(0) => {}
            Ok(n) => log::info!(
                target: "cmdr_lib::logging",
                "Eager-pruned {} after cap change ({value} MB → keep {new_keep}).",
                crate::pluralize::pluralize(n as u64, "log file"),
            ),
            Err(err) => return Err(format!("Failed to eager-prune log files: {err}")),
        }
    }
    Ok(())
}

/// Why the log couldn't be shown.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RevealLogError {
    /// The logger never started, so there's no log folder to show.
    NoLogDir,
    /// The file manager didn't open, or the check didn't finish in time.
    Unavailable,
}

/// Shows this session's live `cmdr.log` in the file manager, or its folder while there's no
/// file (logging off, or nothing written yet). The backend's own log folder, which moves with
/// `CMDR_DATA_DIR` / `CMDR_LOG_DIR`, and through `reveal_in_file_manager`, which on a Store
/// install shows the package's private copy that Explorer can see (#1467).
#[tauri::command]
#[specta::specta]
pub async fn reveal_log_file() -> Result<(), RevealLogError> {
    let dir = crate::logging::log_dir().ok_or(RevealLogError::NoLogDir)?.to_path_buf();
    let live = crate::logging::debug_log_path();
    let target = cmdr_fs::deadline::blocking_with_timeout(std::time::Duration::from_secs(2), None, move || {
        let target = live.filter(|file| file.exists()).unwrap_or(dir);
        // Crossed up once: the reveal takes an app path, as every sender's.
        cmdr_fs::app_path::AppPathBuf::from_native(&target).ok()
    })
    .await
    .ok_or(RevealLogError::Unavailable)?;
    crate::commands::file_actions::reveal_in_file_manager(target.wire().into_owned())
        .await
        .map_err(|_| RevealLogError::Unavailable)
}

/// Enable or disable the Flow B error-report auto-dispatcher.
/// Pushed live from the frontend whenever `updates.errorReports` changes.
#[tauri::command]
#[specta::specta]
pub fn set_error_reports_enabled(value: bool) {
    crate::error_reporter::auto_dispatcher::set_enabled(value);
}

/// Settings snapshot for windows without `tauri-plugin-store` capability (the
/// viewer). The viewer can't load `settings.json` itself by security design
/// (see `capabilities/CLAUDE.md` § viewer); this returns the typed read
/// allowlist instead. Live updates after open flow through the cross-window
/// `settings:changed` event, so this is only the initial-paint snapshot.
#[tauri::command]
#[specta::specta]
pub fn get_restricted_window_settings(app: AppHandle) -> crate::settings::RestrictedWindowSettings {
    crate::settings::load_restricted_window_settings(&app)
}

/// The custom keyboard shortcuts, as command id → shortcuts, for a restricted-capability
/// window (the viewer), whose keys are remappable but which has no store access to read
/// `shortcuts.json`. Read-only, and only the initial snapshot: live rebinds arrive through
/// the cross-window `shortcuts:changed` event. See `crate::settings::load_custom_shortcuts`.
#[tauri::command]
#[specta::specta]
pub fn get_restricted_window_shortcuts(app: AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    crate::settings::load_custom_shortcuts(&app)
}

/// The settings a restricted-capability window may persist. A typed enum (not a
/// free-form id string) so the write allowlist is enforced at the IPC boundary:
/// a compromised viewer webview can only flip the booleans listed here, never
/// touch licensing, error-report opt-in, MCP, or any other store key. The
/// frontend's one copy is `RESTRICTED_PERSISTABLE_SETTINGS` in
/// `src/lib/settings/restricted-persistable-settings.ts`, whose test parses
/// [`Self::setting_id`] below, so keep its arms one `Self::X => "id"` each.
///
/// ❌ A setting belongs here ONLY when a restricted window itself has a control
/// that writes it: `W` for word wrap, the search bar's `Aa` toggle for case
/// sensitivity, the banner's "Never show this warning again" button for the
/// binary warning, the compare window's four title-bar toggles (Ignore whitespace,
/// Ignore line endings, Show all lines, Align changes). A setting the
/// viewer only READS goes in
/// [`crate::settings::RestrictedWindowSettings`] and stops there, the way
/// `viewer.showTextCursor` and every `appearance.*` one do — adding it here to
/// "complete the pattern" hands the app's highest-risk webview a write it has no
/// use for. See `src/routes/viewer/DETAILS.md` § "Text cursor".
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RestrictedWindowPersistableSetting {
    ViewerWordWrap,
    ViewerSearchCaseSensitive,
    FileViewerSuppressBinaryWarning,
    CompareAlignChanges,
    CompareIgnoreWhitespace,
    CompareIgnoreLineEndings,
    CompareShowAllLines,
}

impl RestrictedWindowPersistableSetting {
    /// The settings-registry id this variant maps to.
    pub fn setting_id(self) -> &'static str {
        match self {
            Self::ViewerWordWrap => "viewer.wordWrap",
            Self::ViewerSearchCaseSensitive => "viewer.searchCaseSensitive",
            Self::FileViewerSuppressBinaryWarning => "fileViewer.suppressBinaryWarning",
            Self::CompareAlignChanges => "compare.alignChanges",
            Self::CompareIgnoreWhitespace => "compare.ignoreWhitespace",
            Self::CompareIgnoreLineEndings => "compare.ignoreLineEndings",
            Self::CompareShowAllLines => "compare.showAllLines",
        }
    }
}

/// Persists a setting on behalf of a restricted-capability window (the viewer).
///
/// The backend never writes `settings.json` itself (the settings loader is
/// one-way by design; the frontend store owns all writes), so this forwards the
/// change to the main window, whose `restricted-settings-bridge` listener
/// persists it through the normal store pipeline. The main window is always
/// alive while any viewer is open, so delivery is reliable.
#[tauri::command]
#[specta::specta]
pub fn persist_restricted_window_setting(
    app: AppHandle,
    setting: RestrictedWindowPersistableSetting,
    value: bool,
) -> Result<(), String> {
    use tauri_specta::Event as _;
    let payload = crate::window_events::PersistRestrictedSetting {
        id: setting.setting_id().to_string(),
        value,
    };
    payload
        .emit_to(&app, "main")
        .map_err(|e| format!("Failed to forward setting to the main window: {e}"))
}

/// Enable or disable the virtual `.git` portal. When off, navigating into
/// `.git` shows the raw on-disk contents instead of the branches/tags/commits
/// virtual folders. Pushed live from the frontend whenever
/// `fileExplorer.git.showVirtualGitPortal` changes.
///
/// Flipping the atomic isn't enough on its own: panes already showing a
/// virtual `.git/...` listing keep their cached children until the next
/// navigation. We refresh every cached listing under any subscribed repo's
/// `.git/` so the change is visible immediately.
/// `async` keeps the fan-out off the IPC main thread, where a sync Tauri command
/// runs. The refreshes it starts spawn onto the runtime the listing engine was
/// built with (`ListingsBuilder::runtime`), which resolves from any thread; a bare
/// `tokio::spawn` from a sync command once panicked with "there is no reactor
/// running" (crash report 2026-05-05).
#[tauri::command]
#[specta::specta]
pub async fn set_show_virtual_git_portal(enabled: bool) {
    crate::file_system::git::wiring::set_virtual_portal_enabled(enabled);
    crate::file_system::git::wiring::refresh_all_virtual_listings_after_toggle();
}

/// Puts the person's archive extensions in force (Settings › Opening files, the three
/// rows folded as `settings/archive_extensions.rs` folds them). Pushed live from the
/// frontend whenever a row changes; the startup seed comes from the loader.
///
/// When the table changed: archive volumes whose name no longer admits their format
/// are unregistered (no route keeps serving a removed `.cbr` as a folder), then every
/// open listing is re-read, so `is_archive` and the panes inside an archive catch up
/// at once. A pane inside an archive that's a plain file now re-reads as gone and
/// lands on the folder holding it (`watcher::reread_every_listing`). A listing still
/// streaming re-reads itself once it lands (`cmdr-listing`'s streaming read). `async`
/// keeps the fan-out off the IPC main thread, as for [`set_show_virtual_git_portal`].
#[tauri::command]
#[specta::specta]
pub async fn set_archive_extensions(overrides: cmdr_fs::archive_format::ArchiveExtensionOverrides) {
    if !cmdr_fs::archive_format::set_archive_extensions(&overrides) {
        return;
    }
    // The roots it drops are re-read with every other listing just below.
    let _dropped = crate::volume_registry::get_volume_manager().unregister_archives_no_longer_named();
    crate::file_system::watcher::reread_every_listing().await;
}

/// Update menu accelerator for a command.
/// Called from frontend when keyboard shortcuts are changed.
#[tauri::command]
#[specta::specta]
pub fn update_menu_accelerator(app: AppHandle, command_id: &str, shortcut: &str) -> Result<(), String> {
    let menu_state = app.state::<MenuState<tauri::Wry>>();

    // A closure so an arm's `?` still reaches the page-bar notify below.
    let apply = || match command_id {
        // View mode CheckMenuItems are per-pane and the accelerator only attaches to the
        // active pane's pair. Cache the new accel in MenuState and rebuild: the rebuild
        // re-reads cached accels and active-pane state in one shot.
        "view.fullMode" => {
            *menu_state.view_mode_full_accel.lock_ignore_poison() = frontend_shortcut_to_accelerator(shortcut);
            rebuild_view_mode_items(&app, &menu_state)
                .map_err(|e| format!("Failed to update Full view accelerator: {e}"))?;
            Ok(())
        }
        "view.briefMode" => {
            *menu_state.view_mode_brief_accel.lock_ignore_poison() = frontend_shortcut_to_accelerator(shortcut);
            rebuild_view_mode_items(&app, &menu_state)
                .map_err(|e| format!("Failed to update Brief view accelerator: {e}"))?;
            Ok(())
        }
        // All other commands: use the generic HashMap-based update
        _ => {
            if let Some(menu_id) = command_id_to_menu_id(command_id) {
                // What the page bar reads its rebinds from, kept as pushed (`menu/page_bar.rs`).
                menu_state
                    .pushed_shortcuts
                    .lock_ignore_poison()
                    .insert(menu_id.to_string(), shortcut.to_string());
                // Registered or only DISPLAYED, never both, so the item can't show one shortcut
                // while firing on another. The row's own key comes back as the bar builds it;
                // any other combo with no ⌘ / ⌃ / ⌥ only displays, since registering it would
                // swallow the key app-wide (`cmdr_menu::bar::rebound_row_key`).
                let key = rebound_bar_key(menu_id, shortcut);
                update_menu_item_accelerator(
                    &app,
                    &menu_state,
                    menu_id,
                    key.accelerator.as_deref(),
                    key.display.as_deref(),
                )
                .map_err(|e| format!("Failed to update {command_id} accelerator: {e}"))?;
                menu_state
                    .display_accelerators
                    .lock_ignore_poison()
                    .insert(menu_id.to_string(), key.display);
                // The update replaced the item with a fresh one, and a fresh NSMenuItem carries
                // neither an image nor an attributed title.
                // Without these two, rebinding a shortcut silently strips that item's SF Symbol
                // and its display-only accelerator until the next menu-bar swap.
                #[cfg(target_os = "macos")]
                crate::menu::set_macos_menu_icons_from_command(&app);
                #[cfg(target_os = "macos")]
                crate::menu::set_display_accelerators_from_command(&app);
            }
            // Silently succeed for commands that don't have menu items
            Ok(())
        }
    };
    let applied = apply();
    crate::menu::page_bar::notify_bar_changed(&app);
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_check_port_available() {
        // Port 0 should let OS pick an available port, so this should succeed
        // But we test a high port that's likely free
        let result = check_port_available(49999);
        // The function should return a valid boolean (either true or false)
        // This test verifies the function executes without panic
        let _ = result;
    }

    /// Covers the three live-apply commands in one test because they share
    /// process-global atomics: running them as separate `#[test]` fns would
    /// race under the default parallel test runner.
    #[test]
    fn test_live_apply_commands() {
        use std::sync::Mutex;
        // Serialize across any other test that might touch the same globals.
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

        // smb_concurrency clamps 0 → 1 (min)
        set_smb_concurrency_cmd(0);
        assert_eq!(crate::file_system::smb_concurrency(), 1);

        // smb_concurrency clamps 100 → 32 (max)
        set_smb_concurrency_cmd(100);
        assert_eq!(crate::file_system::smb_concurrency(), 32);

        // smb_concurrency accepts values within 1..=32 unchanged
        set_smb_concurrency_cmd(7);
        assert_eq!(crate::file_system::smb_concurrency(), 7);

        // direct_smb_connection round-trips
        set_direct_smb_connection(false);
        assert!(!crate::network::smb_switches::is_direct_smb_enabled());
        set_direct_smb_connection(true);
        assert!(crate::network::smb_switches::is_direct_smb_enabled());

        // show_safe_save_files round-trips through the installed engine, ending
        // on the default (shown). No listing test reads that engine's setting:
        // each builds its own engine.
        let shown = || {
            crate::listing_host::listings()
                .scratch_visibility()
                .show_safe_save_files
        };
        set_show_safe_save_files_cmd(false);
        assert!(!shown());
        set_show_safe_save_files_cmd(true);
        assert!(shown());

        // Restore defaults so later tests see a predictable state.
        set_smb_concurrency_cmd(10);
    }

    #[test]
    fn test_sanitize_store_name_accepts_plain_filenames() {
        for name in ["settings.json", "shortcuts.json", "app-status.json", "no-extension"] {
            assert_eq!(sanitize_store_name(name), Some(name), "should accept {name}");
        }
    }

    #[test]
    fn test_sanitize_store_name_rejects_traversal_and_absolute() {
        // None of these may produce a path that escapes the data dir, so all are rejected.
        for name in [
            "",
            "   ",
            ".",
            "..",
            "../settings.json",
            "../../etc/passwd",
            "foo/bar.json",
            "/etc/passwd",
            "/absolute.json",
            "sub/settings.json",
            r"..\windows.json",
            r"C:\windows.json",
            "a/../b.json",
        ] {
            assert_eq!(sanitize_store_name(name), None, "should reject {name:?}");
        }
    }

    #[test]
    fn test_find_available_port() {
        // Should find some available port
        let result = find_available_port(49000);
        // On most systems, we should find an available port in the high range
        assert!(result.is_some());
        if let Some(port) = result {
            assert!(port >= 49000);
            assert!(port < 49100);
        }
    }
}
