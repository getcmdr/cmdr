//! What the agents' tools need of the running app (`tools/from_app.rs`): whoever answers each function.

mod app_names;
mod disk_access;
mod live_search;
mod tags;

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::FutureExt;
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

use crate::file_system::volume::unlock::unlock_within;
use crate::file_viewer::materialize;
use crate::tools::from_app::{self, Apps, Engines, FromApp, Previews, Search, Tags, UnlockAsk, Volumes};
use crate::volume_registry::get_volume_manager;
use cmdr_fs::volume::{UnlockError, UnlockOutcome};

/// Connects the tools. Call once in `setup()`, before anything can call one.
pub(crate) fn connect(app: &AppHandle) {
    let app = app.clone();
    from_app::connect(answers(Box::new(move || crate::config::resolved_app_data_dir(&app))));
}

/// The app's own answers for a test binary, which runs no launch: the data folder is the one a store without an
/// `AppHandle` uses, a scratch folder of this process unless the test named one.
#[cfg(test)]
pub(crate) fn for_tests() -> FromApp {
    answers(Box::new(|| {
        let dir = crate::config::standalone_app_data_dir().ok_or("no data folder")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }))
}

/// Each function asks its subsystem per call, ❌ never here: most aren't up yet.
fn answers(data_dir: Box<dyn Fn() -> Result<PathBuf, String> + Send + Sync>) -> FromApp {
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
