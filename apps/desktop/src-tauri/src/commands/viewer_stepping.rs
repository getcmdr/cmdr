//! Next file and Previous file in the viewer: the IPC over `file_viewer/stepping.rs`.
//!
//! The listing reads are in memory and stop at the nearest file, so they carry no timeout.

use tauri::Manager as _;
use tauri_specta::Event as _;

use crate::file_viewer::{ViewerCanStep, ViewerStep, ViewerStepDirection, ViewerStepError, ViewerStepping};
use crate::listing_host::listings;
use cmdr_listing::ListingId;

/// The viewer window `window_label` is about to open the file `name` of the pane's listing
/// `listing_id`, so it can step through that folder. The pane calls this BEFORE it creates the
/// window: the window asks `viewer_can_step` as soon as it's up.
///
/// `among` keeps it to those files of the folder, the ones selected when it opened; `None` is
/// all of them.
#[tauri::command]
#[specta::specta]
pub async fn viewer_register_step_origin(
    app_handle: tauri::AppHandle,
    window_label: String,
    listing_id: String,
    name: String,
    among: Option<Vec<String>>,
) {
    let listing = ListingId::from_wire(listing_id);
    app_handle
        .state::<ViewerStepping>()
        .register(listings(), &window_label, listing, name, among);
}

/// Which ways the window can step now, for its Go menu. Neither for a window that wasn't
/// opened from a folder's pane.
#[tauri::command]
#[specta::specta]
pub async fn viewer_can_step(app_handle: tauri::AppHandle, window_label: String) -> ViewerCanStep {
    app_handle.state::<ViewerStepping>().can_step(listings(), &window_label)
}

/// Moves the window to the next or previous file of its folder, and tells the main window so
/// the pane's cursor goes along. Answers the file; the window opens it with `viewer_open`.
#[tauri::command]
#[specta::specta]
pub async fn viewer_step(
    app_handle: tauri::AppHandle,
    window_label: String,
    direction: ViewerStepDirection,
) -> Result<ViewerStep, ViewerStepError> {
    let (step, stepped) = app_handle
        .state::<ViewerStepping>()
        .step(listings(), &window_label, direction)?;
    // Best-effort: with the main window closed there's no cursor to move.
    let _ = stepped.emit_to(&app_handle, "main");
    Ok(step)
}

/// Tells the viewer menu bar which ways the viewer in front can step, which is what greys Go >
/// Previous file and Next file. Pushed like `viewer_set_history_state`.
#[tauri::command]
#[specta::specta]
pub fn viewer_set_step_state(app_handle: tauri::AppHandle, can_step: ViewerCanStep) {
    super::file_viewer::note_viewer_go(&app_handle, |go| {
        go.previous_file = can_step.previous;
        go.next_file = can_step.next;
    });
}
