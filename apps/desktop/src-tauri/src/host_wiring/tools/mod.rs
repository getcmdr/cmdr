//! What the agents' tools need of the running app (`tools/from_app.rs`): whoever answers each function.

mod app_names;
mod disk_access;
mod favorites;
mod live_search;
mod memory_diagnostics;
mod tags;

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_agent_memory::MemoryStore;
use futures_util::future::FutureExt;
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

use crate::downloads::commands::GoToLatestError;
use crate::file_system::volume::unlock::unlock_within;
use crate::file_viewer::materialize;
use crate::security_log::{self, SecurityEvent};
use crate::tools::from_app::{
    self, Apps, BackgroundStatus, Download, Engines, FromApp, Logs, NoDownload, Previews, Search, Suggestions, Tags,
    UnlockAsk, Volumes, Window,
};
use crate::volume_registry::get_volume_manager;
use cmdr_fs::volume::{UnlockError, UnlockOutcome};

/// Connects the tools. Call once in `setup()`, before anything can call one.
pub(crate) fn connect(app: &AppHandle) {
    let app = app.clone();
    let notes_of = app.clone();
    from_app::connect(answers(
        Box::new(move || crate::config::resolved_app_data_dir(&app)),
        move || crate::agent_memory::store_for(&notes_of),
    ));
}

/// The app's own answers for a test binary, which runs no launch: the data folder is the one a store without an
/// `AppHandle` uses, a scratch folder of this process unless the test named one.
#[cfg(test)]
pub(crate) fn for_tests() -> FromApp {
    fn data_dir() -> Result<PathBuf, String> {
        let dir = crate::config::standalone_app_data_dir().ok_or("no data folder")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }
    answers(Box::new(data_dir), || {
        let root = cmdr_agent_memory::memory_root(&data_dir().ok()?);
        Some(MemoryStore::new(root))
    })
}

/// Each function asks its subsystem per call, ❌ never here: most aren't up yet.
fn answers(
    data_dir: Box<dyn Fn() -> Result<PathBuf, String> + Send + Sync>,
    memory: impl Fn() -> Option<MemoryStore> + Send + Sync + 'static,
) -> FromApp {
    FromApp {
        data_dir,
        data_dir_place: crate::config::standalone_app_data_dir,
        engines: Engines {
            index: crate::index_host::index,
            listings: crate::listing_host::listings,
            operations: || crate::operations_host::operations().ok(),
            name_order: || Some(Arc::new(crate::operations_host::name_order::AppNameOrder)),
            volume_host: crate::volume_host::host,
        },
        volumes: Volumes {
            facts: || crate::location::facts::now().boxed(),
            get: |volume_id| get_volume_manager().get(volume_id),
            holding: |path| get_volume_manager().mount_id_for_path(path),
            routes_over_its_parent: |path| crate::volume_registry::app_path_routes_over_its_parent(path),
            resolve: |volume_id, path| get_volume_manager().resolve(volume_id, path).boxed(),
            resolve_to_list: |volume_id, path| get_volume_manager().resolve_to_list(volume_id, path).boxed(),
            cached_space: |volume_id| crate::space_poller::cached_space(volume_id),
            sent_path: |text| crate::wire_path::app_path(text).ok().flatten(),
            list: || crate::volume_listing::complete(crate::volumes::list_locations()).boxed(),
            list_within: |limit| crate::volume_listing::list_with_timeout(limit).boxed(),
            is_smb_fs_type: crate::volumes::is_smb_fs_type,
            is_network_fs_type: crate::volumes::is_network_fs_type,
            in_git_portal: crate::file_system::git::wiring::portal_serves,
            in_restic_view: crate::file_system::restic::wiring::memo_says_in_a_restic_view,
            unlock: |ask| unlock(ask).boxed(),
        },
        search: Search {
            live: || Some(Arc::new(live_search::AppLiveSearch)),
            on_volume: crate::search::run_blocking_on,
        },
        previews: Previews {
            dir: materialize::materialize_dir,
            pull: materialize::materialize_for_inspect,
            pull_routed: materialize::extract_if_routed_for_inspect,
            pull_member: materialize::extract_from_archive_for_inspect,
            copy_open: materialize::temp_copy_of,
            write_member: |stream, member, dir, cap, cancel| {
                tauri::async_runtime::block_on(materialize::stream_member_to_temp_in(stream, member, dir, cap, cancel))
            },
        },
        tags: Tags {
            seam: tags::tag_writer,
            write: tags::write,
            color_of: tags::color_of,
            rename_config: tags::rename_config,
        },
        apps: Apps {
            default_for: app_names::default_for,
            display_name: app_names::display_name,
            system_default_choice: crate::file_system::text_editor::SYSTEM_DEFAULT_CHOICE,
        },
        window: Window {
            is_gone: crate::main_window_visibility::is_windowless,
            background: || {
                let status = crate::background::status();
                BackgroundStatus {
                    enabled: status.enabled,
                    window_open: status.window_open,
                }
            },
            settings_name: crate::intl::settings_window_name_en,
        },
        logs: Logs {
            dir: crate::logging::log_dir,
            redact_line: crate::redact::redact_line,
            note_content_read: |tool| security_log::record(SecurityEvent::McpContentRead { tool }),
            note_content_refusal: security_log::note_content_refusal,
        },
        suggestions: Suggestions {
            drive_index: crate::suggested_ops::drive_index,
            source_runs_as: crate::suggested_ops::source_runs_as,
        },
        favorites: favorites::answers(),
        latest_download: || latest_download().boxed(),
        memory: Box::new(memory),
        policy_refuses_setting: |id, value| {
            crate::managed_policy::refuses_write(&crate::managed_policy::current(), id, value)
        },
        memory_diagnostics: memory_diagnostics::snapshot,
        disk_access: || Some(Arc::new(disk_access::AppDiskAccess::now())),
    }
}

/// An agent's unlock never saves the password: that's a person's call, made with the dialog's checkbox.
async fn unlock(ask: UnlockAsk) -> Result<UnlockOutcome, UnlockError> {
    let never_called_off = CancellationToken::new();
    unlock_within(
        &ask.volume_id,
        &ask.path,
        ask.password,
        false,
        &never_called_off,
        ask.budget,
    )
    .await
}

async fn latest_download() -> Result<Download, NoDownload> {
    match crate::downloads::commands::go_to_latest_download().await {
        Ok(latest) => Ok(Download {
            path: latest.path,
            parent_dir: latest.parent_dir,
            file_name: latest.file_name,
        }),
        Err(GoToLatestError::WatcherUnavailable) => Err(NoDownload::NotWatching),
        Err(GoToLatestError::Empty) => Err(NoDownload::Empty),
        Err(GoToLatestError::DownloadsDirUnresolved) => Err(NoDownload::NoFolder),
    }
}
