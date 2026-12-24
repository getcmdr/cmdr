//! What a host's change watch asks the engine once it heard something: a full
//! re-read of one listing ([`refresh`], or [`begin_read`] + [`refresh_from_entries`]
//! when the host reads the directory itself), or an incremental patch of the
//! children it re-stat'd ([`observe_children`]). The `Listings` methods are in
//! `engine/reread.rs`.
//!
//! [`refresh`]: super::Listings::refresh
//! [`begin_read`]: super::Listings::begin_read
//! [`refresh_from_entries`]: super::Listings::refresh_from_entries
//! [`observe_children`]: super::Listings::observe_children
//!
//! The OS half (debouncing, rebasing event paths, the stat, when to fall back to
//! a full re-read, telling the pane its directory is gone) stays with the host.
//!
//! **No full re-read lands after a newer one did.** Every full re-read (this
//! file's two, a `FullRefresh`, a respell, a backend's `Replaced`, dated by
//! [`Inner::begin_directory_read`]) takes a [`ReadGeneration`] when it STARTS
//! reading, and [`Inner::update_listing_entries`],
//! the one step that stores a re-read, drops it under the cache write lock when
//! the listing already published a newer one. Incremental patches take none and
//! bump none, since bumping would drop every re-read during a busy burst.
//! Instead a patch that lands while a re-read is in flight notes its name, and
//! the re-read's landing stats those names again (`patch_log.rs`). `DETAILS.md`
//! § "Read generations".

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{DirectoryRead, VolumeError, VolumeId};

use super::Inner;
use super::listing_id::ListingId;
use super::look_alike::RereadPace;
use super::patch_log::Recheck;
use super::pipeline::{OverlayRows, Prepared, ReadBy};
use super::read_generation::ReadGeneration;
use super::settle::Settled;
use super::sorting::{TagReads, sort_entries};
use super::tag_rows::carry_tags;
use crate::rt::time;

/// How long a re-read for a look-alike waits after each failure before the next try.
const LOOK_ALIKE_RETRIES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::ZERO];

/// Whether a re-read's failure says the folder itself isn't there any more: deleted
/// (`NotFound`), or a file now where the folder was (`ENOTDIR`, typed or by errno).
fn is_gone(error: &VolumeError) -> bool {
    matches!(error, VolumeError::NotFound(_) | VolumeError::NotADirectory(_))
        || error.os_class() == Some(cmdr_fs::os_error::OsErrorClass::NotADirectory)
}

/// How a full re-read of one listing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// The re-read replaced the listing's entries.
    Landed,
    /// A re-read that started later already published, so this one's older
    /// answer was dropped.
    Superseded,
    /// The directory itself is gone (`NotFound`, or a file where it was). The host tells the pane and
    /// stops whatever watches it. Carries the listing's path.
    DirectoryGone(AppPathBuf),
    /// Nothing serves the listing's volume id any more. The host may read the
    /// directory itself: [`begin_read`](super::Listings::begin_read), then
    /// [`refresh_from_entries`](super::Listings::refresh_from_entries).
    NoVolume,
    /// The listing isn't open (any more).
    ListingGone,
    /// The re-read failed and the listing keeps what it had: silently on
    /// `PermissionDenied`, with a warning for anything else.
    Skipped,
}

/// A re-read the host does itself, begun before it reads: what to read, and
/// which listing the entries are for. Not `Clone`: one read, one hand-over.
#[derive(Debug)]
pub struct ReadTicket {
    id: ListingId,
    volume_id: VolumeId,
    path: AppPathBuf,
    read: ReadInFlight,
}

/// A read of some listings in flight, from [`Inner::start_read`] until dropped:
/// a full re-read, or the check after one (`settle.rs`). While any is in flight
/// for a listing, its patches get noted (`patch_log.rs`); when the last one
/// ends, however it ends, the listing forgets them. ❗ Never drop one under the
/// cache lock: ending takes it.
#[derive(Debug)]
pub(crate) struct ReadInFlight {
    engine: Weak<Inner>,
    listing_ids: Vec<ListingId>,
    generation: ReadGeneration,
}

impl ReadInFlight {
    /// When this read started.
    pub(crate) fn generation(&self) -> ReadGeneration {
        self.generation
    }

    /// When this read started for `listing_id`, if it was in flight there:
    /// a listing opened after the read began isn't covered by it.
    pub(crate) fn generation_for(&self, listing_id: &ListingId) -> Option<ReadGeneration> {
        self.listing_ids
            .iter()
            .any(|id| id == listing_id)
            .then_some(self.generation)
    }
}

