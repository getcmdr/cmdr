//! What the agents' tools need of the running app (`crates/cmdr-tools/src/from_app/mod.rs`): whoever answers each function.

mod app_names;
mod disk_access;
mod favorites;
mod live_search;
mod memory_diagnostics;
mod servers;
mod tags;
mod work;

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_agent_memory::MemoryStore;
use futures_util::future::FutureExt;
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;
use tokio_util::sync::CancellationToken;

use crate::downloads::commands::GoToLatestError;
use crate::file_system::volume::unlock::unlock_within;
use crate::file_viewer::materialize;
use crate::security_log::{self, SecurityEvent};
use crate::test_mode::AutomatedRun;
use crate::volume_registry::get_volume_manager;
use crate::window_events::{CommandRoad, ExecuteCommand};
use cmdr_fs::volume::{UnlockError, UnlockOutcome};
use cmdr_tools::from_app::{
    self, Apps, Automation, BackgroundStatus, Download, Engines, ErrorSite, FromApp, Logs, NoDownload, Previews,
    Search, Suggestions, Tags, UnlockAsk, Volumes, Window,
};

/// Connects the tools. Call once in `setup()`, before anything can call one.
pub(crate) fn connect(app: &AppHandle) {
    let (data_of, notes_of) = (app.clone(), app.clone());
    from_app::connect(answers(
        app,
        Box::new(move || crate::config::resolved_app_data_dir(&data_of)),
        move || crate::agent_memory::store_for(&notes_of),
    ));
}

/// An error of the tools', logged the way the app's own `log_error!` does it.
pub(crate) fn report_error(site: ErrorSite, message: &str) {
    crate::logging::report_error(
        site.target,
        crate::logging::LogSite {
            module: site.module,
            line: site.line,
        },
        message,
        &std::backtrace::Backtrace::force_capture(),
    );
}

/// The app's own answers for a test binary, which runs no launch: the data folder is the one a store without an
/// `AppHandle` uses, a scratch folder of this process unless the test named one, and the app is a mock one.
#[cfg(test)]
pub(crate) fn for_tests() -> FromApp {
    cmdr_tools::hosted::set_about(Arc::new(crate::about::agent_tool::AppAbout));
    fn data_dir() -> Result<PathBuf, String> {
        let dir = crate::config::standalone_app_data_dir().ok_or("no data folder")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }
    answers(tauri::test::mock_app().handle(), Box::new(data_dir), || {
        let root = cmdr_agent_memory::memory_root(&data_dir().ok()?);
        Some(MemoryStore::new(root))
    })
}

/// Hands [`for_tests`] to the tools before any test runs, since a test may call one first thing.
#[cfg(test)]
#[ctor::ctor(unsafe)]
fn answer_the_tools_in_a_test_binary() {
    cmdr_tools::testing::answer_with(for_tests);
}

