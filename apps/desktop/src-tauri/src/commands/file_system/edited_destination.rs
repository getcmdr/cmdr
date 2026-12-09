//! The transfer dialog's destination box, read back to its address.
//!
//! The box SHOWS its prefill (every escape as U+FFFD, `withoutEscapes`), so the text a person
//! leaves in it isn't an address. This maps it back in the backend, the one door the rename
//! editor shares (`cmdr_fs::app_path::edited_address`, `AppNameBuf::from_edit`): what they
//! left untouched keeps the prefill's (or a source's) own spelling, and only what they typed
//! is read literally. `apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § "The box
//! shows text, `editedPath` is the address".

use cmdr_fs::app_path::{AppNameBuf, PathArithmetic, edited_address};

/// The address the box's text `edited` means, given the `prefill` address it was last set
/// from and the transfer's `source_paths`. Pure text work, no I/O; async so it never runs
/// on the main thread.
#[tauri::command]
#[specta::specta]
pub async fn edited_destination(prefill: String, edited: String, source_paths: Vec<String>) -> String {
    let sources: Vec<AppNameBuf> = source_paths
        .iter()
        .filter_map(|path| crate::commands::wire_path::app_path(path).ok().flatten())
        .filter_map(|path| path.file_name().map(ToOwned::to_owned))
        .collect();
    let sources: Vec<_> = sources.iter().map(AppNameBuf::as_app_name).collect();
    edited_address(&prefill, &edited, &sources, cmdr_fs::typed_path::namer_of(&edited))
}
