//! The index's public API: one [`Index`] handle, and everything you can ask it.
//!
//! Reading this file and `lifecycle.rs` (turning volumes on and off) should tell you
//! what the index does without opening an internal. Every method is named for what the caller wants, not for the
//! machinery behind it, and the machinery is not reachable from outside.
//!
//! ## The four things it does
//!
//! - **Indexes volumes.** [`Index::start_volume`] and friends turn a drive's
//!   index on, off, or over again; the index decides how (a local walk, a
//!   `Volume`-trait walk over a share, a PTP walk over a phone) from the volume's
//!   own facts.
//! - **Answers what's on them.** [`Index::enrich`] fills recursive sizes into a
//!   listing (the hot path), and [`Index::dir_stats`] / [`Index::list_children`]
//!   answer for one path.
//! - **Says what it can't answer for yet, and fills it in.** [`Index::coverage`]
//!   hands back the frontier — the shallowest folders under a scope that nothing
//!   has listed — so a caller can walk exactly the gap and serve the rest from
//!   the index; [`Index::cover`] is the walk that closes it, streaming what it
//!   finds while it runs.
//! - **Takes corrections from the host.** The app sees changes the index can't
//!   (a share's change notification, a phone's PTP event, a watcher that died),
//!   and hands them back through [`Index::apply_directory_change`],
//!   [`Index::on_device_object_changed`], and [`Index::on_watch_gap`].
//!
//! ## Where the state actually lives
//!
//! Today the handle is a thin token: the subsystems below it still carry
//! process-wide state, and most methods resolve that state rather than reading a
//! field. That's why building twice is [`IndexBuildError::AlreadyBuilt`] rather
//! than two independent indexes. The point of the handle landing first is that
//! every call site is written against the shape that survives de-globalization,
//! so moving the state inside costs no call-site churn.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{DirectoryChange, VolumeId};
use tokio_util::sync::CancellationToken;

mod builder;
mod error;
mod ingest;
mod lifecycle;
mod refusal;

pub use builder::{IndexBuildError, IndexBuilder};
pub use error::IndexError;
pub use ingest::{
    IngestError, ListingAgreement, ListingObservation, ObservedEntry, SizeError, SizeFreshness, SizeProgress,
    SizeRequest, SizeStream, SizeVerdict,
};

use crate::indexing::events::{Diagnostic, EventSink};
use crate::indexing::ground_read::{self, GroundRead, GroundRoot};
use crate::indexing::host::policy::HostPolicy;
use crate::indexing::host::volumes::VolumeProvider;
use crate::indexing::lifecycle::cover::{self, CoverWalk};
use crate::indexing::lifecycle::state;
use crate::indexing::read::coverage::{CoverageDimension, CoverageMap, CoverageToken};
use crate::indexing::read::enrichment::ReadPool;
use crate::indexing::read::expected_totals::ExpectedTotals;
use crate::indexing::store::{DirStats, EntryRow};
use crate::indexing::volume::IndexVolumeKind;
use crate::{IndexDebugStatusResponse, IndexStatusResponse, VolumeIndexStatus};

#[cfg(any(test, feature = "testing"))]
pub use builder::TestInstallGuard;
pub use refusal::DriveIndexRefusal;

/// A volume no drive index can serve isn't walked either, whatever the walk is for.
fn refuse_an_unindexable_volume(volume_id: &VolumeId, asked: &str) -> Result<(), IndexError> {
    if crate::indexing::host::volumes::current()
        .get(volume_id)
        .is_some_and(|volume| !volume.capabilities().can_be_indexed)
    {
        log::info!(target: "indexing", "{asked}: refusing '{volume_id}', no drive index can serve its backend");
        return Err(IndexError::NotIndexable {
            volume_id: volume_id.clone(),
        });
    }
    Ok(())
}

