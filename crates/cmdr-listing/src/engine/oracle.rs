//! Lookups: which listings show what, and what a listing holds.

use cmdr_fs::volume::VolumeId;
use std::collections::BTreeSet;

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use crate::ListingLookupError;
use crate::ListingSummary;
use crate::listing_id::ListingId;

use super::Listings;

impl Listings {
    /// The entries of a fresh, watched, undecorated listing of `path` on
    /// `volume_id`, or `None` when no listing can vouch for the directory as it
    /// is on disk now. A write operation's scan reads this instead of the disk.
    pub fn authoritative_listing(&self, volume_id: &VolumeId, path: &AppPath) -> Option<Vec<FileEntry>> {
        self.inner.try_get_authoritative_listing(volume_id, path)
    }

    /// The newest pane listing's entries for `path` on `volume_id`, watched or
    /// not. No filesystem call.
    pub fn cached_entries(&self, volume_id: &VolumeId, path: &AppPath) -> Option<Vec<FileEntry>> {
        self.inner.get_cached_listing(volume_id, path)
    }

    /// The listings showing `path` on `volume_id`, matched in that volume's
    /// spelling.
    pub fn listings_for_path_on_volume(&self, volume_id: &VolumeId, path: &AppPath) -> Vec<ListingId> {
        ids(self.inner.find_listings_for_path_on_volume(Some(volume_id), path))
    }

    /// The listings showing `path`, compared verbatim across EVERY volume, so a
    /// remote pane showing the same path string matches too. Only for a local
    /// caller that doesn't know its own volume id.
    pub fn listings_for_local_path(&self, path: &AppPath) -> Vec<ListingId> {
        ids(self.inner.find_listings_for_path_on_volume(None, path))
    }

    /// The volume id and directory `id` lists.
    pub fn location(&self, id: &ListingId) -> Option<(VolumeId, AppPathBuf)> {
        self.inner.get_listing_volume_id_and_path(id.as_str())
    }

    /// Whether the engine holds `id`.
    pub fn contains(&self, id: &ListingId) -> bool {
        self.inner.contains(id.as_str())
    }

    /// The distinct volume ids under `prefix` that some listing shows.
    pub fn volume_ids_with_listings(&self, prefix: &str) -> Vec<VolumeId> {
        self.inner.volume_ids_with_listings(prefix)
    }

    /// The distinct directories some listing on `volume_id` shows, each once,
    /// in the volume's own spelling.
    pub fn open_listing_paths(&self, volume_id: &VolumeId) -> Vec<AppPathBuf> {
        self.inner.listing_paths_on_volume(volume_id)
    }

    /// Owned copies of `id`'s folder rows (non-symlink directories) named in
    /// `names`, in listing order: the rows the index holds sizes for. Doesn't
    /// count as the pane using the listing.
    pub fn folder_entries_named(
        &self,
        id: &ListingId,
        names: &BTreeSet<String>,
    ) -> Result<Vec<FileEntry>, ListingLookupError> {
        let cache = self.inner.cache.read_ignore_poison();
        let listing = cache
            .get(id.as_str())
            .ok_or_else(|| ListingLookupError::gone(id.as_str()))?;
        Ok(listing
            .entries()
            .iter()
            .filter(|entry| entry.is_directory && !entry.is_symlink && names.contains(&*entry.listed_name()))
            .cloned()
            .collect())
    }

    /// One line per open listing, youngest first.
    pub fn summaries(&self) -> Vec<ListingSummary> {
        self.inner.snapshot_listings()
    }
}

/// A lookup's matches as typed ids.
fn ids(found: Vec<String>) -> Vec<ListingId> {
    found.into_iter().map(ListingId::new).collect()
}
