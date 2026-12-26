//! What's built on the folder a grant holds ([`Held`]): the row for a file there, through whichever reader its kind
//! has, and a temp copy of one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cmdr_archive::ArchiveVolume;
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::archive_format::archive_boundary_candidate_at;
use cmdr_fs::volume::Volume;

use super::archive::{ArchiveRoute, TempCleanup, inspect_route, resolve_archive};
use super::held::{Held, HeldDisk};
use super::{Ask, FileRow, ReadFailure, modified_secs, ok_row, read_content, status_for};
use crate::file_viewer::materialize::{extract_from_archive_for_inspect, temp_copy_of};
use crate::tools::sensitive;
use crate::volume_registry::get_volume_manager;
use cmdr_viewer::ViewerError;
use cmdr_viewer::source::file_name_of;

impl Held {
    /// A temp of Cmdr's own with what [`Self::open`] opens at `place`, for a reader that takes a path.
    pub(crate) fn temp_copy(&self, place: &Path) -> Result<TempCopy, ViewerError> {
        let copy = temp_copy_of(self.open(place)?, &file_name_of(place))?;
        Ok(TempCopy {
            file: copy.temp_file,
            _cleanup: TempCleanup(copy.cleanup_dir),
        })
    }
}

/// A file's copy, removed when this is dropped.
pub(crate) struct TempCopy {
    file: PathBuf,
    _cleanup: TempCleanup,
}

impl TempCopy {
    pub(crate) fn path(&self) -> &Path {
        &self.file
    }
}

/// The row for `path`, a place on ground `held` covers, whose file this OS opens at `native`.
pub(super) fn inspect(held: &Held, path: &str, native: &Path, ask: &Ask, cancel: &AtomicBool) -> FileRow {
    let owned = path.to_string();
    // By name: the place holds no link, and one swapped in since is what `Held::open` is for.
    if let Err(reason) = sensitive::names_gate(path) {
        return FileRow::protected(owned, reason);
    }
    let missing = |path: String| FileRow::Missing { path };
    let Ok(at) = cmdr_fs::app_path::app_text::parse_on_volume(path) else {
        return missing(owned);
    };
    let volume_id = get_volume_manager()
        .mount_id_for_path(path)
        .unwrap_or_else(cmdr_fs::volume::root_volume_id);
    if let Some(route) = archive_route(held, path, &at, volume_id.as_str()) {
        let extract = |_: &AppPath, _: &str, cancel: &AtomicBool| {
            extract_from_archive_for_inspect(Arc::clone(&route.volume), route.entry.clone(), cancel).map(Some)
        };
        return inspect_route(path, &route, volume_id.as_str(), ask, cancel, &extract)
            .unwrap_or_else(|| missing(owned));
    }
    let metadata = match held.open(native).and_then(|file| file.metadata()) {
        Ok(metadata) => metadata,
        Err(error) => return status_for(owned, ReadFailure::Io(error)),
    };
    if metadata.is_dir() {
        return FileRow::Folder { path: owned };
    }
    match read_content(native, metadata.len(), ask, cancel) {
        Ok(content) => ok_row(owned, &at, Some(metadata.len()), modified_secs(&metadata), content),
        Err(failure) => status_for(owned, failure),
    }
}

/// The archive serving `path`, read through [`HeldDisk`]. `None` when none does. Whether a name is an archive's is
/// the manager's to say, and it looks by path; what's read after that never is.
fn archive_route(held: &Held, path: &str, at: &AppPath, volume_id: &str) -> Option<ArchiveRoute> {
    let (file, _) = archive_boundary_candidate_at(at)?;
    // Nothing is asked about a file outside, and a folder with an archive's name is a folder.
    let inside = held.open(&cmdr_fs::app_path::app_text::native(&file.wire())?).ok()?;
    if !inside.metadata().ok()?.is_file() {
        return None;
    }
    let disk = HeldDisk::new(held.clone(), file.parent()?.to_owned());
    through(resolve_archive(path, volume_id)?, &file, Arc::new(disk), volume_id)
}

/// `route` with its archive read through `disk`, which holds `outermost`, and the archives around it too.
fn through(route: ArchiveRoute, outermost: &AppPath, disk: Arc<dyn Volume>, volume_id: &str) -> Option<ArchiveRoute> {
    let parent: Arc<dyn Volume> = match *route.archive_path == *outermost {
        true => disk,
        false => {
            let around = resolve_archive(&route.archive_path.parent()?.wire(), volume_id)?;
            through(around, outermost, disk, volume_id)?.volume
        }
    };
    let format = route.archive()?.format();
    let is_a_program = route
        .archive_path
        .extension()
        .is_some_and(|ext| ext.wire().eq_ignore_ascii_case("exe"));
    if is_a_program {
        // A self-extracting one starts past the program's own bytes, which only the volume the panes read it by
        // knows: read as the program it is.
        return None;
    }
    let volume = ArchiveVolume::new_at(parent, route.archive_path.clone(), format, crate::volume_host::host());
    Some(ArchiveRoute {
        volume: Arc::new(volume),
        ..route
    })
}