fn cant_walk(volume_id: &VolumeId, why: cover::NoCoverContext) -> IndexError {
    match why {
        // Nothing to walk into and nothing built: from out here that reads
        // exactly like a drive that was never indexed, which is what it is.
        cover::NoCoverContext::NotMounted => IndexError::NotIndexed {
            volume_id: volume_id.clone(),
        },
        // The volume IS being indexed, so `NotIndexed` would be a lie. No
        // caller acts on the difference yet; the walk simply doesn't run,
        // because the scan already covers what it would have walked.
        other => IndexError::Internal(Diagnostic(format!("can't walk '{volume_id}': {other}"))),
    }
}

#[cfg(test)]
mod cover_refusal_tests;
#[cfg(test)]
mod tests;

/// What starting a volume's index did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// The volume is indexing: a scan is running, resuming, or was already
    /// active.
    Started,
    /// A search is walking this volume right now, so the full walk can't run yet:
    /// it would blank the rows that walk is still writing. The index REMEMBERS the
    /// request and runs it when the walk ends, so this is a "soon", not a "no" —
    /// a host that says nothing here leaves a button that looks broken.
    DeferredUntilSearchEnds,
    /// The same promise, with the volume held by a full walk of its own instead: a
    /// scan, or the journal replay a launch does. The index runs the requested walk
    /// when that one ends, so the person who asked for fresh data gets it.
    DeferredUntilScanEnds,
    /// The master drive-indexing switch is off, so no volume may index. Nothing
    /// is wrong with this one.
    IndexingDisabled,
    /// A share couldn't be indexed yet, for a typed reason the host can act on
    /// (sign in, reconnect, or just show the state honestly).
    Refused(DriveIndexRefusal),
}

/// Whose live watching lost continuity.
#[derive(Debug, Clone, Copy)]
pub enum WatchScope<'a> {
    /// One volume's watcher. Only that volume's index goes stale.
    Volume(&'a VolumeId),
    /// A whole device's event stream (a phone's PTP session). Every volume the
    /// device carries goes stale together.
    Device(&'a str),
}

/// How live watching lost continuity. Each means "the index can no longer trust
/// that it has seen every change", and the index heals the same way; the
/// distinction is for honest diagnostics.
#[derive(Debug, Clone, Copy)]
pub enum WatchGap {
    /// The watcher stopped and isn't coming back on its own.
    WatcherStopped,
    /// The watcher survived but the OS dropped events it couldn't buffer.
    EventsOverflowed,
    /// The device's session reset, so its event stream restarted from nothing.
    ConnectionReset,
}

/// This process's index.
///
/// Build one with [`Index::builder`]. Cheap to clone, and every clone is the
/// same index.
#[derive(Clone)]
pub struct Index {
    /// Where the index reports what it's doing.
    #[allow(dead_code, reason = "read once the event seam is threaded off the slot")]
    events: Arc<dyn EventSink>,
    /// What the index asks about mounted storage.
    #[allow(dead_code, reason = "read once the volume seam is threaded off the slot")]
    volumes: Arc<dyn VolumeProvider>,
    /// Whether background work may run right now.
    #[allow(dead_code, reason = "read once the policy seam is threaded off the slot")]
    policy: Arc<dyn HostPolicy>,
    /// Where the index databases live.
    data_dir: PathBuf,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index").field("data_dir", &self.data_dir).finish()
    }
}

impl Index {
    /// Start describing this process's index; [`IndexBuilder::build`] hands back
    /// the handle.
    #[must_use]
    pub fn builder() -> IndexBuilder {
        IndexBuilder::default()
    }

    // ── Turning volumes on and off ───────────────────────────────────

    // ── What the index knows about a volume ──────────────────────────

