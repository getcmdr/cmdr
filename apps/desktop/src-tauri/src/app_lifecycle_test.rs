//! What goes with the main window, in its order. Each effect is seen where it runs: by its own log
//! line, or by the note it leaves in a test build (`test_support::note_effect`). ❗ `capture_logs`
//! hears this thread alone, so an effect that moved to another thread goes missing here.

use tauri::Manager;
use tauri::test::MockRuntime;

use super::on_window_destroyed;
use crate::listing_host::listings;
use crate::listing_host::tests::support::record_lifecycle_of;
use crate::main_window_visibility::set_windowless;
use crate::test_support::{EFFECT, capture_logs};
use crate::ui_state::{ArchivePasswordPromptStore, SoftDialogTracker};
use cmdr_listing::testing::TestListing;

/// An app holding what `setup` manages for the main window's frontend.
fn app() -> tauri::App<MockRuntime> {
    let app = tauri::test::mock_app();
    app.manage(SoftDialogTracker::new());
    app.manage(ArchivePasswordPromptStore::new());
    app
}

/// Every effect the main window's `Destroyed` had on this thread, in order.
fn effects_of_main_destroyed(app: &tauri::App<MockRuntime>) -> Vec<String> {
    let ((), logs) = capture_logs(|| on_window_destroyed(app.handle(), "main"));
    logs.into_iter()
        .filter_map(|line| match line.target.as_str() {
            EFFECT => Some(line.message),
            "background" if line.message.starts_with("the main window is gone") => Some("said so".to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_background_close_lets_go_of_everything_the_window_held_in_order() {
    let app = app();
    let listing = TestListing::new().insert(listings(), "destroyed");
    record_lifecycle_of(listing.id());
    app.state::<SoftDialogTracker>().open("about".to_string());
    set_windowless(true);

    let effects = effects_of_main_destroyed(&app);

    let mut expected = vec![
        "listing ended",
        "dialogs forgotten",
        "password prompt cleared",
        "questions answered",
    ];
    // Linux takes no reveals from other apps.
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        expected.push("reveals park");
    }
    expected.extend(["searches stopped", "about cards stopped", "window hidden"]);
    if cfg!(target_os = "macos") {
        expected.push("out of the Dock");
    }
    expected.extend(["said so", "menu bar item refreshed", "sync sessions closed"]);
    assert_eq!(effects, expected);
    assert!(!listings().contains(listing.id()));
    assert!(app.state::<SoftDialogTracker>().get_open_types().is_empty());
}

/// With a window that can act, the destroy is a quit: the services stop, and what the window held
/// goes with the process.
#[test]
fn a_quits_destroy_stops_the_services() {
    let app = app();

    assert_eq!(
        effects_of_main_destroyed(&app),
        ["services stopped", "sync sessions closed"]
    );
}
