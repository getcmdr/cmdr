//! The backend's refusal to write through a route that has no write of its own.
//!
//! A path inside a `.zip` or inside a repo's virtual `.git/<category>/` trees is
//! served by a read-only routed volume (`OperationVolumes::resolve`). The entry
//! points that act on the drive itself (bulk rename, rename-as-move, the numbered
//! create, and the `.git` half of the instant rename and create) would otherwise
//! hand such a path straight to the parent volume, which writes a real entry
//! inside the repository's `.git` folder or treats an archive path as a plain
//! folder. The frontend refuses these in a routed pane; this holds the line for
//! every other caller (Ask Cmdr, MCP).
//!
//! The app routes a category folder ITSELF too (`cmdr_git::portal_route`), so a
//! `.git/` listing's `worktrees` row, whose path is git's real folder, can't be
//! renamed out from under every linked worktree (#529). The app-side cells in
//! `operations_host/portal_rename_tests.rs` pin that; `FakeVolumes` routes only
//! strictly under its prefix.

use std::borrow::Borrow;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::volume::{ResolvedVolume, RoutedKind, Volume, VolumeError};

use super::host::EngineHost;
use super::mutation_error::MutationError;
use super::transfer::volume::failed_path_text;
use super::types::{ReadOnlySide, WriteOperationError};

/// Why a write at a path can't go to the drive: a route serves it, or may.
pub(crate) struct RoutedAway {
    /// The route's read-only volume, or the drive's own when the route couldn't decide.
    volume: Arc<dyn Volume>,
    path: AppPathBuf,
    /// An archive route that couldn't decide: its question went unanswered. The drive isn't
    /// read-only then, ❌ never say so; the connection is why, and asking again is what helps.
    archive_unanswered: bool,
}

impl RoutedAway {
    /// What `resolved` says of a write at `path`: `None` when the drive itself serves it.
    pub(crate) fn of(resolved: ResolvedVolume, path: &AppPath) -> Option<Self> {
        if resolved.routed.is_none() && resolved.unconfirmed.is_none() {
            return None;
        }
        Some(Self {
            volume: resolved.volume?,
            path: path.to_owned(),
            archive_unanswered: resolved.unconfirmed.is_some_and(RoutedKind::is_archive),
        })
    }

    /// The transfer-shaped refusal: the routed volume, named for the side that
    /// touched it, as the copy and move routes word a `.git` refusal.
    pub(crate) fn transfer_refusal(&self, side: ReadOnlySide) -> WriteOperationError {
        if self.archive_unanswered {
            return unanswered_archive(&self.path);
        }
        WriteOperationError::ReadOnlyDevice {
            path: failed_path_text(self.volume.root()),
            device_name: Some(self.volume.name().to_string()),
            side,
        }
    }

    /// The instant-op refusal.
    pub(crate) fn mutation_refusal(&self) -> MutationError {
        let path = failed_path_text(&self.path);
        let error = if self.archive_unanswered {
            VolumeError::ConnectionTimeout(ErrorDetail::at_path("No answer about what is at ", path))
        } else {
            VolumeError::ReadOnly(path)
        };
        MutationError::Volume { error }
    }
}

/// The refusal for a write at `path`, in what may be an archive nobody could confirm.
pub(crate) fn unanswered_archive(path: &AppPath) -> WriteOperationError {
    WriteOperationError::ConnectionInterrupted {
        path: failed_path_text(path),
    }
}

/// What keeps a write at `path` on `volume_id` off the drive, or `None` when the drive itself
/// serves it. The `.zip` file itself is a plain file on its drive and answers `None`.
///
/// ❗ Fails CLOSED: when a route couldn't decide whether it serves `path` (a
/// restic repo folder whose listing failed or outran its deadline, an archive
/// whose server didn't answer), the caller refuses the write rather than put a
/// real entry into what may be a read-only view.
pub(crate) async fn route_serving(host: &EngineHost, volume_id: &str, path: &AppPath) -> Option<RoutedAway> {
    let volumes = host.volumes();
    // Pure string gate, so an ordinary path pays nothing.
    if !volumes.routes_over_its_parent(path) {
        return None;
    }
    RoutedAway::of(volumes.resolve(volume_id, path).await, path)
}

/// The first of `paths` a route serves, as [`route_serving`] answers it.
///
/// A slice, ❌ not a lazy iterator: a closure held across the await makes the
/// future not general enough for a Tauri command to hold.
pub(crate) async fn first_routed<P: Borrow<AppPath> + Sync>(
    host: &EngineHost,
    volume_id: &str,
    paths: &[P],
) -> Option<RoutedAway> {
    for path in paths {
        if let Some(found) = route_serving(host, volume_id, path.borrow()).await {
            return Some(found);
        }
    }
    None
}
