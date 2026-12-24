//! Reading a deferred fact (Finder tags today) for every row of a listing, in one
//! background pass, and holding a Tags sort until the pass settles.
//!
//! The pane says what it wants ([`ListingWants`]); the engine sweeps only then. The
//! sweep reads the listing's paths in chunks through the host's `TagReader`, applies
//! each chunk as it lands, and ends with `TagsState::Settled`. A pane sorted by Tags
//! holds its rows back until then, on a first load (`streaming.rs`) and on a re-sort
//! ([`Inner::hold_for_tags`]); both read through [`read_tags_in_chunks`], the ONE chunk
//! loop, with a different sink each. Why and how: `DETAILS.md` § "Finder tags".

use std::sync::Arc;

use cmdr_fs::entry::TagRef;
use cmdr_fs::volume::{ListingPhase, ListingProgress, VolumeId};
use cmdr_sort::SortColumn;
use serde::{Deserialize, Serialize};

use crate::host::TagReader;
use crate::listing_id::ListingId;
use crate::sorting::TagReads;
use crate::tag_row_queue::TagRowQueue;
use crate::{Inner, ListingLookupError};

/// The cache under its read lock.
type CacheRead<'a> =
    std::sync::RwLockReadGuard<'a, std::collections::HashMap<ListingId, crate::cached_listing::CachedListing>>;

/// Paths per tag read: one chunk is one read permit on the host's side.
pub(crate) const TAG_CHUNK: usize = 500;

/// What a pane wants a listing to read for its rows beyond the bulk listing. A struct
/// so a later deferred fact joins it without a new command.
// DEFAULT-OK: wanting nothing is the honest state of a pane that hasn't said otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListingWants {
    /// The pane shows tags (the Tags column, Name's dots) or sorts by them.
    pub tags: bool,
}

/// Where a listing's tags stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagsState {
    /// Nobody wants them, so nothing was read (or a sweep was called off).
    NotWanted,
    /// A sweep is reading them: `done` of `total` rows.
    Sweeping { done: usize, total: usize },
    /// Every row's tags are read; the watcher keeps them fresh.
    Settled,
}

/// A listing's tag sweep: what the pane wants, where the read stands, and who waits.
pub(crate) struct TagSweepState {
    wants: ListingWants,
    pub(crate) state: TagsState,
    /// The sweep allowed to write: a new one (or a call-off) bumps it, so an older
    /// task ends at its next chunk.
    sweep_id: u64,
    /// Re-sorts waiting for `Settled`. While any waits, the sweep reports progress.
    holds: u32,
    /// Reads of the listing's tags (`tag_counts.rs`) waiting for `Settled`. They report
    /// progress too, but want nothing themselves: the pane says that.
    pub(crate) readers: u32,
    /// Bumped by every re-sort, so a waiting one that finds it moved is superseded.
    resort_epoch: u64,
    /// Rows to read again after the sweep (`tag_rows.rs`).
    pub(crate) rows: TagRowQueue,
    /// Bumped on every change a waiter cares about.
    signal: tokio::sync::watch::Sender<u64>,
}

impl TagSweepState {
    pub(crate) fn new(wants: ListingWants, state: TagsState) -> Self {
        Self {
            wants,
            state,
            sweep_id: 0,
            holds: 0,
            readers: 0,
            resort_epoch: 0,
            rows: TagRowQueue::default(),
            signal: tokio::sync::watch::channel(0).0,
        }
    }

    /// Wakes on every change a waiter cares about.
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.signal.subscribe()
    }

    fn notify(&self) {
        self.signal.send_modify(|v| *v = v.wrapping_add(1));
    }
}

/// What a planned sweep needs to run, taken under the cache lock.
pub(crate) struct SweepLaunch {
    id: u64,
    volume_id: VolumeId,
    paths: Vec<String>,
}

/// How a chunk loop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkEnd {
    /// Every chunk was read and handed over; `unread` paths failed their read AND its one retry.
    Finished { unread: usize },
    /// `cancelled` said stop.
    Cancelled,
}

