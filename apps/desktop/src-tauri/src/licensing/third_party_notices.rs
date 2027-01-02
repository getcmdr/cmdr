//! The third-party notices that ship inside the app.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, Runtime, path::BaseDirectory};

/// The notices' name, in the repo root and at the top of every build's resources
/// (`tauri.conf.json`'s `bundle.resources`, which `tauri_config.rs` holds to this).
pub const THIRD_PARTY_NOTICES: &str = "THIRD-PARTY-NOTICES.md";

/// The bundled notices file, if this build has it.
pub fn third_party_notices_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let path = app.path().resolve(THIRD_PARTY_NOTICES, BaseDirectory::Resource);
    let path = path.inspect_err(|error| log::warn!("Couldn't resolve the bundled third-party notices: {error}"));
    let path = path.ok().filter(|path| path.is_file());
    if path.is_none() {
        log::warn!("This build has no {THIRD_PARTY_NOTICES} among its resources");
    }
    path
}