impl Drop for ReadInFlight {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.upgrade() {
            engine.end_read(&self.listing_ids);
        }
    }
}

impl ReadTicket {
    /// The directory to read, in the listing's spelling.
    pub fn path(&self) -> &AppPath {
        &self.path
    }
}

impl Inner {
    /// The generation for a full re-read starting NOW. ❗ Take it immediately
    /// before the read, after any turn or volume lookup it waits on: one taken
    /// while queued would lose to a read that started later.
    pub(crate) fn next_read_generation(&self) -> ReadGeneration {
        ReadGeneration::of_count(self.read_generations.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// [`Self::next_read_generation`] for a read of `listing_ids`, marking each
    /// as having one in flight until the answer drops, so the patches that land
    /// meanwhile get noted for its landing (`patch_log.rs`). Under the cache
    /// write lock, the lock every patch stamps under, so a patch is either
    /// before this read or noted.
    pub(crate) fn start_read<'a>(
        self: &Arc<Self>,
        listing_ids: impl IntoIterator<Item = &'a ListingId>,
    ) -> ReadInFlight {
        let mut cache = self.write_cache();
        let generation = self.next_read_generation();
        let mut started = Vec::new();
        for listing_id in listing_ids {
            if let Some((listing, _)) = cache.get_mut(listing_id) {
                listing.reads_in_flight += 1;
                started.push(listing_id.clone());
            }
        }
        ReadInFlight {
            engine: Arc::downgrade(self),
            listing_ids: started,
            generation,
        }
    }

    /// Ends a read [`Self::start_read`] started, landed or not. A listing with
    /// no read left in flight forgets its patches: nothing can undo them now.
    fn end_read(&self, listing_ids: &[ListingId]) {
        let mut cache = self.write_cache();
        for listing_id in listing_ids {
            if let Some((listing, _)) = cache.get_mut(listing_id) {
                listing.reads_in_flight = listing.reads_in_flight.saturating_sub(1);
                if listing.reads_in_flight == 0 {
                    listing.patch_log.clear();
                }
            }
        }
    }

    /// The last generation handed out, which stamps a patch. Read it under the
    /// cache write lock, where [`Self::start_read`] hands one out.
    pub(crate) fn read_generation_now(&self) -> ReadGeneration {
        ReadGeneration::of_count(self.read_generations.load(Ordering::SeqCst))
    }

    pub(crate) async fn refresh(self: &Arc<Self>, id: &ListingId) -> RefreshOutcome {
        let Some((volume_id, path)) = self.get_listing_volume_id_and_path(id) else {
            return RefreshOutcome::ListingGone;
        };

        // Resolve (not plain `get`) so a `.zip`-crossing listing re-reads through the
        // same ArchiveVolume the listing used, re-registering it if the LRU evicted it.
        let resolved = self.volumes.resolve(&volume_id, &path).await;
        let is_routed = resolved.is_routed();
        let Some(volume) = resolved.volume else {
            return RefreshOutcome::NoVolume;
        };

        let read = self.start_read([id]);
        // A re-read comes because someone thinks the cache is stale, so it asks the
        // volume's refresh listing, which reads past a lag the plain one tolerates
        // (`Volume::list_directory_for_refresh`).
        let entries = match volume.list_directory_for_refresh(&path).await {
            Ok(entries) => entries,
            // A path that runs through a FILE now (a folder replaced by a file, an
            // archive whose extension the person took off the list) is as gone as a
            // deleted one: the pane lands on the nearest folder that's there.
            Err(e) if is_gone(&e) => return RefreshOutcome::DirectoryGone(path),
            Err(VolumeError::PermissionDenied { .. }) => return RefreshOutcome::Skipped,
            Err(e) => {
                log::warn!("Watcher: Failed to re-read directory: {}", LogError(&e));
                return RefreshOutcome::Skipped;
            }
        };

        // `list_directory` answers with the real directory alone, so without the
        // overlays a ⌘R (or the top-up every copy, move, and delete fires when it
        // settles) would empty a repo's six portal rows out of an open `.git/` pane.
        let read_by = ReadBy::Volume {
            volume: &volume,
            routed: is_routed,
        };
        let prepared = self.prepare(read_by, &volume_id, &path, entries).await;
        let (outcome, recheck) = self.update_listing_entries(id, prepared, read.generation());
        // Awaited, so a ⌘R or E2E's watcher flush returns with the patches settled.
        self.settle_patches(id, recheck).await;
        outcome
    }

    /// A backend's own re-read of `parent_path` on `volume_id`, begun before it
    /// reads: a read in flight on every listing showing the directory now, for
    /// the `Replaced` it hands back to land with (`caching.rs`).
    pub(crate) fn begin_directory_read(self: &Arc<Self>, volume_id: &VolumeId, parent_path: &AppPath) -> DirectoryRead {
        let listings = self.find_listings_for_path_on_volume(Some(volume_id), parent_path);
        DirectoryRead::new(self.start_read(&listings))
    }

    pub(crate) fn begin_read(self: &Arc<Self>, id: &ListingId) -> Option<ReadTicket> {
        let (volume_id, path) = self.get_listing_volume_id_and_path(id)?;
        Some(ReadTicket {
            id: id.clone(),
            volume_id,
            path,
            // Taken here, before the host reads, so it dates the read rather
            // than the hand-over.
            read: self.start_read([id]),
        })
    }

    pub(crate) async fn refresh_from_entries(
        self: &Arc<Self>,
        ticket: ReadTicket,
        entries: Vec<FileEntry>,
    ) -> RefreshOutcome {
        let ReadTicket {
            id,
            volume_id,
            path,
            read,
        } = ticket;
        let prepared = self.prepare(ReadBy::StdFs, &volume_id, &path, entries).await;
        let (outcome, recheck) = self.update_listing_entries(&id, prepared, read.generation());
        match self.settle_patches(&id, recheck).await {
            Settled::Done => outcome,
            // Too much changed to check one by one, and nothing serves the
            // volume to re-read through: the host reads again.
            Settled::NeedsHostRead => RefreshOutcome::NoVolume,
        }
    }

    /// Replaces a listing's entries with a re-read's (`pipeline.rs`), re-sorted
    /// the listing's way, and publishes what changed: THE step every full
    /// re-read lands through. Drops the re-read when the listing already
    /// published one that started later than `generation`. Answers what the
    /// landing owes the patches that landed while it read, for the caller to
    /// hand to [`Self::settle_patches`] once no lock is held.
    ///
    /// A volume re-read also refreshes the dates the listing's volume records,
    /// BEFORE the sort, so a backend swap that gains or loses a date re-sorts
    /// into the new effective column here, and the batch says so.
    ///
    /// The re-read's rows carry no Finder tags: they keep the ones the listing knew, BEFORE
    /// the sort, and while tags are wanted they're read again (`tag_rows.rs`).
    pub(crate) fn update_listing_entries(
        self: &Arc<Self>,
        listing_id: &ListingId,
        prepared: Prepared,
        generation: ReadGeneration,
    ) -> (RefreshOutcome, Recheck) {
        let indexed = prepared.indexed();
        let (entries, overlay_rows, facts) = prepared.into_parts();
        // Both resolved before the lock: each asks the host.
        let visibility = self.scratch_visibility();
        let collator = self.collator();
        let mut cache = self.write_cache();
        let Some((listing, publish)) = cache.get_mut(listing_id) else {
            return (RefreshOutcome::ListingGone, Recheck::Nothing);
        };
        if listing.published_generation > generation {
            log::debug!(
                target: "listing",
                "listing {listing_id}: dropping a re-read that a newer one already superseded"
            );
            return (RefreshOutcome::Superseded, Recheck::Nothing);
        }
        listing.published_generation = generation;
        let recheck = listing.patch_log.landing(generation);
        listing.reconcile_scratch(listing_id, visibility, &publish);
        listing.touch();
        let effective_moved = listing.set_listed_facts(facts);
        let mut entries = entries;
        if listing.tag_reads() == TagReads::Readable {
            carry_tags(listing.entries(), &mut entries);
        }
        listing.queue_reread_tags(&entries);
        sort_entries(&collator, &mut entries, listing.effective());
        let changes = listing.replace_entries(entries, visibility);
        if let OverlayRows::Recounted(count) = overlay_rows {
            listing.set_overlay_rows(count);
        }
        listing.publish_changes_and_sort(&publish, listing_id, changes, effective_moved);
        drop(cache);
        self.read_queued_tags(listing_id);

        // The pipeline enriched these rows before the read landed; an index event
        // that came in between asked about the rows this replaced, and its answer is
        // now dropped as stale (`index_sizes.rs`). So ask again for the rows that
        // landed, with no lock held, and publish the sizes that moved since: the
        // diff above carried the pipeline's. A routed volume's rows have no index
        // to ask.
        if indexed {
            self.enrich_index_sizes(listing_id);
        }
        (RefreshOutcome::Landed, recheck)
    }

    pub(crate) fn observe_children(self: &Arc<Self>, id: &ListingId, children: Vec<(PathBuf, Option<FileEntry>)>) {
        let listing_id = id;
        let Some((volume_id, _)) = self.get_listing_volume_id_and_path(listing_id) else {
            return;
        };

        let mut adds: Vec<FileEntry> = Vec::new();
        let mut removes: Vec<PathBuf> = Vec::new();
        let mut modifies: Vec<FileEntry> = Vec::new();
        let read_in_flight = self.listing_tracks_patches(listing_id);
        for (path, stat) in children {
            let row_text = crate::mutate::row_text_of(&path);
            let in_cache = self.has_entry(listing_id, &row_text);
            match (in_cache, stat) {
                (true, Some(entry)) => modifies.push(entry),
                (true, None) => removes.push(path),
                // Gone from disk and not in the listing: nothing to do, unless a
                // read in flight may have seen the child. Then it goes through
                // the remove, which moves no row but notes the name for that
                // read's landing. Or a row holds it under another Unicode spelling.
                (false, None) if read_in_flight || self.has_look_alike(listing_id, &row_text) => removes.push(path),
                (false, None) => {}
                (false, Some(entry)) => adds.push(entry),
            }
        }
        if adds.is_empty() && removes.is_empty() && modifies.is_empty() {
            return;
        }

        // ONE enrich for the batch, since a seam is called per mutation, never per
        // entry. Every entry is a direct child of the listing's directory, so the
        // batch resolves one parent.
        let added = adds.len();
        let mut batch: Vec<FileEntry> = adds.into_iter().chain(modifies).collect();
        if !batch.is_empty() {
            self.index.enrich(&volume_id, &mut batch);
        }
        let modifies = batch.split_off(added);
        let adds = batch;

        // Removes first (their rows are the OLD pane's), then adds, then modifies.
        // `remove_entries_by_paths` resolves every entry against the pre-removal
        // listing and drops them highest-index-first, so no removal shifts the next
        // one's entry. Every patch lands in the cache; only the ones the pane shows
        // on some side become a change (`DiffChange::for_pane`), so a dotfile write
        // in `~` with hidden files off emits nothing.
        let _ = self.remove_entries_by_paths(listing_id, &removes);
        for entry in adds {
            let _ = self.insert_entry_sorted(listing_id, entry);
        }
        for mut entry in modifies {
            // A re-stat reads no xattr, so a bare modify would blank the file's
            // Finder tag dots.
            self.carry_forward_deferred(listing_id, &mut entry);
            let _ = self.update_entry_sorted(listing_id, entry);
        }
    }

    /// Reads `listing_id`'s folder again soon, because a change named a file that looks like a
    /// row's in another Unicode spelling and only the folder can say whether they're one
    /// (`look_alike.rs`). Until it lands, the pane shows what it showed: no row merged and none
    /// doubled. A read that fails is tried again a few times, since the change it stands for
    /// isn't in the listing yet.
    pub(crate) fn reread_for_look_alike(self: &Arc<Self>, listing_id: &ListingId) {
        let claimed = {
            let mut cache = self.write_cache();
            cache
                .get_mut(listing_id)
                .and_then(|(listing, _)| listing.look_alike_pace.claim(time::now()))
        };
        let Some(wait) = claimed else {
            return;
        };
        // A strong handle: the re-read ends.
        let (engine, id) = (Arc::clone(self), listing_id.clone());
        self.runtime.spawn(async move {
            let mut wait = Some(wait);
            while let Some(rest) = wait {
                time::sleep(rest).await;
                engine.pace_look_alikes(&id, |pace| pace.start());
                let started = time::now();
                for retry_in in LOOK_ALIKE_RETRIES {
                    if engine.refresh(&id).await != RefreshOutcome::Skipped {
                        break;
                    }
                    time::sleep(retry_in).await;
                }
                // `None` too once the listing is closed, which ends this.
                let ended = time::now();
                wait = engine
                    .pace_look_alikes(&id, |pace| pace.finish(ended, ended - started))
                    .flatten();
            }
        });
    }

    fn pace_look_alikes<T>(&self, id: &ListingId, change: impl FnOnce(&mut RereadPace) -> T) -> Option<T> {
        let mut cache = self.write_cache();
        let (listing, _) = cache.get_mut(id)?;
        Some(change(&mut listing.look_alike_pace))
    }

    /// Whether a read of `listing_id` is in flight, so its patches get noted.
    fn listing_tracks_patches(&self, listing_id: &ListingId) -> bool {
        let cache = self.cache.read_ignore_poison();
        cache.get(listing_id).is_some_and(|listing| listing.tracks_patches())
    }
}