/// Reads `paths`' tags `TAG_CHUNK` at a time, handing each chunk's answers to
/// `on_chunk` and the running count to `on_progress`. `cancelled` is asked between
/// chunks and after each read.
///
/// A path the reader left out (its read failed) is read once more after the first pass, in
/// chunks of its own; one that fails again stays out of every answer (its row keeps the tags
/// it had, ❌ never blanked) and counts in `Finished { unread }`. The loop still finishes, so
/// a hold never waits on a file that can't be read: `DETAILS.md` § "Finder tags".
///
/// The ONE chunk loop: the first-load hold's sink is the row vector, the sweep's is
/// the cached listing. ❌ A second copy of this loop.
pub(crate) async fn read_tags_in_chunks(
    reader: &dyn TagReader,
    volume_id: &VolumeId,
    paths: &[String],
    cancelled: impl Fn() -> bool,
    mut on_chunk: impl FnMut(Vec<(String, Vec<TagRef>)>),
    mut on_progress: impl FnMut(usize, usize),
) -> ChunkEnd {
    let total = paths.len();
    let mut failed: Vec<String> = Vec::new();
    for (index, chunk) in paths.chunks(TAG_CHUNK).enumerate() {
        let Some(updates) = read_chunk(reader, volume_id, chunk, &cancelled, &mut failed).await else {
            return ChunkEnd::Cancelled;
        };
        on_chunk(updates);
        on_progress((index * TAG_CHUNK + chunk.len()).min(total), total);
    }
    let mut unread = Vec::new();
    for chunk in failed.chunks(TAG_CHUNK) {
        let Some(updates) = read_chunk(reader, volume_id, chunk, &cancelled, &mut unread).await else {
            return ChunkEnd::Cancelled;
        };
        on_chunk(updates);
    }
    ChunkEnd::Finished { unread: unread.len() }
}

/// One chunk read, with the paths the reader left out appended to `failed`. `None` when
/// `cancelled` said stop, before the read or after it (the answers then go nowhere).
async fn read_chunk(
    reader: &dyn TagReader,
    volume_id: &VolumeId,
    chunk: &[String],
    cancelled: &impl Fn() -> bool,
    failed: &mut Vec<String>,
) -> Option<Vec<(String, Vec<TagRef>)>> {
    if cancelled() {
        return None;
    }
    let updates = reader.read_tags(volume_id, chunk.to_vec()).await;
    if cancelled() {
        return None;
    }
    if updates.len() < chunk.len() {
        let answered: std::collections::HashSet<&str> = updates.iter().map(|(path, _)| path.as_str()).collect();
        failed.extend(chunk.iter().filter(|path| !answered.contains(path.as_str())).cloned());
    }
    Some(updates)
}

/// Says out loud that a settled listing holds rows whose tags couldn't be read (a flaky share,
/// a file locked away): they keep the tags they had, so under a Tags sort they rank by those
/// (as untagged when none was ever read) until a later read (the visible range, the watcher)
/// answers.
pub(crate) fn note_unread(listing_id: &ListingId, unread: usize) {
    if unread > 0 {
        log::warn!(
            target: "tags",
            "listing {listing_id}: {unread} row(s) kept their old tags; their read failed twice"
        );
    }
}

impl crate::cached_listing::CachedListing {
    /// Whether this listing's tags are wanted: the pane asked, a re-sort waits on them, or
    /// the listing is sorted or filtered by them (which needs them whatever the pane says).
    fn wants_tags(&self) -> bool {
        self.tag_sweep.wants.tags
            || self.tag_sweep.holds > 0
            || self.effective().column() == SortColumn::Tags
            || self.filters_by_tag()
    }

    /// Decides what the wants imply, under the cache lock. Starts a sweep (state
    /// `Sweeping`) when tags are wanted, readable, and not read; calls one off (state
    /// `NotWanted`) when they stopped being wanted. `None` unless a task must spawn.
    pub(crate) fn plan_tag_sweep(&mut self, volume_id: &VolumeId) -> Option<SweepLaunch> {
        let wanted = self.wants_tags() && self.tag_reads() == TagReads::Readable;
        match (wanted, self.tag_sweep.state) {
            (true, TagsState::NotWanted) => {
                let paths: Vec<String> = self.entries().iter().map(|e| e.path.wire().into_owned()).collect();
                self.tag_sweep.sweep_id += 1;
                self.tag_sweep.rows.clear();
                self.tag_sweep.state = TagsState::Sweeping {
                    done: 0,
                    total: paths.len(),
                };
                self.tag_sweep.notify();
                Some(SweepLaunch {
                    id: self.tag_sweep.sweep_id,
                    volume_id: volume_id.clone(),
                    paths,
                })
            }
            (false, TagsState::Sweeping { .. } | TagsState::Settled) => {
                self.tag_sweep.sweep_id += 1;
                self.tag_sweep.rows.clear();
                self.tag_sweep.state = TagsState::NotWanted;
                self.tag_sweep.notify();
                None
            }
            _ => None,
        }
    }

