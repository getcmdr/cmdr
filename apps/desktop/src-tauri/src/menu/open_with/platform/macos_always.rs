//! macOS: a click in "Cmdr rule for .ext files" (macOS): the files open in the picked app like a plain
//! "Open with" pick, and Cmdr's own rule for the extension is saved (or, for "Stop", removed),
//! after which the main window says so in a toast (`OpenRuleSetByMenu`). The submenu itself is
//! `crates/cmdr-file-tools/src/open_rules/platform/always.rs`'s rows, drawn in `platform/macos.rs`.

use cmdr_listing::ListingId;
use std::path::PathBuf;

use tauri::AppHandle;
use tauri_specta::Event as _;

use super::super::launch_with;
use super::OpenWithTarget;
use crate::file_system::open_rules::platform::always::{AlwaysPick, parse_pick, shared_extension_of_rows};
use crate::file_system::open_rules::{RuleRole, platform as rules_platform, rules};
use crate::file_system::tool_wiring::open_rules::{OpenRuleSetByMenu, change};

const LOG_TARGET: &str = "open_rules";

/// Runs a pick in "Cmdr rule for .ext files" on the rows the menu went up over, and answers whether
/// `id` was one. Runs on the main thread, where muda delivers the click (and where "Other…"'s
/// open panel must run).
pub(crate) fn handle_always_pick(app: &AppHandle<tauri::Wry>, id: &str) -> bool {
    use crate::ignore_poison::IgnorePoison;
    use tauri::Manager as _;

    let Some(pick) = parse_pick(id) else {
        return false;
    };
    let menu_state = app.state::<crate::menu::MenuState<tauri::Wry>>();
    let ctx = menu_state.context.lock_ignore_poison();
    let listed = match pick {
        AlwaysPick::App(bundle_id) => ctx.open_with_apps.get(bundle_id).cloned(),
        AlwaysPick::Current | AlwaysPick::Other | AlwaysPick::Stop => None,
    };
    let rows = ctx.paths.clone();
    let listing_id = ctx.listing_id.clone();
    drop(ctx);

    let Some(extension) = shared_extension_of_rows(&rows) else {
        log::warn!(target: LOG_TARGET, "Always open with: the rows share no one extension for {id}");
        return true;
    };
    let app_path = match pick {
        AlwaysPick::Stop => {
            save(app, extension, None);
            return true;
        }
        // The rule already names this app: open the files with it, and leave the rule be.
        AlwaysPick::Current => {
            open_with_rule_app(app, extension, rows, listing_id);
            return true;
        }
        AlwaysPick::App(bundle_id) => match listed {
            Some(app_path) => app_path,
            None => {
                log::warn!(target: LOG_TARGET, "Always open with: no app for {bundle_id}");
                return true;
            }
        },
        AlwaysPick::Other => match super::other_target(app).and_then(|target| target.app_path().map(Into::into)) {
            Some(app_path) => app_path,
            None => {
                crate::menu::open_with::announce_if_picker_refused(app);
                return true;
            }
        },
    };
    // Open first, so the click answers at once; the rule saves behind it, whether or not this
    // launch went ahead: the person chose the app for the type, and a launch that didn't go ahead
    // said why itself.
    let _ = launch_with(app, &rows, OpenWithTarget::app(app_path.clone()), listing_id.as_ref());
    save(app, extension, Some(app_path));
    true
}

/// Opens `rows` with the Open app the rule for `extension` names. Finding the app is LaunchServices, so
/// it runs off the main thread, and the launch hops back to it like any Open with pick.
fn open_with_rule_app(
    app: &AppHandle<tauri::Wry>,
    extension: String,
    rows: Vec<String>,
    listing_id: Option<ListingId>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let found = tauri::async_runtime::spawn_blocking(move || {
            crate::file_system::open_rules::OPEN_RULES
                .app_for_extension(&extension, RuleRole::Open)
                .and_then(|rule_app| rules_platform::find_app(&rule_app))
        })
        .await;
        let Ok(Some(app_path)) = found else {
            log::warn!(target: LOG_TARGET, "Always open with: the rule's app wasn't found");
            return;
        };
        let main = app.clone();
        if let Err(e) = app.run_on_main_thread(move || {
            // Nothing follows the launch, which says why itself when it doesn't go ahead.
            let _ = launch_with(&main, &rows, OpenWithTarget::app(app_path), listing_id.as_ref());
        }) {
            log::warn!(target: LOG_TARGET, "Always open with: couldn't reach the main thread: {e}");
        }
    });
}

/// Saves the Open app of the rule for `extension` (`None`: removes it) off the main thread, since reading the
/// app's bundle is disk, then tells the main window.
fn save(app: &AppHandle<tauri::Wry>, extension: String, app_path: Option<PathBuf>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let rule_app = match app_path {
            Some(app_path) => {
                match tauri::async_runtime::spawn_blocking(move || rules_platform::rule_app_at(&app_path)).await {
                    Ok(rule_app) => Some(rule_app),
                    Err(e) => {
                        log::warn!(target: LOG_TARGET, "Always open with: couldn't read the app's bundle: {e}");
                        return;
                    }
                }
            }
            None => None,
        };
        let app_name = rule_app.as_ref().map(|rule_app| rule_app.display_name.clone());
        let key = extension.clone();
        let changed = change(&app, "the menu's always open with", move |list| {
            rules::set_for_extension(list, &key, rule_app)
        })
        .await;
        if let Err(refusal) = changed {
            log::warn!(target: LOG_TARGET, "Always open with: the rule for .{extension} wasn't saved: {refusal:?}");
            return;
        }
        if let Err(e) = (OpenRuleSetByMenu { extension, app_name }).emit(&app) {
            log::warn!(target: LOG_TARGET, "Always open with: couldn't tell the main window: {e}");
        }
    });
}
