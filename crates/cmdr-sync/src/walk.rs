//! Builds both sides' [`SyncTree`]s at once, over any two volumes. Host-only
//! (`cmdr_host`): it drives `cmdr_fs`'s `Volume` listings on the host's runtime.
//!
//! The contract:
//!
//! - Both trees walk concurrently, each breadth-first with a bounded number of
//!   listings in flight (`listing_slots`: the walk's own budget, the volume's
//!   `max_concurrent_scan_listings`, and `max_concurrent_ops`, so a single-pipe
//!   phone lists one folder at a time).
//! - Each listing is `list_directory_with_cancel`: the read a person waits on,
//!   which on ADB checks an empty answer rather than believing it. It runs in its
//!   own task on the host's runtime and the walk races that task's join handle
//!   against a stall limit (`LISTING_STALL_LIMIT` of silence, progress ticks
//!   counting as life), so a dead mount gives up on the folder and DETACHES the
//!   read, ❌ never drops it mid-round-trip (that wedges MTP).
//! - Each listing lands as ONE `SyncTreeBuilder::add_children` call; a failed one
//!   is `mark_unreadable`, and the walk goes on. Only a root that can't be listed
//!   ends the walk ([`WalkError::RootUnreadable`]).
//! - A symlink is a leaf, never followed. Where listings may not mark links (Samba
//!   lists a Unix symlink as the folder it points to, through an OS mount too), a stat asks about each
//!   folder before the walk enters it, and one it calls a link is `Unreadable`;
//!   `Descent` refuses a folder already on the path down. A refused folder is
//!   `Unreadable`, ❌ never empty, so no run acts inside it.
//! - OS junk and `._` sidecars stay out (`OsJunkFiles::Skip`), and hidden entries
//!   unless `CompareOptions::include_hidden`; Subfolders off reads only the two
//!   roots and leaves their folders `NotRead`. A folder that lost an entry to
//!   either rule is marked (`SyncTree::left_out`): it holds more than its rows, so
//!   a run never removes it and a type conflict against it is `Unknown`.
//! - An item no path reaches (a mounted share lists two files under one name) is marked
//!   (`SyncTree::unreached`) and never entered: its row is `Unknown`, so no run acts on it.
//! - A side that may hold more than it lists (an archive that was cut off, or that holds files
//!   no listing shows, a phone that won't describe an item) is marked (`SyncTree::may_hold_more`), so nothing it doesn't list reads as
//!   missing.
//! - Reads only entries' names, kinds, sizes, and modification times: a
//!   `SyncNode`, ❌ never a `FileEntry` per node. Two symlinks that face each other have their
//!   targets read as well, once both trees are whole (`walk/link_targets.rs`).
//!
//! Why each choice: `DETAILS.md` § "The walk".

mod link_targets;

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::listed_once::ListedOnce;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::descent::Descent;
use cmdr_fs::volume::{EntryKind, ListingProgress, Volume, VolumeError};
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use tokio_util::sync::CancellationToken;

use crate::model::{CompareOptions, NodeId, NodeKind, SyncNode, SyncSide, SyncTree, SyncTreeBuilder, TreeBuildError};

/// The most listings one side keeps in flight, before the volume's own ceilings.
/// Wide enough to hide a NAS's round trips, narrow enough that a walk the person
/// started doesn't crowd out the pane browsing the same server.
const LISTINGS_PER_SIDE: usize = 8;

/// How long a listing may go without a word (no answer, no progress tick) before
/// the walk gives up on that folder and marks it unreadable. The index's per-folder
/// limit (`network_scanner`'s `LIST_TIMEOUT`), but counted from the last sign of
/// life: an MTP camera folder ticks for minutes and is still alive.
const LISTING_STALL_LIMIT: Duration = Duration::from_secs(120);

/// How often a waiting walk looks at a listing's progress ticks.
const STALL_POLL: Duration = Duration::from_secs(1);

/// The least time between two progress reports from one side.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// One side's running totals, reported at most every [`PROGRESS_INTERVAL`] and
/// once more when the side ends. Counts are of entries the walk found and kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkProgress {
    /// Which side these totals are.
    pub side: SyncSide,
    /// Folders found (the root not counted).
    pub folders: u64,
    /// Files and symlinks found.
    pub files: u64,
    /// The files' listed sizes, summed.
    pub bytes: u64,
    /// Folders whose listing failed, timed out, or that the loop guard refused.
    pub unreadable: u64,
}