    /// Records a first load that read every row's tags before the listing was cached.
    pub(crate) fn mark_tags_settled(&mut self) {
        self.tag_sweep.state = TagsState::Settled;
    }

    /// Records the pane's wants from the request that opened this listing.
    pub(crate) fn set_initial_wants(&mut self, wants: ListingWants) {
        self.tag_sweep.wants = wants;
    }
}

impl Inner {
    /// The pane's wants changed: stores them, starts the sweep they call for, or calls
    /// one off. Idempotent, so a pane can push on every input change.
    pub(crate) fn set_listing_wants(
        self: &Arc<Self>,
        listing_id: &ListingId,
        wants: ListingWants,
    ) -> Result<(), ListingLookupError> {
        let launch = {
            let mut cache = self.write_cache();
            let (listing, _publish) = cache
                .get_mut(listing_id)
                .ok_or_else(|| ListingLookupError::gone(listing_id))?;
            listing.tag_sweep.wants = wants;
            let volume_id = listing.volume_id.clone();
            listing.plan_tag_sweep(&volume_id)
        };
        if let Some(launch) = launch {
            self.spawn_tag_sweep(listing_id, launch);
        }
        Ok(())
    }

    /// Re-plans `listing_id`'s sweep after something other than the pane's wants changed what
    /// it needs: a just-cached listing whose request carried its wants (before the pane hears
    /// it's complete), or a re-sort that moved onto or off Tags. Leaving the Tags sort with no
    /// pane wanting tags calls them off, so a later Tags sort reads them again rather than
    /// trusting a `Settled` the watcher stopped keeping fresh.
    pub(crate) fn replan_tag_sweep(self: &Arc<Self>, listing_id: &ListingId) {
        let launch = {
            let mut cache = self.write_cache();
            let Some((listing, _publish)) = cache.get_mut(listing_id) else {
                return;
            };
            let volume_id = listing.volume_id.clone();
            listing.plan_tag_sweep(&volume_id)
        };
        if let Some(launch) = launch {
            self.spawn_tag_sweep(listing_id, launch);
        }
    }

    /// Whether `sweep_id` is still the sweep allowed to write for `listing_id`.
    fn tag_sweep_is_current(&self, listing_id: &ListingId, sweep_id: u64) -> bool {
        use cmdr_fs::ignore_poison::RwLockIgnorePoison;
        self.cache
            .read_ignore_poison()
            .get(listing_id)
            .is_some_and(|listing| listing.tag_sweep.sweep_id == sweep_id)
    }

    /// Spawns the sweep task. It holds the engine weakly, so a dropped engine ends it,
    /// and re-checks it's still the current sweep before every write.
    fn spawn_tag_sweep(self: &Arc<Self>, listing_id: &ListingId, launch: SweepLaunch) {
        let weak = self.downgrade();
        let reader = Arc::clone(&self.tag_reader);
        let listing_id = listing_id.clone();
        let SweepLaunch { id, volume_id, paths } = launch;
        self.runtime.spawn(async move {
            let current = |weak: &std::sync::Weak<Inner>| {
                weak.upgrade()
                    .is_some_and(|inner| inner.tag_sweep_is_current(&listing_id, id))
            };
            let end = read_tags_in_chunks(
                reader.as_ref(),
                &volume_id,
                &paths,
                || !current(&weak),
                |updates| {
                    if let Some(inner) = weak.upgrade() {
                        inner.apply_tags_to_listing(&listing_id, updates);
                    }
                },
                |done, total| {
                    if let Some(inner) = weak.upgrade() {
                        inner.note_tag_sweep_progress(&listing_id, id, done, total);
                    }
                },
            )
            .await;
            if let ChunkEnd::Finished { unread } = end
                && let Some(inner) = weak.upgrade()
            {
                note_unread(&listing_id, unread);
                inner.settle_tag_sweep(&listing_id, id);
                inner.read_queued_tags(&listing_id);
            }
        });
    }

