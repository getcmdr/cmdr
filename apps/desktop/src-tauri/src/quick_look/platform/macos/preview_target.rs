//! What the panel previews for a pane's path, decided before any AppKit hop.
//!
//! `QLPreviewPanel` needs an `NSURL` to a real file. A path with a file of its own on a
//! volume macOS can see goes to the panel as it is. A path only a ROUTE serves (a file
//! inside a zip opened as a folder, a blob in a repo's `.git` trees) or on a volume whose
//! paths aren't OS-visible (a phone over MTP or ADB, an SFTP, S3, or WebDAV server) has no
//! file behind it, so it's copied out to the viewer's bounded temp
//! (`file_viewer/materialize.rs`) under the Quick Look size limit (`size_limit.rs`), and
//! the panel previews the copy.
//!
//! Cursor-follow can ask for a new entry every few hundred ms, so each request takes a
//! [`PullTicket`] from [`PULLS`]: taking one stops the previous request's pull at its
//! next chunk, and the main-thread hop shows a result only while its ticket is still
//! the latest. The copy lives as long as the panel shows it (the controller holds it)
//! and goes on the next re-target or close; a crash leaves it to the viewer's startup
//! reaper, since it's the same `.cmdr-viewer-*` family.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;

use crate::file_viewer::host::pulls::PreviewTemp;
use crate::file_viewer::materialize::{MaterializedFile, unkeyed_preview_temp};
use crate::file_viewer::{PendingOpen, ViewerError};
use crate::ignore_poison::IgnorePoison;

use crate::quick_look::QuickLookOutcome;

/// What the panel shows for a request, or why it shows nothing.
#[derive(Debug)]
pub(crate) enum PreviewTarget {
    /// The path itself: a file macOS can open where it is.
    Path(PathBuf),
    /// A temp copy of a file the OS can't open, removed when dropped.
    Copy(PreviewTemp),
    /// Nothing to show, and why.
    Refused(QuickLookOutcome),
}

impl PreviewTarget {
    /// The file to hand the panel and the copy to keep alive while it shows it, or the
    /// refusal to answer the frontend with.
    pub(crate) fn into_shown(self) -> Result<(PathBuf, Option<PreviewTemp>), QuickLookOutcome> {
        match self {
            Self::Path(path) => Ok((path, None)),
            Self::Copy(copy) => Ok((copy.temp_file.clone(), Some(copy))),
            Self::Refused(outcome) => Err(outcome),
        }
    }
}

/// What the panel previews for `path` on `volume_id`, copying a file the OS can't open
/// (of at most `limit` bytes) out first. Blocking (a copy streams the entry): run it off the
/// IPC thread. `open` carries the pull's progress to the stall watch, and abandoning it
/// stops the pull at its next chunk, as the ticket's cancel does.
pub(crate) fn resolve_preview_target(
    path: &AppPath,
    volume_id: &str,
    limit: u64,
    open: &PendingOpen,
    ticket: &PullTicket,
) -> PreviewTarget {
    let pulled = crate::file_viewer::materialize::materialize_cancellable(path, volume_id, limit, open, &ticket.cancel);
    decide(path, volume_id, pulled, || paths_are_os_visible(volume_id))
}

/// [`resolve_preview_target`] copying into `dir`, for tests.
#[cfg(test)]
fn resolve_preview_target_in(
    path: &AppPath,
    volume_id: &str,
    dir: &std::path::Path,
    limit: u64,
    ticket: &PullTicket,
) -> PreviewTarget {
    let pulled = crate::file_viewer::materialize::materialize_cancellable_in(
        path,
        volume_id,
        dir,
        limit,
        &PendingOpen::new(),
        &ticket.cancel,
    );
    decide(path, volume_id, pulled, || paths_are_os_visible(volume_id))
}