    /// One volume's scan counters, database size, and last-scan facts.
    ///
    /// A volume with no instance (a saved share that isn't connected, an ejected
    /// drive) still has the facts its database on disk records: those arrive in
    /// `index_status`, read-only, with `initialized` staying `false`. Nothing is
    /// registered, opened for writing, or rebuilt to answer, and a database this
    /// build can't read leaves `index_status` empty. That's where a stopped
    /// volume's root (`volume_path`) and the date of what it holds come from.
    pub fn status(&self, volume_id: &VolumeId) -> Result<IndexStatusResponse, IndexError> {
        let mut status = crate::indexing::read::queries::get_status(volume_id)?;
        if !status.initialized && status.index_status.is_none() {
            status.index_status = crate::indexing::store::StoredIndex::open_for_volume(volume_id)
                .and_then(|stored| stored.last_scan())
                .ok();
        }
        Ok(status)
    }

    /// How many bytes every index database occupies on disk right now, across all
    /// volumes and including WAL sidecars, along with the folder-importance
    /// databases that [`forget_all_volumes`](Self::forget_all_volumes) removes with
    /// them. It is exactly what that call gives back.
    ///
    /// Reads the files, not the pool, because that's the only honest answer: a
    /// database a search's walk built is on disk with nothing registered for it
    /// after a restart, and so is the index of a drive whose indexing the user
    /// turned off. Both are disk a person is entitled to see and reclaim, and
    /// [`status`](Self::status) reports neither. `0` means the index holds
    /// nothing at all.
    pub fn disk_footprint(&self) -> u64 {
        crate::indexing::resources::retention::total_index_db_bytes()
    }

    /// Everything [`status`](Self::status) reports plus the internals a developer
    /// needs: watcher counters, phase history, verification and reconcile
    /// budgets, and raw database page counts.
    pub fn debug_status(&self, volume_id: &VolumeId) -> Result<IndexDebugStatusResponse, IndexError> {
        crate::indexing::read::queries::get_debug_status(volume_id).map_err(Into::into)
    }

    /// A volume's freshness plus its last completed walk's facts: what a per-drive
    /// status badge shows. A volume with no index reports as not indexed rather
    /// than as an error.
    pub fn volume_status(&self, volume_id: &VolumeId) -> VolumeIndexStatus {
        crate::indexing::read::queries::get_volume_index_status(volume_id)
    }

    /// [`volume_status`](Self::volume_status) for whichever volume owns `path`,
    /// so a caller holding a listing path doesn't have to resolve the volume
    /// itself.
    pub fn volume_status_for_path(&self, path: &str) -> VolumeIndexStatus {
        crate::indexing::read::queries::get_volume_index_status_for_path(path)
    }

    /// Every volume the index has an instance for, in no particular order.
    pub fn volume_ids(&self) -> Vec<VolumeId> {
        state::all_registered_volume_ids()
    }

    /// What kind of storage a volume is, as the index classified it. `None` when
    /// the volume isn't indexed.
    pub fn volume_kind(&self, volume_id: &VolumeId) -> Option<IndexVolumeKind> {
        state::volume_kind(volume_id)
    }

    /// Every volume whose index is complete and current, with its kind. What a
    /// consumer that scores or enriches per volume sweeps at startup.
    pub fn ready_volumes(&self) -> Vec<(VolumeId, IndexVolumeKind)> {
        state::ready_volumes_with_kind()
    }

    /// Whether a volume's index is live AND current, so its rows can be trusted
    /// as a complete answer rather than a partial one.
    pub fn is_fresh(&self, volume_id: &VolumeId) -> bool {
        use crate::indexing::lifecycle::freshness::Freshness;
        state::is_active(volume_id) && state::get_freshness(volume_id) == Some(Freshness::Fresh)
    }

    // ── Serving what it indexed ──────────────────────────────────────

    /// Fill each directory entry's recursive size in from the volume's index.
    ///
    /// The hot path: this runs on every listing, so it does two indexed queries
    /// for the whole batch and returns untouched when the volume has no index.
    pub fn enrich(&self, volume_id: &VolumeId, entries: &mut [FileEntry]) {
        crate::indexing::read::enrichment::enrich_entries_with_index_on_volume(volume_id, entries);
    }

