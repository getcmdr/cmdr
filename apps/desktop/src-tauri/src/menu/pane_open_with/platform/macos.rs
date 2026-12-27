//! macOS: LaunchServices' apps for the rows, and picks launched through the right-click menu's
//! `launch_with`. The app is looked up again at each pick, off the main thread and under a deadline,
//! so one uninstalled since the menu went up launches nothing.

use std::time::Duration;

use cmdr_fs::deadline::{blocking_typed_result_with_timeout, blocking_with_timeout};
use cmdr_listing::Listings;
use tauri::AppHandle;

use super::super::{Offered, OpenWithOutcome, OpenWithRows};
use crate::file_system::default_app::listing_paths_reach_other_apps;
use crate::file_system::open_rules::platform::find_app;
use crate::file_system::open_rules::rules::same_app;
use crate::file_system::open_rules::{OpenRuleAppChoice, RuleApp};
use crate::file_system::open_with::{AppCandidate, compute_open_with_menu};
use crate::file_system::send_to::SEND_TO;
use crate::menu::context_menu_facts::paths_to_ask_about;
use crate::menu::open_with::platform::{OpenWithTarget, PickedFrom, other_target_for, remember_pick_for};
use crate::menu::open_with::{Launch, RowsForApps, announce_if_picker_refused, launch_with, rows_for_apps};
use crate::remote_edit::RemoteEditing;

const LOG_TARGET: &str = "open_with";

/// How long the open menu waits for LaunchServices before it lists the remembered apps alone.
const OFFERED_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a pick waits for its app to be found: a lookup, and a `stat` that can hang on a dead
/// mount.
const FIND_TIMEOUT: Duration = Duration::from_secs(2);

/// [`super::is_offered`]. In memory.
pub(crate) fn is_offered(app: &AppHandle, listings: &Listings, rows: &OpenWithRows) -> bool {
    // A folder on a server or a phone has no path another app reads. The right-click menu offers
    // "Open with" over one and says so at the pick.
    let is_out_of_reach = rows.hold_a_folder && !listing_paths_reach_other_apps(rows.listing_id.as_ref());
    !is_out_of_reach && !split(app, listings, rows).hold_a_folder_only_cmdr_reads
}

/// The rows by how an app gets each, as the right-click menu splits them.
fn split(app: &AppHandle, listings: &Listings, rows: &OpenWithRows) -> RowsForApps {
    // Search results have no listing to ask, but a lone row's kind is known.
    let known = match rows.paths.as_slice() {
        [row] => Some((row.as_str(), rows.hold_a_folder)),
        _ => None,
    };
    rows_for_apps(
        RemoteEditing::of(app).as_deref(),
        listings,
        &rows.paths,
        rows.listing_id.as_ref(),
        known,
    )
}

/// [`super::offered`].
pub(crate) async fn offered(app: &AppHandle, listings: &Listings, rows: OpenWithRows) -> Option<Offered> {
    let split = split(app, listings, &rows);
    let answer = blocking_with_timeout(OFFERED_TIMEOUT, None, move || {
        let menu = compute_open_with_menu(paths_to_ask_about(&split.native, &split.server_file_names));
        Some(Offered {
            choices: menu.choices.candidates.into_iter().map(as_choice).collect(),
            hold_a_folder: menu.rows_hold_a_folder,
        })
    })
    .await;
    if answer.is_none() {
        log::warn!(target: LOG_TARGET, "LaunchServices took over {OFFERED_TIMEOUT:?}, so the menu suggests none");
    }
    answer
}

fn as_choice(candidate: AppCandidate) -> OpenRuleAppChoice {
    OpenRuleAppChoice {
        icon: candidate
            .icon
            .and_then(|icon| crate::icons::rgba_to_data_url(&icon.rgba, icon.width, icon.height)),
        is_default: candidate.is_default,
        app: RuleApp {
            bundle_id: Some(candidate.bundle_id),
            path: candidate.app_path,
            display_name: candidate.display_name,
        },
    }
}

/// [`super::open_with`].
pub(crate) async fn open_with(
    app: &AppHandle,
    listings: &Listings,
    picked: RuleApp,
    rows: OpenWithRows,
) -> OpenWithOutcome {
    if !is_offered(app, listings, &rows) {
        return OpenWithOutcome::FolderOnlyCmdrReads;
    }
    let found = blocking_typed_result_with_timeout(
        FIND_TIMEOUT,
        || OpenWithOutcome::NotCheckedInTime,
        |detail| {
            crate::log_error!(target: LOG_TARGET, "looking for a picked app panicked: {detail}");
            OpenWithOutcome::NotCheckedInTime
        },
        move || {
            let path = find_app(&picked).ok_or(OpenWithOutcome::NotInstalled)?;
            let (_, remembered) = SEND_TO.snapshot();
            let from = if remembered.iter().any(|entry| same_app(&entry.app, &picked)) {
                PickedFrom::SendTo
            } else {
                PickedFrom::Listed
            };
            Ok((path, from))
        },
    )
    .await;
    let (app_path, from) = match found {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    let handle = app.clone();
    on_main_thread(app, move || launch(&handle, OpenWithTarget::app(app_path), &rows, from)).await
}

/// [`super::open_with_other`].
pub(crate) async fn open_with_other(app: &AppHandle, listings: &Listings, rows: OpenWithRows) -> OpenWithOutcome {
    if !is_offered(app, listings, &rows) {
        return OpenWithOutcome::FolderOnlyCmdrReads;
    }
    let handle = app.clone();
    on_main_thread(app, move || match other_target_for(rows.hold_a_folder) {
        Some(target) => launch(&handle, target, &rows, PickedFrom::Other),
        None => {
            announce_if_picker_refused(&handle);
            OpenWithOutcome::Cancelled
        }
    })
    .await
}

/// Launches `target` on the rows and remembers it when it should be. On the main thread, like the
/// right-click menu's. The E2E build records the rows instead: the suite can't close the app.
fn launch(app: &AppHandle, target: OpenWithTarget, rows: &OpenWithRows, from: PickedFrom) -> OpenWithOutcome {
    if cfg!(feature = "playwright-e2e") {
        #[cfg(feature = "playwright-e2e")]
        rows.paths.iter().cloned().for_each(crate::open_mock::record);
    } else if launch_with(app, &rows.paths, target.clone(), rows.listing_id.as_ref()) == Launch::Not {
        return OpenWithOutcome::NotOpened;
    }
    remember_pick_for(app, &target, from, rows.hold_a_folder);
    OpenWithOutcome::Opened
}

/// Runs `body` on the main thread and waits for its answer. No deadline: "Other…" waits for a person.
async fn on_main_thread(app: &AppHandle, body: impl FnOnce() -> OpenWithOutcome + Send + 'static) -> OpenWithOutcome {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if let Err(e) = app.run_on_main_thread(move || {
        let _ = tx.send(body());
    }) {
        log::warn!(target: LOG_TARGET, "Couldn't reach the main thread for \"Open with\": {e}");
        return OpenWithOutcome::NotOpened;
    }
    rx.await.unwrap_or(OpenWithOutcome::NotOpened)
}
