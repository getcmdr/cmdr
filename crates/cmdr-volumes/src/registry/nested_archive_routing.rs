//! Nested-archive routing for the [`VolumeManager`] (getcmdr/cmdr#1549): an
//! archive inside the one a route already landed on reads THROUGH the archive
//! around it, as [`RoutedKind::NestedArchive`], up to [`MAX_ARCHIVE_NESTING`]
//! levels. The first archive level (on a drive, in a snapshot, a self-extracting
//! `.exe`) and the shared `register_archive` + LRU live in `archive_routing.rs`;
//! `routing.rs` chains this after them. One more inherent `impl VolumeManager`
//! block, so every method stays at `VolumeManager::…`.

use super::VolumeManager;
use super::archive_routing::{ArchiveFile, archive_below};
use super::routing::ArchiveRoot;
use cmdr_archive::{ArchiveConfirmer, ArchiveFormat};
use cmdr_fs::app_path::{AppName, AppPath, PathArithmetic};
use cmdr_fs::archive_format::{MAX_ARCHIVE_NESTING, NameVerdict};
use cmdr_fs::volume::{ResolvedVolume, RoutedKind, Volume, VolumeId, VolumeRoute, routed_volume_id};
use std::sync::Arc;

impl VolumeManager {
    /// The archives nested inside the one `routed` serves (getcmdr/cmdr#1549):
    /// each archive-named FILE below the current archive's root routes as
    /// [`RoutedKind::NestedArchive`], reading through the archive around it, up
    /// to [`MAX_ARCHIVE_NESTING`] levels, the outermost included. Answers the
    /// innermost one, or `routed` itself when nothing below it routes.
    ///
    /// An inner archive's own path stays a FILE in the archive around it unless
    /// a listing is entering it (`archive_root`), the way an archive inside a
    /// snapshot does: copy, view, and drag act on the file.
    ///
    /// The confirm of a built-in name is a stat through the archive around it (a
    /// cached index lookup): sniffing an entry means decoding the start of it, so the
    /// unpack is the magic check, and a mislabeled one lists as unreadable. A name the
    /// person ADDED has no format to unpack as, so its first bytes are decoded from the
    /// entry's stream ([`nested_archive_format`](Self::nested_archive_format)).
    /// Past the cap the deepest routed archive answers, and listing into the next
    /// one answers `VolumeError::NestedArchive`.
    pub(super) async fn resolve_nested_archives(
        &self,
        volume_id: &str,
        routed: ResolvedVolume,
        path: &AppPath,
        archive_root: ArchiveRoot,
    ) -> ResolvedVolume {
        let mut routed = routed;
        let confirmer = self.archive_confirmer();
        for _level in 1..MAX_ARCHIVE_NESTING {
            let Some(around) = routed.volume.clone() else {
                break;
            };
            let Some((zip_path, inner)) = archive_below(confirmer.table(), around.root(), path) else {
                break;
            };
            if inner.is_empty() && archive_root == ArchiveRoot::File {
                break;
            }
            // A folder named like an archive, a locked outer archive, no such entry,
            // or an added name whose bytes say no format: the archive around it
            // answers for the path.
            let Some(format) = self.nested_archive_format(&confirmer, around.as_ref(), &zip_path).await else {
                break;
            };
            let archive_id = nested_archive_volume_id(&around, &zip_path);
            match self.register_archive(
                archive_id,
                volume_id,
                around,
                ArchiveFile::plain(zip_path, format),
                path,
                RoutedKind::NestedArchive,
            ) {
                Some(next) => routed = next,
                None => break,
            }
        }
        routed
    }

    /// Whether `path`, inside the confirmed archive `zip`, is served by an
    /// archive nested in it. A lexical gate first, so a plain in-archive path
    /// resolves nothing more.
    pub(super) async fn reaches_a_nested_archive(
        &self,
        volume_id: &str,
        zip: &AppPath,
        path: &AppPath,
        archive_root: ArchiveRoot,
    ) -> bool {
        if archive_below(&self.archive_extensions_now(), zip, path).is_none() {
            return false;
        }
        let resolved = match archive_root {
            ArchiveRoot::File => self.resolve(volume_id, path).await,
            ArchiveRoot::Folder => self.resolve_to_list(volume_id, path).await,
        };
        resolved.routed == Some(RoutedKind::NestedArchive)
    }

    /// The format of the archive-named entry `zip_path` inside the archive `around`, or
    /// `None` when it's no file there. A built-in name's format is its name's, on a stat
    /// alone (the unpack is its magic check). A name the person ADDED has none by name,
    /// so its first bytes, read from the start of the entry's stream, decide
    /// (`cmdr_archive::confirm_remote_archive_boundary`); nothing found leaves it a file.
    async fn nested_archive_format(
        &self,
        confirmer: &ArchiveConfirmer,
        around: &dyn Volume,
        zip_path: &AppPath,
    ) -> Option<ArchiveFormat> {
        let name = zip_path.file_name().and_then(AppName::native_text)?;
        match confirmer.table().verdict(&name)? {
            NameVerdict::Known(format) => around
                .get_metadata(zip_path)
                .await
                .is_ok_and(|entry| !entry.is_directory)
                .then_some(format),
            NameVerdict::Added(_) => {
                let runtime = self.sources.volume_host().runtime();
                confirmer.confirm_remote(around, zip_path, &runtime).await
            }
        }
    }
}

/// The registry id for an archive inside another archive: its path hashed with
/// the archive AROUND it, by identity, the way `archive_routing.rs`'s `archive_in_snapshot_volume_id`
/// keys on its view. An outer archive re-minted after an LRU eviction is a new
/// volume, and an inner one keyed by path alone would keep reading through the
/// evicted one. The address can't be reused while this archive lives, since it
/// holds the one around it.
fn nested_archive_volume_id(around: &Arc<dyn Volume>, zip_path: &AppPath) -> VolumeId {
    let around = std::ptr::addr_of!(**around).cast::<()>();
    routed_volume_id(VolumeRoute::NestedArchive, &(around, zip_path))
}

#[cfg(test)]
#[path = "nested_archive_routing_tests.rs"]
mod nested_archive_routing_tests;
