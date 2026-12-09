//! macOS: an `NSDraggingSession` built on the main thread (`crate::native_drag`), a file-url or a
//! file-promise layout by the session's locality, and the self-drag image swap
//! (`crate::drag_image_swap`).

use super::locality::{SessionLocality, session_locality};
use crate::native_drag::{self, DragRows};
use cmdr_fs::app_path::AppPathBuf;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use tauri::Manager;

/// Builds the session for `paths` on the main thread.
pub(crate) fn start_drag(
    app: tauri::AppHandle,
    paths: Vec<String>,
    icon_path: String,
    source_volume_id: Option<String>,
) -> Result<(), String> {
    // The rows as app paths, for the route check and a promise session, which reads each one
    // back through the source volume (`native_drag/fulfillment.rs`).
    let items: Vec<AppPathBuf> = paths
        .iter()
        .filter_map(|row| crate::commands::wire_path::start_path(row).ok())
        .collect();
    if items.is_empty() {
        return Err("No valid files to drag".to_string());
    }
    let rows = match session_locality(&items, source_volume_id.as_deref()) {
        // A local session hands the OS file URLs, so each row crosses to its native file.
        SessionLocality::Local => {
            let natives: Vec<PathBuf> = paths.iter().filter_map(|row| crate::app_text::native(row)).collect();
            if natives.is_empty() {
                return Err("No valid files to drag".to_string());
            }
            DragRows::Local(natives)
        }
        SessionLocality::Virtual => DragRows::Virtual(items),
    };
    // The drag image the frontend wrote into the OS temp folder: native text.
    let icon = crate::native_text::os_path_buf(icon_path);
    run_drag_on_main_thread(&app, rows, icon, source_volume_id)
}

/// Hops to the AppKit main thread, builds the drag session, and returns synchronously.
/// `NSDraggingItem`s and the source class are not `Send`, so everything happens inside
/// the closure; the result travels back via a one-shot channel.
fn run_drag_on_main_thread(
    app: &tauri::AppHandle,
    rows: DragRows,
    icon_path: PathBuf,
    source_volume_id: Option<String>,
) -> Result<(), String> {
    let window = app.get_webview_window("main").ok_or("Main window not found")?;
    let (tx, rx) = channel();

    app.run_on_main_thread(move || {
        let result = native_drag::start_drag(&window, rows, &icon_path, source_volume_id.as_deref());
        let _ = tx.send(result);
    })
    .map_err(|e| format!("Failed to run on main thread: {}", e))?;

    rx.recv().map_err(|_| "Failed to receive drag result")?
}

/// Nothing to install: the swizzle on wry's own view (`drag_image_detection.rs`) does this job.
pub(crate) fn install_drop_target(_webview: &tauri::Webview<tauri::Wry>) {}

/// Marks the self-drag active with its rich image.
pub(crate) fn prepare_self_drag_overlay(rich_image_path: String) {
    crate::drag_image_swap::set_self_drag_active(rich_image_path);
}

/// Clears the self-drag state.
pub(crate) fn clear_self_drag_overlay() {
    crate::drag_image_swap::clear_self_drag_state();
}

/// Pushes the resolved operation to the swizzle; unknown values are ignored.
pub(crate) fn set_self_drag_resolved_op(operation: String) {
    use crate::drag_image_swap::SelfDragOp;
    let op = match operation.as_str() {
        "copy" => SelfDragOp::Copy,
        "move" => SelfDragOp::Move,
        _ => return,
    };
    crate::drag_image_swap::set_self_drag_resolved_op(op);
}