/// Why a walk produced no trees. A folder below a root that can't be read is
/// never one of these: it's [`ChildState::Unreadable`](crate::model::ChildState)
/// in a tree that still comes back.
#[derive(Debug, Clone)]
pub enum WalkError {
    /// That side's root couldn't be listed: missing, not a folder, refused, or
    /// silent past the stall limit (`VolumeError::ConnectionTimeout`).
    RootUnreadable {
        /// Which root.
        side: SyncSide,
        /// What the volume answered.
        error: VolumeError,
    },
    /// That side's tree passed `u32::MAX` entries.
    TooLarge(SyncSide),
    /// The caller's token was cancelled.
    Cancelled,
}

/// Walks `left` and `right` (each a volume and the root folder on it) at once,
/// into one tree per side. `options` decides what's read: `subfolders` and
/// `include_hidden`; the rest is classification's.
///
/// Listings run on `runtime`; cancelling `cancel` ends the walk with
/// [`WalkError::Cancelled`] and asks the listings in flight to stop between round
/// trips. `on_progress` hears each side's totals, throttled.
pub async fn walk_pair(
    left: (Arc<dyn Volume>, AppPathBuf),
    right: (Arc<dyn Volume>, AppPathBuf),
    options: &CompareOptions,
    runtime: &Runtime,
    cancel: &CancellationToken,
    on_progress: &(dyn Fn(WalkProgress) + Sync),
) -> Result<(SyncTree, SyncTree), WalkError> {
    // The walk's own token: whatever way the walk ends (done, a root error, the
    // caller's cancel, the future dropped), listings still in flight are told to
    // stop between round trips rather than run to their own end.
    let walk = cancel.child_token();
    let _stop_leftovers = walk.clone().drop_guard();
    let reads = Reads {
        runtime,
        cancel: &walk,
        stall_limit: LISTING_STALL_LIMIT,
    };
    let walked = async {
        let mut trees = futures_util::future::try_join(
            SideWalk::new(SyncSide::Left, left.clone(), options, on_progress).run(&reads),
            SideWalk::new(SyncSide::Right, right.clone(), options, on_progress).run(&reads),
        )
        .await?;
        link_targets::read_facing((&left, &right), &mut trees, options, &reads).await?;
        Ok(trees)
    }
    .await;
    if cancel.is_cancelled() {
        return Err(WalkError::Cancelled);
    }
    walked
}

/// Where a walk's listings run and what bounds them, shared by both sides.
struct Reads<'a> {
    runtime: &'a Runtime,
    cancel: &'a CancellationToken,
    stall_limit: Duration,
}

/// A listed folder whose children the walk will list next.
struct Pending {
    id: NodeId,
    path: AppPathBuf,
    descent: Descent<FileId>,
    /// The listing that showed this folder may show a link as one (Samba, mounted by the OS
    /// or not): a stat asks before it's entered.
    ask_kind: bool,
}

/// One side's walk in progress.
struct SideWalk<'a> {
    side: SyncSide,
    volume: Arc<dyn Volume>,
    root: AppPathBuf,
    options: &'a CompareOptions,
    on_progress: &'a (dyn Fn(WalkProgress) + Sync),
    builder: SyncTreeBuilder,
    queue: VecDeque<Pending>,
    totals: WalkProgress,
    last_report: Option<cmdr_fs::rt::time::Instant>,
}

impl<'a> SideWalk<'a> {
    fn new(
        side: SyncSide,
        (volume, root): (Arc<dyn Volume>, AppPathBuf),
        options: &'a CompareOptions,
        on_progress: &'a (dyn Fn(WalkProgress) + Sync),
    ) -> Self {
        Self {
            side,
            volume,
            root,
            options,
            on_progress,
            builder: SyncTreeBuilder::new(),
            queue: VecDeque::new(),
            totals: WalkProgress {
                side,
                folders: 0,
                files: 0,
                bytes: 0,
                unreadable: 0,
            },
            last_report: None,
        }
    }