    /// The recursive size, file count, and directory count under one path of
    /// `volume_id`, or `None` when that volume's index doesn't cover it. The caller
    /// names the volume (a dead mount point's path routes to `root`); one holding
    /// only a path asks [`volume_id_for_path`](Self::volume_id_for_path) first.
    ///
    /// A volume the host doesn't serve (a saved share that isn't connected, an
    /// unplugged phone) answers from the database its last walk left, read-only,
    /// the way [`status`](Self::status) does; one that's mounted with its
    /// indexing off answers `None`. Same for [`dir_stats_batch`](Self::dir_stats_batch)
    /// and [`list_children`](Self::list_children).
    pub fn dir_stats(&self, volume_id: &VolumeId, path: &str) -> Result<Option<DirStats>, IndexError> {
        crate::indexing::read::queries::get_dir_stats_on_volume(volume_id, path).map_err(Into::into)
    }

    /// [`dir_stats`](Self::dir_stats) for many paths of one volume, in the order asked.
    pub fn dir_stats_batch(&self, volume_id: &VolumeId, paths: &[String]) -> Result<Vec<Option<DirStats>>, IndexError> {
        crate::indexing::read::queries::get_dir_stats_batch_on_volume(volume_id, paths).map_err(Into::into)
    }

    /// What `volume_id`'s index has under one directory, without touching the disk.
    ///
    /// `None` when the path isn't indexed, which includes a directory that HAS a
    /// row but that nothing has listed: rows under it are a lower bound (FSEvents
    /// verification and the cover walk's chain materialization both create that
    /// shape), and there is nothing in a `Vec<EntryRow>` for a caller to read that
    /// caveat off. A volume the host doesn't serve reads its stored database, as
    /// [`dir_stats`](Self::dir_stats) says.
    pub fn list_children(&self, volume_id: &VolumeId, path: &str) -> Result<Option<Vec<EntryRow>>, IndexError> {
        crate::indexing::read::queries::list_dir_children_on_volume(volume_id, path).map_err(Into::into)
    }

    /// The one row `volume_id`'s index holds for `path`, or `None` when the volume has no index
    /// to read or the path has no row. The caller names the volume, as for
    /// [`dir_stats`](Self::dir_stats), and a volume the host doesn't serve answers from its
    /// stored database the same way. Reads the index only, never the disk.
    pub fn entry(&self, volume_id: &VolumeId, path: &str) -> Result<Option<EntryRow>, IndexError> {
        crate::indexing::read::entry::get_entry_on_volume(volume_id, path).map_err(Into::into)
    }

    /// Hand `each` every file anywhere under `path`: its name, `false`, and the bytes it
    /// adds to the folder's [`dir_stats`](Self::dir_stats) (`Some(0)` for a link or a second
    /// name of a hard-linked file, `None` when the index doesn't know the size). A macOS
    /// package below `path` (`Editor.app`, told by the folder's name on every OS) is one item:
    /// its name, `true`, and its whole size. Until the index has that size, its files come one
    /// by one under its name.
    ///
    /// For a question the folder's totals can't answer, asked while somebody waits, so
    /// `go_on` decides how far it goes: it hears how many files were handed over before
    /// every row (folders included) and at the end, and breaks the read off with its own
    /// reason, which comes back as `Some(Break(reason))`. `Some(Continue(()))` is every file the index
    /// has there; `None` is no answer, as for [`list_children`](Self::list_children).
    /// ❌ Never read the index from either closure: this thread's connection is in use.
    pub fn read_files_below<B>(
        &self,
        volume_id: &VolumeId,
        path: &str,
        go_on: impl FnMut(u64) -> ControlFlow<B>,
        each: impl FnMut(&str, bool, Option<u64>),
    ) -> Result<Option<ControlFlow<B>>, IndexError> {
        crate::indexing::read::files_below::read_files_below_on_volume(volume_id, path, go_on, each).map_err(Into::into)
    }