fn decide(
    path: &AppPath,
    volume_id: &str,
    pulled: Result<Option<MaterializedFile>, ViewerError>,
    os_visible: impl FnOnce() -> bool,
) -> PreviewTarget {
    match pulled {
        Ok(Some(file)) => PreviewTarget::Copy(unkeyed_preview_temp(file)),
        // The panel opens the file where it is: the one crossing to its native form. An app
        // path with none (a scheme path on a volume assumed visible) has no file to show.
        Ok(None) if os_visible() => match path.to_native() {
            Ok(native) => PreviewTarget::Path(native),
            Err(_) => {
                log::debug!(
                    target: "quick_look",
                    "nothing to preview: no native file for {}",
                    cmdr_fs::log_private::LogPrivate::path(&*path.wire())
                );
                PreviewTarget::Refused(QuickLookOutcome::NotPreviewable)
            }
        },
        // The pull copies every file the OS can't open, so this is only a race: the
        // volume went from OS-visible to not between the pull's read and this one.
        Ok(None) => {
            log::debug!(
                target: "quick_look",
                "nothing to preview: volume {volume_id}'s paths aren't OS-visible (path={})",
                cmdr_fs::log_private::LogPrivate::path(&*path.wire())
            );
            PreviewTarget::Refused(QuickLookOutcome::NotPreviewable)
        }
        Err(ViewerError::TooLargeToPreview { size, cap }) => {
            PreviewTarget::Refused(QuickLookOutcome::TooLarge { size, limit: cap })
        }
        Err(ViewerError::Cancelled) => PreviewTarget::Refused(QuickLookOutcome::Superseded),
        // The stall watch gave up on this pull (`platform/macos/mod.rs` already answered
        // and logged it); no path in the log for a source that went quiet.
        Err(ViewerError::StoppedResponding) => PreviewTarget::Refused(QuickLookOutcome::NotPreviewable),
        Err(e) => {
            log::debug!(
                target: "quick_look",
                "couldn't copy {} out to preview: {e:?}",
                cmdr_fs::log_private::LogPrivate::path(&*path.wire())
            );
            PreviewTarget::Refused(QuickLookOutcome::NotPreviewable)
        }
    }
}

/// The folder the no-preview stand-ins live in, which nothing ever creates.
const NO_PREVIEW_DIR: &str = ".cmdr-quick-look-no-preview";

/// What the open panel shows for a row it can't preview (over the size limit, unreadable, a
/// stalled pull): a path with the row's name that never exists. `QLPreviewPanel` then shows
/// the name and the generic icon for its type, as Finder does for a file it can't preview,
/// instead of keeping the previous file on screen. (Verified on macOS 27.2.1 with a Swift
/// `QLPreviewPanel` harness, 2026-12-02: no crash, the panel stays open and key, and the next
/// real file previews. A nil `previewItemURL` spins forever instead, and zero items reads
/// "No items selected".) The name comes from the wire path, so a phone's or an archive's row
/// keeps its own.
pub(crate) fn no_preview_stand_in(path: &str) -> PathBuf {
    use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
    // A row's name is a name, not a path: it only ever names the stand-in's last component.
    let name = match AppPathBuf::from_wire(path) {
        Ok(app_path) => app_path.file_name().map(str::to_owned),
        Err(_) => None,
    }
    .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_owned());
    std::env::temp_dir().join(NO_PREVIEW_DIR).join(name)
}

/// Whether `volume_id`'s paths are OS-visible (local POSIX, OS-mounted shares, direct SMB
/// while its share is mounted): false for MTP and other protocol-only volumes, and for a
/// direct SMB share whose mount went away, none of which has an NSURL to preview.
///
/// ❌ Not `supports_local_fs_access()`: that asks whether CMDR reads through `std::fs`, and
/// direct SMB answers `false` while its `/Volumes/…` paths are exactly the NSURL the panel
/// needs. Keying on it made Quick Look a silent no-op on a direct-SMB pane.
fn paths_are_os_visible(volume_id: &str) -> bool {
    match crate::file_system::volume::manager::get_volume_manager().get(volume_id) {
        Some(volume) => volume.paths_are_os_visible(),
        None => {
            // Unknown volume id: assume yes so we don't silence working previews. The
            // frontend always sends a real id for entries it just listed.
            log::debug!(target: "quick_look", "volume {volume_id} not found; assuming local fs access");
            true
        }
    }
}

/// The latest Quick Look request: each new one stops the one before.
pub(crate) struct PullTickets {
    latest: AtomicU64,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

/// One request's claim on the panel: its place in line, and the flag the next request flips.
/// A clone holds the same place, so a request can keep one while its resolve takes the other.
#[derive(Debug, Clone)]
pub(crate) struct PullTicket {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl PullTickets {
    const fn new() -> Self {
        Self {
            latest: AtomicU64::new(0),
            cancel: Mutex::new(None),
        }
    }

    /// A ticket for a new request, stopping the previous request's pull.
    pub(crate) fn begin(&self) -> PullTicket {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut current = self.cancel.lock_ignore_poison();
        if let Some(previous) = current.replace(Arc::clone(&cancel)) {
            previous.store(true, Ordering::Relaxed);
        }
        let generation = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        PullTicket { generation, cancel }
    }

    /// Whether no request has started since `ticket`'s.
    pub(crate) fn is_current(&self, ticket: &PullTicket) -> bool {
        self.latest.load(Ordering::Relaxed) == ticket.generation
    }
}

/// The process-wide line, as the panel is process-wide.
pub(crate) static PULLS: PullTickets = PullTickets::new();

#[cfg(test)]
#[path = "preview_target_test.rs"]
mod tests;