    async fn run(mut self, reads: &Reads<'_>) -> Result<SyncTree, WalkError> {
        let root_node = self.volume.reached_node(&self.root).await;
        let listed = tokio::select! {
            biased;
            () = reads.cancel.cancelled() => return Err(WalkError::Cancelled),
            listed = list_folder(&self.volume, self.root.clone(), false, reads) => listed,
        };
        let entries = match listed.map_err(|error| WalkError::RootUnreadable { side: self.side, error })? {
            Listing::Entries(entries) => entries,
            // Not asked for the root: the person picked it.
            Listing::LinkShownAsFolder => Vec::new(),
        };
        let root = Pending {
            id: NodeId::ROOT,
            path: self.root.clone(),
            descent: Descent::root(root_node),
            ask_kind: false,
        };
        self.land(root, entries)?;

        let slots = listing_slots(self.volume.as_ref());
        let mut in_flight = FuturesUnordered::new();
        loop {
            while in_flight.len() < slots
                && let Some(next) = self.queue.pop_front()
            {
                let volume = Arc::clone(&self.volume);
                in_flight.push(async move {
                    let listed = list_folder(&volume, next.path.clone(), next.ask_kind, reads).await;
                    (next, listed)
                });
            }
            let landed = tokio::select! {
                biased;
                () = reads.cancel.cancelled() => return Err(WalkError::Cancelled),
                landed = in_flight.next() => landed,
            };
            let Some((folder, listed)) = landed else { break };
            match listed {
                Ok(Listing::Entries(entries)) => self.land(folder, entries)?,
                Ok(Listing::LinkShownAsFolder) => {
                    log::debug!(
                        "sync walk: {} is a link its listing showed as a folder; not entering it",
                        LogPrivate::dir_path(&folder.path)
                    );
                    self.unreadable(folder.id);
                }
                Err(error) => {
                    log::debug!(
                        "sync walk: can't list {}: {}",
                        LogPrivate::dir_path(&folder.path),
                        LogError(&error)
                    );
                    self.unreadable(folder.id);
                }
            }
            self.report(false);
        }
        // Only now: a phone finds out in any folder that it can't list all of it.
        if self.may_hold_more(reads).await? {
            self.builder.mark_may_hold_more();
        }
        self.report(true);
        Ok(self.builder.build())
    }

    /// Whether the side may hold more than its listings say, in a task of its own like them. One
    /// that goes silent hasn't said its listings are whole.
    async fn may_hold_more(&self, reads: &Reads<'_>) -> Result<bool, WalkError> {
        if self.volume.unlisted_files() > 0 {
            return Ok(true);
        }
        let volume = Arc::clone(&self.volume);
        let asked = reads.runtime.spawn(async move { volume.listings_end_early().await });
        let no_ticks = AtomicU64::new(0);
        tokio::select! {
            biased;
            () = reads.cancel.cancelled() => Err(WalkError::Cancelled),
            said = finish_unless_stalled(asked, &no_ticks, reads.stall_limit) => {
                Ok(!matches!(said, Some(Ok(false))))
            }
        }
    }