    /// Whether the scanner leaves `path` out of `volume_id`'s index on purpose: a
    /// junk basename (`.Spotlight-V100`) on any volume, a pseudo-filesystem at a
    /// volume root, and on the boot disk its system prefixes. For a reader that
    /// lists the disk itself, so it never shows ground the index deliberately
    /// skipped. One path, not its ancestors: ask each. ⚠️ Can stat (the
    /// pseudo-filesystem probe), so call it off the async thread.
    pub fn scan_skips(&self, volume_id: &VolumeId, path: &str) -> bool {
        let scope = crate::indexing::paths::routing::exclusion_scope_for_volume(volume_id);
        crate::indexing::scanner::should_exclude(path, &scope)
    }

    /// What a copy or move of `sources` is about to cost, from what the index
    /// already knows: the file count and total bytes, without walking the disk.
    ///
    /// `None` when the index can't cover the sources, which is the caller's cue to
    /// show an honest "counting…" rather than a number it would have to correct.
    pub fn expected_totals(&self, sources: &[PathBuf]) -> Option<ExpectedTotals> {
        crate::indexing::read::expected_totals::expected_totals_for_sources(sources)
    }

    // ── Coverage: what the index can't answer for yet ────────────────
    //
    // Two calls, one question. A caller that wants a complete answer over a scope
    // asks what the index doesn't cover, serves the rest from the index, and
    // walks the difference. The covered half is never enumerated: the two are
    // complementary over the same subtree, so running a query over the scope
    // unfiltered already yields exactly the covered rows.

    /// What a scope still needs walked before the index alone can answer for it.
    ///
    /// The shallowest directories nothing has listed, plus the ones a walk has
    /// already tried and can't read, plus the token saying which state of the
    /// index the answer describes. A volume with no index reports the scope
    /// itself, which is what a cold drive needs.
    ///
    /// Cheap by design: the descent stops at every covered subtree instead of
    /// walking into it, so a fully indexed drive answers in one row lookup.
    ///
    /// The answer also says which of those directories a walk is covering right
    /// now ([`CoverageMap::being_walked`]), which the database can't know: only
    /// one walk may have a patch of ground, so a caller whose whole frontier is
    /// already somebody's has nothing to walk and everything to gain by waiting.
    /// A running SCAN is deliberately not that: it holds the volume without
    /// covering any particular root, and its ground comes back on its own terms
    /// rather than a walk's (`cover::ground_being_walked`).
    ///
    /// It says how far those walks have got, too ([`CoverageMap::walk_pulse`]),
    /// which is what lets a caller stop waiting on one that has stopped moving
    /// instead of on the clock.
    ///
    /// `None` once the answer takes looking at more than `most_folders`, about a
    /// microsecond each, for a caller somebody is waiting on: in the middle of a
    /// long walk it takes every folder listed so far. `usize::MAX` always answers.
    pub fn coverage(
        &self,
        volume_id: &VolumeId,
        scope_path: &str,
        dimension: CoverageDimension,
        most_folders: usize,
    ) -> Result<Option<CoverageMap>, IndexError> {
        let answer =
            crate::indexing::read::coverage::coverage_on_volume_within(volume_id, scope_path, dimension, most_folders)?;
        Ok(answer.map(|mut map| {
            map.being_walked = cover::ground_being_walked(volume_id, &map.frontier);
            map.walk_pulse = cover::walk_pulse(volume_id, &map.frontier);
            map
        }))
    }

    /// Which state of a volume's index is current right now.
    ///
    /// Take one when you load a snapshot of the index, and compare it against the
    /// token a [`coverage`](Self::coverage) answer carries: while they match, the
    /// snapshot holds every row that answer called covered. When they stop
    /// matching, something wrote rows, and the two halves have to be re-asked
    /// together or the second query silently returns fewer results than the first.
    pub fn coverage_token(&self, volume_id: &VolumeId) -> CoverageToken {
        crate::indexing::read::coverage::coverage_token_on_volume(volume_id)
    }

