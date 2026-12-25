//! The archive kind: a `.zip` (or tar, 7z) named in `paths`, a directory inside one, or a
//! file inside one, each answered the way the pane browses an archive.
//!
//! Detection and routing are the volume manager's (`VolumeManager::resolve`: the shared
//! boundary detector, confirmed by magic bytes, plus the on-demand `ArchiveVolume` and its
//! LRU), so the agent and the pane see one tree, and a mislabeled `.zip` falls through to
//! the plain pipeline as text or binary. A directory (the archive root, or one inside it)
//! is listed from the archive's cached index, which is where `encrypted` lives (`FileEntry`
//! can't carry it); with `find`, the entries below it whose names match take the listing's
//! place (`archive_entries.rs`). A file is streamed to the viewer's bounded temp
//! (`file_viewer::materialize`, the same 256 MiB refuse-before-extract cap) and read by
//! the normal per-kind pipeline, and [`TempCleanup`] removes the temp however the read ends.
//! An encrypted file is refused before any byte is extracted: the tool has no password path.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};

use serde::Serialize;

use super::archive_entries::{ArchiveEntries, listing, name_matches, unix_secs};
use super::held;
use super::photo_dates::{self, PhotoDates};
use super::spreadsheet;
use super::{Ask, Content, FileRow, ReadFailure, TextAsk, UnreadableReason, ok_row, status_for};
use crate::file_system::volume::RoutedKind;
use crate::file_system::volume::{Volume, VolumeError};
use crate::file_viewer::ViewerError;
use crate::file_viewer::materialize::MaterializedFile;
use crate::volume_registry::get_volume_manager;
use cmdr_archive::ArchiveNode;
use cmdr_archive::ArchiveVolume;
use cmdr_fs::archive_format::{ArchiveFormat, archive_boundary_candidate_at};

/// The extract step, as a value so a test can shrink the cap and point the temp at its own
/// dir. Production passes `materialize::extract_if_routed_for_inspect`.
pub(crate) type ExtractFn<'a> =
    &'a (dyn Fn(&AppPath, &str, &AtomicBool) -> Result<Option<MaterializedFile>, ViewerError> + Sync);

// ── Result DTOs ─────────────────────────────────────────────────────────────

/// An archive, or a directory inside one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveContent {
    /// `ArchiveFormat::label()`: `zip`, `tar.gz`, `7z`, ...
    pub format: String,
    /// `""` for the archive root, else the inner directory asked about (`/`-separated).
    pub inner: String,
    #[serde(flatten)]
    pub entries: ArchiveEntries,
    /// Whether any entry anywhere in the archive is encrypted.
    pub has_encrypted_entries: bool,
    /// When the photos and videos under it were taken, when the call asked
    /// (`photoDates`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_dates: Option<PhotoDates>,
}

// ── Routing ─────────────────────────────────────────────────────────────────

/// Where a requested path sits relative to the archives the volume manager knows.
pub(super) enum Routed {
    /// Not an archive path (no archive-named component, or one that isn't a real
    /// archive): read it with `std::fs`.
    Plain,
    /// The row for a path that crosses into a confirmed archive.
    Row(FileRow),
}

/// Route `path` through the volume manager. A pure string check gates everything: a path
/// with no archive-named component costs no I/O here.
pub(super) fn route_archive_path(
    path: &str,
    volume_id: &str,
    ask: &Ask,
    cancel: &AtomicBool,
    extract: ExtractFn,
) -> Routed {
    let Some(route) = resolve_archive(path, volume_id) else {
        return Routed::Plain;
    };
    match inspect_route(path, &route, volume_id, ask, cancel, extract) {
        Some(row) => Routed::Row(row),
        None => Routed::Plain,
    }
}

/// The row for `path`, which `route` serves.
pub(super) fn inspect_route(
    path: &str,
    route: &ArchiveRoute,
    volume_id: &str,
    ask: &Ask,
    cancel: &AtomicBool,
    extract: ExtractFn,
) -> Option<FileRow> {
    Some(inspect_archive_path(
        Located {
            path,
            at: &route.requested,
            archive_path: &route.archive_path,
            inner: &route.inner,
            volume_id,
        },
        route.archive()?,
        ask,
        cancel,
        extract,
    ))
}