    /// Records that `done` of `total` rows are read, and tells a waiting re-sort's pane.
    fn note_tag_sweep_progress(&self, listing_id: &ListingId, sweep_id: u64, done: usize, total: usize) {
        let report = {
            let mut cache = self.write_cache();
            let Some((listing, _publish)) = cache.get_mut(listing_id) else {
                return;
            };
            if listing.tag_sweep.sweep_id != sweep_id {
                return;
            }
            listing.tag_sweep.state = TagsState::Sweeping { done, total };
            listing.tag_sweep.notify();
            listing.tag_sweep.holds > 0 || listing.tag_sweep.readers > 0
        };
        // Outside the lock: the seam is the host's.
        if report {
            self.events.progress(
                listing_id,
                ListingProgress::in_phase(ListingPhase::ReadingTags {
                    done: done as u64,
                    total: total as u64,
                }),
            );
        }
    }

    /// Marks every row's tags read, if `sweep_id` is still the sweep, and wakes waiters.
    fn settle_tag_sweep(&self, listing_id: &ListingId, sweep_id: u64) {
        let mut cache = self.write_cache();
        let Some((listing, _publish)) = cache.get_mut(listing_id) else {
            return;
        };
        if listing.tag_sweep.sweep_id == sweep_id {
            listing.tag_sweep.state = TagsState::Settled;
            listing.tag_sweep.notify();
        }
    }

    /// Re-sorts to `sort_by` must not show unsettled rows under Tags: this waits for
    /// `listing_id`'s tags to settle first (starting the sweep at full speed when none
    /// runs), reporting `ReadingTags` progress meanwhile. Any other column, a volume that
    /// can't read tags, and a settled listing return at once.
    ///
    /// A newer re-sort of the same listing supersedes a waiting one
    /// (`ListingLookupError::Superseded`), so Escape or another pick never waits for tags.
    pub(crate) async fn hold_for_tags(
        self: &Arc<Self>,
        listing_id: &ListingId,
        sort_by: SortColumn,
    ) -> Result<(), ListingLookupError> {
        let (mine, mut changes, launch) = {
            let mut cache = self.write_cache();
            let (listing, _publish) = cache
                .get_mut(listing_id)
                .ok_or_else(|| ListingLookupError::gone(listing_id))?;
            listing.tag_sweep.resort_epoch += 1;
            let mine = listing.tag_sweep.resort_epoch;
            let waits = sort_by == SortColumn::Tags
                && listing.tag_reads() == TagReads::Readable
                && listing.tag_sweep.state != TagsState::Settled;
            // Wake an older waiter either way: it's superseded now.
            listing.tag_sweep.notify();
            if !waits {
                return Ok(());
            }
            listing.tag_sweep.holds += 1;
            let volume_id = listing.volume_id.clone();
            let launch = listing.plan_tag_sweep(&volume_id);
            (mine, listing.tag_sweep.signal.subscribe(), launch)
        };
        if let Some(launch) = launch {
            self.spawn_tag_sweep(listing_id, launch);
        }

        let outcome = loop {
            {
                let cache = self.cache_read();
                let Some(listing) = cache.get(listing_id) else {
                    break Err(ListingLookupError::gone(listing_id));
                };
                if listing.tag_sweep.resort_epoch != mine {
                    break Err(ListingLookupError::superseded(listing_id));
                }
                if listing.tag_sweep.state == TagsState::Settled {
                    break Ok(());
                }
            }
            if changes.changed().await.is_err() {
                break Err(ListingLookupError::gone(listing_id));
            }
        };

        // Leave the queue; a wait that ended without settling calls off a sweep nobody
        // wants any more. A settled one keeps its result for the sort that follows.
        let launch = {
            let mut cache = self.write_cache();
            cache.get_mut(listing_id).and_then(|(listing, _publish)| {
                listing.tag_sweep.holds = listing.tag_sweep.holds.saturating_sub(1);
                if outcome.is_err() {
                    let volume_id = listing.volume_id.clone();
                    listing.plan_tag_sweep(&volume_id)
                } else {
                    None
                }
            })
        };
        if let Some(launch) = launch {
            self.spawn_tag_sweep(listing_id, launch);
        }
        outcome
    }

    /// The listings in `ids` that want tags (a pane's wants, or a sort by Tags).
    pub(crate) fn listings_wanting_tags(&self, ids: Vec<ListingId>) -> Vec<ListingId> {
        let cache = self.cache_read();
        ids.into_iter()
            .filter(|id| cache.get(id).is_some_and(|listing| listing.wants_tags()))
            .collect()
    }

    fn cache_read(&self) -> CacheRead<'_> {
        use cmdr_fs::ignore_poison::RwLockIgnorePoison;
        self.cache.read_ignore_poison()
    }
}
