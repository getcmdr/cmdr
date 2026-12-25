//! Whether an archive whose extension the person ADDED (Settings › Opening files) takes
//! writes. Such a name says no format, so the frontend can't tell from it, as it does
//! for `.zip` and `.cbz`; the backend confirmed the format from the file's bytes when it
//! routed the archive, and answers from that. `crates/cmdr-archive/DETAILS.md` §
//! "Archive extensions the person added".

use crate::volume_registry::{ArchiveWritability, get_volume_manager};

/// How writes into the archive at `path` (the archive file, or any path inside it) on
/// `volume_id` go: `writable` for a zip on the archive route, `writableDocument` for a
/// document there, `readOnly` for any other confirmed archive, `notAnArchive` when
/// nothing routes there (a plain file, its bytes no archive format, or bytes that
/// couldn't be read), `undecided` when the drive outran the routing deadline. Resolves
/// the archive as a listing entering it would, so it costs the same confirm (a stat,
/// and for an added name its bytes once per file identity).
#[tauri::command]
#[specta::specta]
pub async fn archive_writability(volume_id: String, path: String) -> ArchiveWritability {
    let Ok(path) = crate::commands::wire_path::read_on_volume(&path) else {
        return ArchiveWritability::NotAnArchive;
    };
    get_volume_manager().archive_writability(&volume_id, &path).await
}