/// A path that crosses into a confirmed archive: the archive volume serving it, and where
/// the path sits on it.
pub(super) struct ArchiveRoute {
    /// Always an [`ArchiveVolume`] ([`resolve_archive`] checked).
    pub volume: Arc<dyn Volume>,
    /// The path on `volume`, as its listing and its extracts name it.
    pub entry: AppPathBuf,
    /// The requested path, read as the app path it spells.
    pub requested: AppPathBuf,
    /// The archive file: the requested path or its ancestor.
    pub archive_path: AppPathBuf,
    /// The path inside it (the index key), `""` for the archive itself.
    pub inner: String,
}

impl ArchiveRoute {
    pub(super) fn archive(&self) -> Option<&ArchiveVolume> {
        self.volume.as_any().downcast_ref::<ArchiveVolume>()
    }
}

/// The archive route for `path`, or `None` when it reads as a plain path (no
/// archive-named component, a name that isn't a real archive, an unmount race). The one
/// resolve the per-path read and the one-pass read (`one_pass.rs`) share.
pub(super) fn resolve_archive(path: &str, volume_id: &str) -> Option<ArchiveRoute> {
    // The dispatch's path door already answered every `..` (`tools/agent_path.rs`), so the
    // text reads as the app path it is; text that isn't one has no archive to route through.
    let Ok(Some(app_path)) = crate::wire_path::app_path(path) else {
        return None;
    };
    // The one inner-path parser (`archive_format.rs`): the archive file, and the path inside
    // it (empty for the archive itself), which is also the index key.
    archive_boundary_candidate_at(&app_path)?;
    let resolved = tauri::async_runtime::block_on(get_volume_manager().resolve(volume_id, &app_path));
    if !resolved.routed.is_some_and(RoutedKind::is_archive) {
        return None;
    }
    // `None` is an unmount race after the boundary confirmed; the plain pipeline's stat
    // then answers honestly (`missing`).
    let volume = resolved.volume?;
    // The archive that SERVES the path, the innermost one for an archive inside an
    // archive (❌ never the leftmost archive-named name), and the path inside it.
    let archive_path = volume.root().to_owned();
    let inner = app_path.strip_prefix(&archive_path)?.wire().into_owned();
    let route = ArchiveRoute {
        volume,
        entry: resolved.path,
        requested: app_path,
        archive_path,
        inner,
    };
    route.archive()?;
    Some(route)
}

/// Where a requested path sits: the archive file, and the inner path (the index key).
struct Located<'a> {
    path: &'a str,
    /// `path` as the app path it spells.
    at: &'a AppPath,
    archive_path: &'a AppPath,
    /// `""` for the archive itself.
    inner: &'a str,
    volume_id: &'a str,
}

/// The row for a path inside (or naming) a confirmed archive.
fn inspect_archive_path(
    at: Located<'_>,
    archive: &ArchiveVolume,
    ask: &Ask,
    cancel: &AtomicBool,
    extract: ExtractFn,
) -> FileRow {
    let Located {
        path,
        at,
        archive_path,
        inner,
        volume_id,
    } = at;
    let owned = path.to_string();
    let index = match tauri::async_runtime::block_on(archive.index()) {
        Ok(index) => index,
        Err(e) => return status_for_volume(owned, e),
    };
    let Some(node) = index.get(inner) else {
        return FileRow::Missing { path: owned };
    };

    if node.is_dir {
        // The archive root's metadata is the `.zip` file's own (size on disk), read where the
        // OS opens it; an inner directory has none to report, nor has an archive on a phone.
        let (size, modified) = if inner.is_empty() {
            match archive_path
                .to_native()
                .map(|file| held::metadata(ask.held.as_ref(), &file))
            {
                Ok(Ok(meta)) => (Some(meta.len()), super::modified_secs(&meta)),
                _ => (None, None),
            }
        } else {
            (None, unix_secs(node.modified))
        };
        // A workbook is a zip in every byte, and what's in it is its rows. Its parts still list
        // under its inner folders (`book.xlsx/xl`), and a call for photo dates wants the archive.
        if inner.is_empty() && archive.format() == ArchiveFormat::Ooxml && !ask.media.photo_dates {
            match spreadsheet::read(archive, ask, cancel) {
                Ok(Some(content)) => return ok_row(owned, at, size, modified, Content::Spreadsheet(content)),
                Ok(None) => {}
                Err(reason) => return FileRow::protected(owned, reason),
            }
        }
        // The format the archive was registered with: its name's, or for a name the
        // person added, the one its bytes were confirmed as.
        let format = archive.format().label();
        let entries = match &ask.text {
            TextAsk::Find(matcher) => ArchiveEntries::Matching {
                name_matches: name_matches(&index, inner, matcher, ask.offset, cancel),
            },
            TextAsk::Window(_) => ArchiveEntries::Listing(listing(&index.list(inner).unwrap_or_default(), ask.offset)),
        };
        let photo_dates = ask
            .media
            .photo_dates
            .then(|| photo_dates::summarize(archive, &index, inner, ask.media, cancel, photo_dates::Limits::DEFAULT));
        let content = ArchiveContent {
            format: format.to_string(),
            inner: inner.to_string(),
            entries,
            has_encrypted_entries: index.has_encrypted_entries(),
            photo_dates,
        };
        return ok_row(owned, at, size, modified, Content::Archive(content));
    }

    if node.encrypted {
        return FileRow::Unreadable {
            path: owned,
            reason: UnreadableReason::Encrypted,
        };
    }
    let extracted = match extract(at, volume_id, cancel) {
        Ok(Some(extracted)) => extracted,
        // The boundary confirmed a moment ago and is gone now: an unmount race.
        Ok(None) => return FileRow::Missing { path: owned },
        Err(e) => return status_for(owned, ReadFailure::Viewer(e)),
    };
    row_from_extracted(owned, at, &node, extracted, ask, cancel)
}

