//! The listing engine as a backend's [`ListingHost`], for the demo, whose panes ARE
//! the engine and nothing else. A backend patches a pane
//! after its own write through it, and the copy engine's fresh-listing oracle
//! asks it.
//!
//! ❗ The desktop does NOT use this: its `listing_host::backends::AppListings`
//! sends every change through a composer (the drive index, the cloud badges,
//! then the panes) and answers local watch coverage from FSEvents, neither of
//! which this engine knows about.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::rt::{Runtime, time};
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{DirectoryChange, DirectoryRead, SupportedDates, VolumeId};

use cmdr_listing::{DirectorySortMode, EffectiveSort, Listings, SortColumn, SortOrder, TagReads, sort_entries};

use crate::events::EventSink;
use crate::folder_sizes::FolderSizes;

/// The listing engine as the [`ListingHost`] a backend reports its writes to.
/// Late-bound: the volume needs its listing host before the engine that lists it
/// exists, so the demo builds this first and [`attach`](Self::attach)es the engine
/// once it does. Before that (and on a host that never attaches one) every
/// question answers "no pane", every change goes nowhere.
#[derive(Default)]
pub struct BackendListings {
    listings: OnceLock<Listings>,
    sizes: OnceLock<SizesFeed>,
}

/// Where the folder-size news goes: the fold, the page, and the runtime its
/// coalesced publish runs on.
struct SizesFeed {
    sizes: Arc<FolderSizes>,
    sink: Arc<dyn EventSink>,
    runtime: Runtime,
}

/// How long the panes' folder-size news gathers before it goes out: the write
/// engine's progress cadence, so a long delete moves the `..` row and the status
/// bar as often as its progress bar, in one event per pane each time. One event
/// per change sent a 1,200-file delete's whole burst through the frontend's
/// handler back to back (#956). The app's worker waits 2 s for the same reason
/// (`listing_index_sizes/schedule.rs`); a fold is never behind, so this can be short.
const SIZES_GATHER: Duration = Duration::from_millis(50);

impl BackendListings {
    /// Starts answering for `listings`. A second call is ignored: one engine per page.
    pub fn attach(&self, listings: &Listings) {
        let _ = self.listings.set(listings.clone());
    }

    /// Feeds every change to `sizes` ahead of the panes, and tells every pane
    /// at or above it what moved, through `sink`, gathered on `runtime` for
    /// [`SIZES_GATHER`]. A second call is ignored.
    pub fn attach_sizes(&self, sizes: Arc<FolderSizes>, sink: Arc<dyn EventSink>, runtime: Runtime) {
        let _ = self.sizes.set(SizesFeed { sizes, sink, runtime });
    }
}

impl ListingHost for BackendListings {
    fn begin_directory_read(&self, volume_id: &VolumeId, parent_path: &AppPath) -> DirectoryRead {
        match self.listings.get() {
            Some(listings) => listings.begin_directory_read(volume_id.as_str(), parent_path),
            None => DirectoryRead::undated(),
        }
    }

    fn directory_changed(&self, volume_id: &VolumeId, parent_path: &AppPath, change: DirectoryChange) {
        let feed = self.sizes.get();
        if let Some(feed) = feed {
            feed.sizes.changed(parent_path, &change);
        }
        let Some(listings) = self.listings.get() else {
            return;
        };
        listings.directory_changed(volume_id.as_str(), parent_path, change);
        let Some(feed) = feed else {
            return;
        };
        if feed.sizes.note_moved(parent_path) {
            let (sizes, sink, listings) = (Arc::clone(&feed.sizes), Arc::clone(&feed.sink), listings.clone());
            let volume_id = volume_id.to_string();
            drop(feed.runtime.spawn(async move {
                // allowed-test-sleep: the gather window is product behavior, not a test wait.
                time::sleep(SIZES_GATHER).await;
                sizes.publish_moved(&listings, sink.as_ref(), &volume_id);
            }));
        }
    }

    fn authoritative_listing(&self, volume_id: &VolumeId, path: &AppPath) -> Option<Vec<FileEntry>> {
        self.listings.get()?.authoritative_listing(volume_id.as_str(), path)
    }

    fn volumes_with_open_listings(&self, volume_id_prefix: &str) -> Vec<VolumeId> {
        self.listings
            .get()
            .map(|l| l.volume_ids_with_listings(volume_id_prefix))
            .unwrap_or_default()
            .into_iter()
            .map(VolumeId::from_wire)
            .collect()
    }

    fn open_listing_paths(&self, volume_id: &VolumeId) -> Vec<AppPathBuf> {
        self.listings
            .get()
            .map(|l| l.open_listing_paths(volume_id.as_str()))
            .unwrap_or_default()
    }

    fn refresh_archive_listings<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        archive_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if let Some(listings) = self.listings.get() {
                listings
                    .refresh_archive_listings(volume_id.as_str(), archive_path)
                    .await;
            }
        })
    }

    fn sort_listing(&self, entries: &mut [FileEntry]) {
        let Some(listings) = self.listings.get() else {
            return;
        };
        sort_entries(
            &listings.collator(),
            entries,
            // A name sort reads no date, so no volume's dates change it.
            EffectiveSort::resolve(
                SortColumn::Name,
                SortOrder::Ascending,
                DirectorySortMode::LikeFiles,
                SupportedDates::NONE,
                TagReads::Unreadable,
            ),
        );
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "backend_listings_test.rs"]
mod tests;
