//! In-process mock of the macOS pasteboard for E2E builds.
//!
//! Gated behind the `playwright-e2e` Cargo feature so prod and dev binaries
//! never link this code. The three exported functions match the signatures
//! of `pasteboard.rs` so the call sites in `platform/macos.rs` stay
//! identical between configurations.
//!
//! Backed by the shared `store` module; the prod module's runtime
//! `CMDR_CLIPBOARD_BACKEND=mock` override delegates to the same store, so
//! tests that read via the mock see what the prod-feature-built-with-env
//! path wrote.

use std::path::PathBuf;

use objc2::MainThreadMarker;

use super::store;
use super::store::ClipboardData;

/// Stores file URLs in the in-process clipboard mock instead of NSPasteboard. Answers the count of this
/// write.
pub fn write_file_urls_to_clipboard(_mtm: MainThreadMarker, paths: &[PathBuf]) -> Result<isize, String> {
    if paths.is_empty() {
        return Err("No paths to write to clipboard".to_string());
    }
    let write_count = store::write_paths(paths);
    log::info!(target: "clipboard", "[mock] wrote {} file URL(s) to in-process clipboard", paths.len());
    Ok(write_count)
}

/// Returns the most recently written file URLs, or an empty Vec when the store is empty.
pub fn read_file_urls_from_clipboard(_mtm: MainThreadMarker) -> Result<Vec<PathBuf>, String> {
    Ok(store::read_paths())
}

/// Returns the most recently written newline-joined paths as text.
pub fn read_text_from_clipboard(_mtm: MainThreadMarker) -> Option<String> {
    store::read_text()
}

/// Stores plain text in the in-process clipboard mock.
pub fn write_text_to_clipboard(text: String) {
    store::write_text(text);
    log::info!(target: "clipboard", "[mock] wrote text to in-process clipboard");
}

/// Stores an entry of files on a server or a phone, with its text.
pub fn write_remote_entry_to_clipboard(_mtm: MainThreadMarker, entry: &[u8], text: String) -> Result<isize, String> {
    Ok(store::write_remote(entry, text))
}

/// Returns the entry of files on a server or a phone, or `None` when the store holds something else.
pub fn read_remote_entry_from_clipboard(_mtm: MainThreadMarker) -> Option<Vec<u8>> {
    store::read_remote()
}

/// Empties the store.
pub fn clear_clipboard(_mtm: MainThreadMarker) {
    store::clear();
}

/// How many writes the store has seen.
pub fn clipboard_write_count(_mtm: MainThreadMarker) -> isize {
    store::write_count()
}

/// Returns the injected raw clipboard flavors. Mirrors
/// `pasteboard::read_pasteboard_data` for the E2E build (the picking runs
/// off-main in the command, same as prod).
pub fn read_pasteboard_data(_mtm: MainThreadMarker) -> ClipboardData {
    store::read_clipboard_data()
}