    /// Lands `folder`'s listing as its children in one call, and queues the
    /// subfolders the walk goes into next.
    fn land(&mut self, folder: Pending, entries: Vec<FileEntry>) -> Result<(), WalkError> {
        let marks_links = self.volume.backend_kind().listings_mark_links();
        // A share the OS mounted is a volume over a local path, whose rows call a link a folder
        // too: `entry_kind` proves one that leads back up its own path (#2224).
        let ask_kind = !marks_links || self.volume.local_path().is_some();
        let mut nodes = Vec::with_capacity(entries.len());
        // (position among `nodes`, the folder's path, its node as listed)
        let mut subfolders = Vec::new();
        let mut left_out = false;
        let on_disk = self.volume.local_path().is_some();
        let mut listed = ListedOnce::default();
        let mut unreached = Vec::new();
        for entry in entries {
            let Some(name) = self.kept_name(&entry) else {
                left_out = true;
                continue;
            };
            // A mounted share can list two items under one name, or one its own lookup misses: no
            // act on that row would meet the item (`cmdr_fs::listed_once`).
            let no_path = on_disk && (listed.repeats_text(&entry.name.wire()) || is_unstatted(&entry));
            let (node, listed_node) = sync_node(entry);
            if no_path {
                unreached.push(nodes.len());
            }
            match node.kind {
                NodeKind::Dir => {
                    self.totals.folders += 1;
                    if self.options.subfolders && !no_path {
                        subfolders.push((nodes.len(), name, listed_node));
                    }
                }
                NodeKind::File | NodeKind::Symlink => {
                    self.totals.files += 1;
                    self.totals.bytes += node.size.unwrap_or(0);
                }
            }
            nodes.push(node);
        }
        let ids = match self.builder.add_children(folder.id, nodes) {
            Ok(ids) => {
                if left_out {
                    self.builder.mark_left_out(folder.id);
                }
                ids
            }
            Err(TreeBuildError::TooLarge) => return Err(WalkError::TooLarge(self.side)),
            // A folder is queued once and lands once, so this is a walk bug;
            // logged rather than panicking mid-walk.
            Err(other) => {
                log::error!("sync walk: a folder's listing landed twice ({other:?})");
                return Ok(());
            }
        };
        for (_, id) in (ids.clone().enumerate()).filter(|(position, _)| unreached.binary_search(position).is_ok()) {
            self.builder.mark_unreached(id);
        }
        let mut subfolders = subfolders.into_iter().peekable();
        for (position, id) in ids.enumerate() {
            let Some((_, name, listed_node)) = subfolders.next_if(|(at, ..)| *at == position) else {
                continue;
            };
            let node = listed_node.and_then(|node| node.under(folder.descent.node().copied()));
            // Where a listing marks its links, a folder row is a real folder and
            // only the node check applies; where it can't (Samba), a folder with no
            // node is bounded by depth too.
            let descent = if marks_links {
                folder.descent.child_seen_through(node)
            } else {
                folder.descent.child(node)
            };
            let path = name.and_then(|name| folder.path.join(&name).ok());
            match (descent, path) {
                (Ok(descent), Some(path)) => self.queue.push_back(Pending {
                    id,
                    path,
                    descent,
                    ask_kind,
                }),
                (Err(refusal), _) => {
                    log::debug!(
                        "sync walk: not entering a folder in {} ({refusal:?})",
                        LogPrivate::dir_path(&folder.path)
                    );
                    self.unreadable(id);
                }
                (Ok(_), None) => self.unreadable(id),
            }
        }
        Ok(())
    }

    /// `entry`'s name as the walk would join it, or `None` when the walk leaves
    /// the entry out: OS junk, or a hidden entry the comparison skips. A row's name
    /// is one plain name by its type (`..` and `a/b` never reach a row), so no
    /// pair carries one. The inner `Option` is the joinable name.
    fn kept_name(&self, entry: &FileEntry) -> Option<Option<cmdr_fs::app_path::AppNameBuf>> {
        let is_folder = EntryKind::of(entry) == EntryKind::Directory;
        if OsJunkFiles::Skip.leaves_out_str(&entry.name.wire(), is_folder) {
            return None;
        }
        if entry.is_hidden && !self.options.include_hidden {
            return None;
        }
        let name = entry.name.as_app_name();
        Some(is_folder.then(|| name.to_owned()))
    }

    fn unreadable(&mut self, id: NodeId) {
        if self.builder.mark_unreadable(id).is_ok() {
            self.totals.unreadable += 1;
        }
    }

    fn report(&mut self, last: bool) {
        let now = cmdr_fs::rt::time::now();
        let due = self
            .last_report
            .is_none_or(|at| now.saturating_duration_since(at) >= PROGRESS_INTERVAL);
        if last || due {
            self.last_report = Some(now);
            (self.on_progress)(self.totals);
        }
    }
}

/// How many listings one side keeps in flight on `volume`: never more than the
/// walk's own budget, the volume's scan ceiling (ADB's eight), or the operations
/// it can run at once (MTP's one pipe: a second listing would only queue behind
/// the first, its stall clock running), and never fewer than one.
fn listing_slots(volume: &dyn Volume) -> usize {
    LISTINGS_PER_SIDE
        .min(volume.max_concurrent_scan_listings())
        .min(volume.max_concurrent_ops())
        .max(1)
}

/// Whether a listing of the disk couldn't look its own row up: a non-ASCII name with nothing known
/// about it (`cmdr-local`'s `minimal_row`).
fn is_unstatted(entry: &FileEntry) -> bool {
    !entry.name.wire().is_ascii() && !entry.is_directory && entry.size.is_none() && entry.modified_at.is_none()
}