/// Each function asks its subsystem per call, ❌ never here: most aren't up yet.
fn answers<R: Runtime>(
    app: &AppHandle<R>,
    data_dir: Box<dyn Fn() -> Result<PathBuf, String> + Send + Sync>,
    memory: impl Fn() -> Option<MemoryStore> + Send + Sync + 'static,
) -> FromApp {
    let (hidden_of, commands_of) = (app.clone(), app.clone());
    FromApp {
        data_dir,
        data_dir_place: crate::config::standalone_app_data_dir,
        engines: Engines {
            index: crate::index_host::index,
            listings: crate::listing_host::listings,
            operations: || crate::operations_host::operations().ok(),
            name_order: || Some(Arc::new(crate::operations_host::name_order::AppNameOrder)),
            volume_host: crate::volume_host::host,
            agent_ops: || Arc::clone(crate::grants::agent_ops::agent_ops()),
        },
        volumes: Volumes {
            facts: || crate::location::facts::now().boxed(),
            get: |volume_id| get_volume_manager().get(volume_id),
            holding: |path| get_volume_manager().mount_id_for_path(path),
            routes_over_its_parent: |path| crate::volume_registry::app_path_routes_over_its_parent(path),
            resolve: |volume_id, path| get_volume_manager().resolve(volume_id.as_str(), path).boxed(),
            resolve_to_list: |volume_id, path| get_volume_manager().resolve_to_list(volume_id.as_str(), path).boxed(),
            cached_space: |volume_id| crate::space_poller::cached_space(volume_id.as_str()),
            sent_path: |text| crate::wire_path::app_path(text).ok().flatten(),
            list: || {
                crate::volume_listing::complete(crate::volumes::list_locations(
                    crate::network::smb_share_label::mounted,
                ))
                .boxed()
            },
            list_within: |limit| crate::volume_listing::list_with_timeout(limit).boxed(),
            is_smb_fs_type: crate::volumes::is_smb_fs_type,
            is_network_fs_type: crate::volumes::is_network_fs_type,
            in_git_portal: crate::file_system::git::wiring::portal_serves,
            in_restic_view: |volume_id, path| {
                crate::file_system::restic::wiring::memo_says_in_a_restic_view(volume_id.as_str(), path)
            },
            unlock: |ask| unlock(ask).boxed(),
            typed_paths: crate::go_to_path::registry,
            eject: |volume_id, scope| crate::volume_lifecycle::eject::eject_scoped(volume_id, scope).boxed(),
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
            toggle_hidden: Box::new(move || crate::menu::toggle_hidden_files(&hidden_of)),
            run_command: Box::new(move |command| {
                ExecuteCommand::new(command, CommandRoad::Mcp).emit_to(&commands_of, "main")
            }),
        },
        logs: Logs {
            dir: crate::logging::log_dir,
            redact_line: crate::redact::redact_line,
            note_content_read: |tool| security_log::record(SecurityEvent::McpContentRead { tool }),
            note_content_refusal: security_log::note_content_refusal,
            report_error,
            contain_panics: |f| crate::crash_reporter::contain_panics(f).is_some(),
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
        servers: servers::answers(app),
        quit: work::quit(app),
        indexing: work::indexing(app),
        sync: work::sync(),
        renames: work::renames(),
        translate: work::translate(app),
        capabilities: crate::platform::capabilities,
        automation: || automation(crate::test_mode::automated_run()),
    }
}

/// Any run counts, `capture` included: it's an E2E run that also takes screenshots.
fn automation(run: AutomatedRun) -> Automation {
    Automation {
        honored: crate::test_mode::E2E_HONORED,
        running: run != AutomatedRun::None,
    }
}

/// An agent's unlock never saves the password: that's a person's call, made with the dialog's checkbox.
async fn unlock(ask: UnlockAsk) -> Result<UnlockOutcome, UnlockError> {
    let never_called_off = CancellationToken::new();
    unlock_within(
        ask.volume_id.as_str(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_e2e_and_a_capture_run_are_automated_and_a_persons_launch_is_not() {
        for (run, running) in [
            (AutomatedRun::None, false),
            (AutomatedRun::E2e, true),
            (AutomatedRun::Capture, true),
        ] {
            assert_eq!(automation(run).running, running, "{run:?}");
        }
    }

    /// A tool called before the app connects answers from nothing, so the connection comes before whatever calls one.
    #[test]
    fn the_app_connects_the_tools_before_anything_can_call_one() {
        use crate::test_support::place_in_lib_rs as place;
        // `place` fails when `lib.rs` has no such call, which nothing else notices: both are `pub` in a crate.
        for connected in [
            "host_wiring::tools::connect(app.handle()",
            "cmdr_tools::hosted::set_about(",
            "cmdr_tools::from_app::report_a_missing_connect_with(",
        ] {
            for later in ["agent::start(", "mcp::start_mcp_server_background("] {
                assert!(place(connected) < place(later), "`{later}` comes before `{connected}`");
            }
        }
        for connected in [
            "host_wiring::tools::connect(app.handle()",
            "cmdr_tools::hosted::set_about(",
        ] {
            let engine = "host_wiring::operations::install(";
            assert!(
                place(connected) < place(engine),
                "`{engine}` comes before `{connected}`"
            );
        }
    }
}