    /// Walk the frontier a [`coverage`](Self::coverage) answer named, filling it
    /// into the index and handing back what it finds as it goes.
    ///
    /// The other half of the same question: `coverage` says what the index can't
    /// answer for, this makes it able to. Every row goes into the volume's real
    /// index through its one writer, so the work is durable — a walk that gets
    /// cancelled still leaves every directory it read covered, and the next walk
    /// over the same scope has that much less to do.
    ///
    /// Somebody is waiting on every walk that comes through here, so it outranks
    /// the background: a phase machine covering the same ground is asked to hand
    /// it over, and hands over what it has written rather than what it has read.
    /// A walk that came through here is never asked to yield in turn.
    ///
    /// Cancel it through the `cancel` token you pass in, from wherever you like:
    /// the walk handle itself can't leave the thread that reads its batches, and
    /// the thing that decides a walk should stop (a closing dialog, a quitting
    /// app) is rarely that thread. Dropping the handle does NOT stop it: a
    /// superseded query keeps its walk, because walking is coverage work and
    /// matching is query work. Ground another walk on the same volume is already
    /// covering is left to that walk and reported as
    /// [`covered_by_another_walk`](CoverWalk::covered_by_another_walk); its rows
    /// reach the same index either way.
    ///
    /// A volume with no index gets one, built for exactly this and nothing more:
    /// no full scan of the drive, no watcher, just somewhere for the walk to
    /// write. Every kind a drive index can serve is walkable — a local disk
    /// through the guarded walker, a share or a phone (or whatever backend comes
    /// next) through its `Volume`. A registered volume no index can serve (a
    /// server over SFTP or WebDAV) is refused with
    /// [`NotIndexable`](IndexError::NotIndexable) before anything is built, and
    /// [`NotIndexed`](IndexError::NotIndexed) means only that nothing is mounted
    /// under that id to build one for.
    pub fn cover(
        &self,
        volume_id: &VolumeId,
        frontier: Vec<String>,
        dimension: CoverageDimension,
        cancel: CancellationToken,
    ) -> Result<CoverWalk, IndexError> {
        // ❗ Refused FIRST, before a writer-only instance is stood up: a walk builds
        // an index for whatever it walks, so this is the one door that could hand a
        // server the index `start_volume` refuses it. Same test, same answer.
        refuse_an_unindexable_volume(volume_id, "cover")?;
        let context = cover::context_for_walk(volume_id, &cancel, cover::WalkFor::TheUser)
            .map_err(|e| cant_walk(volume_id, e))?;
        Ok(cover::start(context, frontier, dimension))
    }

    /// Read the folders a [`coverage`](Self::coverage) answer named, and hand back what's in them
    /// without keeping any of it.
    ///
    /// The other way to answer for ground the index doesn't cover: [`cover`](Self::cover) fills the
    /// index in, and this leaves it as it was. Nothing is written, no index is built for a volume that
    /// has none, and the ground is as uncovered afterwards as before. What the folders hold is the
    /// caller's to remember.
    ///
    /// `roots` are read in order, and none may be inside another. Stop it through `cancel`, or by
    /// dropping the handle. Refused for the volumes `cover` refuses, and while a volume's own full scan
    /// runs.
    pub fn read_ground(
        &self,
        volume_id: &VolumeId,
        roots: Vec<GroundRoot>,
        cancel: &CancellationToken,
    ) -> Result<GroundRead, IndexError> {
        refuse_an_unindexable_volume(volume_id, "read_ground")?;
        ground_read::start(volume_id, roots, cancel).map_err(|e| cant_walk(volume_id, e))
    }