/// What the walk keeps of one entry, plus the node a folder row names (the loop
/// guard's input).
fn sync_node(entry: FileEntry) -> (SyncNode, Option<cmdr_fs::entry::ListedNode>) {
    // `EntryKind::of`, ❌ never `is_directory`: a listing sets that on a link to a
    // folder, and the walk must keep such a link a leaf.
    let kind = match EntryKind::of(&entry) {
        EntryKind::File => NodeKind::File,
        EntryKind::Directory => NodeKind::Dir,
        EntryKind::Symlink => NodeKind::Symlink,
    };
    let node = SyncNode {
        name: entry.name.wire().into_owned(),
        kind,
        size: if kind == NodeKind::Dir { None } else { entry.size },
        mtime: entry.modified_at,
    };
    (node, entry.node_id)
}

/// What reading one folder found.
enum Listing {
    /// Its entries.
    Entries(Vec<FileEntry>),
    /// A stat says the folder row is a link: Samba lists a Unix symlink as the
    /// folder it points to. The walk never enters one, so no run acts through it.
    LinkShownAsFolder,
}

/// Lists `path` in its own task on the host's runtime, giving up once it has gone
/// `reads.stall_limit` without an answer or a progress tick. With `ask_kind`
/// (a volume whose listings may not mark links), a stat asks first whether the
/// folder row is really a link, as a delete walker does before it descends
/// (`BackendKind::listings_mark_links`).
///
/// ❌ Never a timeout around the listing future itself: giving up drops only the
/// join handle, which DETACHES the task, and `cancel` asks it to stop at its next
/// round trip. Dropping the future mid-round-trip abandons an MTP transaction and
/// wedges the phone (`crates/cmdr-fs/src/deadline/CLAUDE.md`).
async fn list_folder(
    volume: &Arc<dyn Volume>,
    path: AppPathBuf,
    ask_kind: bool,
    reads: &Reads<'_>,
) -> Result<Listing, VolumeError> {
    let ticks = Arc::new(AtomicU64::new(0));
    let token = reads.cancel.child_token();
    let listing = reads.runtime.spawn({
        let volume = Arc::clone(volume);
        let ticks = Arc::clone(&ticks);
        let token = token.clone();
        async move {
            if ask_kind && volume.entry_kind(&path).await? == EntryKind::Symlink {
                return Ok(Listing::LinkShownAsFolder);
            }
            let tick = |_: ListingProgress| {
                ticks.fetch_add(1, Ordering::Relaxed);
            };
            volume
                .list_directory_with_cancel(&path, Some(&tick), Some(&token))
                .await
                .map(Listing::Entries)
        }
    });
    match finish_unless_stalled(listing, &ticks, reads.stall_limit).await {
        Some(Ok(listed)) => listed,
        Some(Err(join_error)) => Err(VolumeError::IoError {
            message: format!("listing task ended early: {join_error}").into(),
            raw_os_error: None,
        }),
        None => {
            token.cancel();
            Err(VolumeError::ConnectionTimeout("listing went silent".into()))
        }
    }
}

/// Waits on `task` until it ends, or until `ticks` stays still for `limit`
/// (`None`). Only ever borrows the handle, so giving up detaches the task.
async fn finish_unless_stalled<T>(
    mut task: cmdr_fs::rt::JoinHandle<T>,
    ticks: &AtomicU64,
    limit: Duration,
) -> Option<Result<T, cmdr_fs::rt::JoinError>> {
    let mut seen = ticks.load(Ordering::Relaxed);
    let mut quiet = Duration::ZERO;
    loop {
        let slice = STALL_POLL.min(limit.saturating_sub(quiet));
        if slice.is_zero() {
            return None;
        }
        if let Ok(joined) = cmdr_fs::rt::time::timeout(slice, &mut task).await {
            return Some(joined);
        }
        let now = ticks.load(Ordering::Relaxed);
        if now == seen {
            quiet += slice;
        } else {
            seen = now;
            quiet = Duration::ZERO;
        }
    }
}

#[cfg(test)]
#[path = "walk_test.rs"]
mod walk_test;