/// The row for an archive FILE whose bytes sit in `extracted`, read by the per-kind
/// pipeline under the node's size and date. Shared by the per-path read above and the
/// one-pass read (`one_pass.rs`), so a member answers the same row either way. Owns the
/// temp: removed however the read ends.
pub(super) fn row_from_extracted(
    owned: String,
    at: &AppPath,
    node: &ArchiveNode,
    extracted: MaterializedFile,
    ask: &Ask,
    cancel: &AtomicBool,
) -> FileRow {
    let _cleanup = TempCleanup(extracted.cleanup_dir);
    let size = node
        .size
        .or_else(|| std::fs::metadata(&extracted.temp_file).ok().map(|m| m.len()))
        .unwrap_or(0);
    match super::read_content(&extracted.temp_file, size, &ask.of_a_temp(), cancel) {
        Ok(content) => ok_row(owned, at, Some(size), unix_secs(node.modified), content),
        Err(failure) => status_for(owned, failure),
    }
}

/// Removes an extraction's temp subdir when dropped, so an early return or a panic in
/// the per-kind pipeline can't leak it. The viewer ties the same dir to its session
/// instead (`file_viewer/DETAILS.md` § Preview of a routed file).
pub(crate) struct TempCleanup(pub(crate) PathBuf);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        if let Err(e) = cmdr_fs::dir_read::remove_dir_all(&self.0) {
            log::debug!(
                target: "agent::tools::inspect",
                "inspect_file: could not remove the extraction temp {}: {e}",
                cmdr_fs::log_private::LogPrivate::dir_path(&self.0)
            );
        }
    }
}

/// The typed status for an archive that couldn't be read. The archive layer types a
/// failed parse three ways: `ArchiveDamaged` for a structurally damaged file (`corrupt`),
/// `NotSupported` for what it can't serve (an unsupported codec, a non-archive:
/// `unsupported`), and `ArchiveTooLarge` for one past its limits (`tooLargeToBrowse`).
/// Only the first is a damaged file, and the model relays the word it gets.
pub(super) fn status_for_volume(path: String, err: VolumeError) -> FileRow {
    let reason = match err {
        VolumeError::NotFound(_) => return FileRow::Missing { path },
        VolumeError::PermissionDenied { .. } => UnreadableReason::Permission,
        VolumeError::NeedsPassword { .. } => UnreadableReason::Encrypted,
        VolumeError::ArchiveDamaged(_) => UnreadableReason::Corrupt,
        VolumeError::NotSupported => UnreadableReason::Unsupported,
        VolumeError::ArchiveTooLarge(_) => UnreadableReason::TooLargeToBrowse,
        _ => UnreadableReason::Io,
    };
    FileRow::Unreadable { path, reason }
}