    /// The user is looking at this directory; check that the index still matches
    /// it and repair it if not.
    ///
    /// Returns immediately: the check is scheduled, never done on the caller's
    /// thread.
    pub fn verify_directory(&self, volume_id: &VolumeId, dir_path: &str) {
        state::trigger_verification(volume_id, dir_path);
    }

    // ── Reading the database directly ────────────────────────────────
    //
    // For the query layers that run their own SQL over an index: the search
    // engine and the operation log's coverage check. They're co-designed with
    // the index and share its schema, which is why they get the connection pool
    // rather than a query API that would have to grow a case per question.

    /// A volume's pooled read connections, or `None` when it has no index.
    pub fn read_pool(&self, volume_id: &VolumeId) -> Option<Arc<ReadPool>> {
        crate::indexing::read::enrichment::get_read_pool_for(volume_id)
    }

    /// Translate an absolute path into the form a volume's index stores it under,
    /// or `None` when the path isn't on that volume.
    pub fn read_path(&self, volume_id: &VolumeId, abs_path: &str) -> Option<String> {
        crate::indexing::paths::routing::index_read_path(volume_id, abs_path)
    }

    /// Which volume's index owns an absolute local path.
    pub fn volume_id_for_path(&self, path: &str) -> VolumeId {
        crate::indexing::paths::routing::volume_id_for_local_path(path)
    }

    /// A counter that changes whenever the searchable index does, so a cached
    /// query result can tell whether it's still current.
    pub fn search_generation(&self) -> u64 {
        crate::indexing::writer::WRITER_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
    }

    // ── Corrections from the host ────────────────────────────────────

    /// The host observed a change in one directory of a volume it watches; fold
    /// it into the index.
    ///
    /// Cheap and non-blocking. During a walk of that volume the change is
    /// buffered and replayed afterwards, so a live stream can't race the walk.
    pub fn apply_directory_change(
        &self,
        volume_id: &VolumeId,
        parent_path: &cmdr_fs::app_path::AppPath,
        change: &DirectoryChange,
    ) {
        crate::indexing::transports::smb::watch::apply_smb_change(volume_id, parent_path, change);
    }

    /// A device reported that one object appeared or changed. The index resolves
    /// what it is and folds it in, or buffers the bare handle when the device is
    /// busy with a walk.
    pub fn on_device_object_changed(&self, device_id: &str, handle: u32) {
        crate::indexing::transports::mtp::watch::on_device_object_changed(device_id, handle);
    }

    /// A device reported that one object is gone. Costs no device round trip:
    /// each indexed storage resolves the removal by the handle it stored.
    pub fn on_device_object_removed(&self, device_id: &str, handle: u32) {
        crate::indexing::transports::mtp::watch::on_device_object_removed(device_id, handle);
    }

    /// Live watching lost continuity, so the index can no longer claim it has
    /// seen every change. It goes stale and schedules a heal.
    pub fn on_watch_gap(&self, scope: WatchScope<'_>, reason: WatchGap) {
        match scope {
            WatchScope::Volume(volume_id) => match reason {
                WatchGap::EventsOverflowed => crate::indexing::transports::smb::index::on_smb_overflow(volume_id),
                WatchGap::WatcherStopped | WatchGap::ConnectionReset => {
                    crate::indexing::transports::smb::index::on_smb_watcher_died(volume_id);
                }
            },
            WatchScope::Device(device_id) => {
                crate::indexing::transports::mtp::index::on_mtp_watch_continuity_lost(device_id);
            }
        }
    }
}

/// Serializes tests that build a handle. The seams behind it are process-wide, so
/// two tests installing at once would see each other's volumes and events.
#[cfg(any(test, feature = "testing"))]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
impl Index {
    /// Release the process's index claim for one test, restoring it on drop.
    pub(crate) fn release_build_claim_for_test() -> builder::BuildClaimGuard {
        IndexBuilder::release_build_claim_for_test()
    }
}
