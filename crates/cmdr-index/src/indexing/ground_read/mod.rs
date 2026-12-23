//! Reading ground the index doesn't cover, for somebody who wants the answer and not the index.
//!
//! `read/coverage.rs` says which folders under a scope nothing has listed. A cover walk
//! (`lifecycle/cover/`) lists them INTO the index; this lists them for its caller and leaves no trace:
//! no database, no writer, no claim on the ground, no watcher. A search takes this one, so looking for
//! something never puts a folder's names on disk.
//!
//! The reading itself is the cover walk's: the guarded local walker under the same policy
//! (`scanner/ground_visitor.rs`), and the `Volume` listings under the same pacing and disconnect rules
//! (`network_scanner/ground_read.rs`). What differs is where an entry goes, which is [`GroundSink`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::pluralize::{pluralize, pluralize_with};
use cmdr_fs::volume::Volume;
use tokio_util::sync::CancellationToken;

use crate::indexing::IndexPathSpace;
use crate::indexing::hold::{HoldKind, VolumeWork};
use crate::indexing::host::runtime;
use crate::indexing::lifecycle::cover::{NoCoverContext, WalkableVolume, walkable_volume};
use crate::indexing::lifecycle::state;
use crate::indexing::metadata::extract_metadata;
use crate::indexing::network_scanner::scan_pace::ScanPacer;
use crate::indexing::network_scanner::{self, stat_one_directory};
use crate::indexing::paths::app_text;
use crate::indexing::scanner::{self, CoveredEntry, WalkHeartbeat};
use crate::indexing::store::UnreadableCause;

mod sink;
pub(in crate::indexing) use sink::GroundSink;

/// How many batches may sit between the read and its consumer. Bounded, so a consumer that falls behind
/// slows the read rather than growing a queue the size of the tree.
const BATCH_QUEUE_DEPTH: usize = 8;

/// One folder to read, and everything in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundRoot {
    /// Its absolute path, as a [`coverage`](crate::Index::coverage) answer names it.
    pub path: String,
    /// The caller knows this folder's own row already, so the read doesn't spend a round trip asking
    /// about it: [`GroundBatch::roots`] names it with no entry.
    pub known: bool,
}

/// One entry a read found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundEntry {
    /// Its number in this read. They ascend from 1 in the order entries arrive, and a folder's is
    /// always below everything in it.
    pub id: i64,
    /// The number of the folder it's in: another entry's, or one of [`GroundBatch::roots`].
    pub parent: i64,
    /// Another name for a file this read already counted, on a volume where that can be told. A
    /// folder's size counts such a file once.
    pub repeats_a_hardlink: bool,
    /// What a listing shows for it.
    pub entry: CoveredEntry,
}

/// A root the read has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundRootSeen {
    /// The root, as it was asked for.
    pub path: String,
    /// Its number, in the same sequence as [`GroundEntry::id`].
    pub id: i64,
    /// Its own entry, or `None` for a [`known`](GroundRoot::known) one.
    pub entry: Option<CoveredEntry>,
}

/// What a read found since its last batch. Everything in one batch is later than everything in the one
/// before it.
#[derive(Debug, Default)]
pub struct GroundBatch {
    /// Roots whose reading starts here. Each comes before anything in it.
    pub roots: Vec<GroundRootSeen>,
    /// Entries, in id order.
    pub entries: Vec<GroundEntry>,
    /// Folders (entries and roots) whose whole listing has now arrived.
    pub listed: Vec<i64>,
    /// Folders the read couldn't or wouldn't look into, by number and path, and why.
    pub unread: Vec<(i64, String, UnreadableCause)>,
}

/// How a read ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroundOutcome {
    /// It got to the end of every root, or was told no about one by a volume that was there. `false`
    /// when somebody stopped it or the volume went away, so what it found is only part of it.
    pub finished: bool,
    /// It gave up on ground it had started, so what it found is a lower bound even when it finished.
    pub abandoned_ground: bool,
    /// Roots that couldn't be opened while the volume stayed there.
    pub failed_roots: Vec<String>,
}

/// A read in progress. Take batches until [`next_batch`](Self::next_batch) says `None`, then
/// [`finish`](Self::finish).
///
/// Nobody else gets what it finds, so dropping it stops it, at its next batch.
pub struct GroundRead {
    batches: Receiver<GroundBatch>,
    thread: JoinHandle<GroundOutcome>,
    heartbeat: WalkHeartbeat,
}

impl GroundRead {
    /// The next batch, blocking until there is one. `None` once the read has ended, for whatever reason.
    pub fn next_batch(&self) -> Option<GroundBatch> {
        self.batches.recv().ok()
    }

    /// How many folders the read has STARTED listing, as a counter it keeps writing to: what "still
    /// working" is measured by while a batch fills.
    pub fn dirs_scanned_counter(&self) -> Arc<AtomicU64> {
        self.heartbeat.dirs_scanned_counter()
    }

    /// The folder it started listing most recently. Indicative: it lists several at once.
    pub fn current_dir_slot(&self) -> Arc<Mutex<Option<String>>> {
        self.heartbeat.current_dir_slot()
    }

    /// Wait for the read to end, and say how it did.
    pub fn finish(self) -> GroundOutcome {
        let Self { batches, thread, .. } = self;
        drop(batches);
        thread.join().unwrap_or_default()
    }
}

/// What a read runs in.
struct GroundContext {
    volume_id: String,
    space: IndexPathSpace,
    source: GroundSource,
    /// Stops the read, and holds the volume while it reads the drive.
    work: VolumeWork,
    /// Takes the read off [`UNINDEXED_READS`] when it ends.
    _listed: Option<UnindexedRead>,
}

/// Which way a volume is read: the cover walk's one branch by kind (`lifecycle/cover/ground.rs`).
enum GroundSource {
    Local,
    ViaTrait { volume: Arc<dyn Volume>, pacer: ScanPacer },
}

/// Start reading `roots`, in order. No root may be inside another.
pub(crate) fn start(
    volume_id: &str,
    roots: Vec<GroundRoot>,
    caller: &CancellationToken,
) -> Result<GroundRead, NoCoverContext> {
    let context = context_for(volume_id, caller)?;
    let heartbeat = WalkHeartbeat::new();
    let (sender, batches) = sync_channel(BATCH_QUEUE_DEPTH);
    let sink = Arc::new(GroundSink::new(sender, context.work.cancel.clone()));
    let pulse = heartbeat.clone();
    let thread = std::thread::Builder::new()
        .name("index-read-ground".into())
        .spawn(move || {
            // Somebody is waiting on this, but they're waiting on the UI more.
            cmdr_fs::thread_qos::set_current_thread_qos(cmdr_fs::thread_qos::QosClass::Utility);
            read(&context, &roots, &sink, &pulse)
        })
        .map_err(|e| NoCoverContext::Failed(format!("no thread to read with: {e}")))?;
    Ok(GroundRead {
        batches,
        thread,
        heartbeat,
    })
}

/// How `volume_id` is read, and the work that lets a stop reach the read.
///
/// ❌ Unlike a cover walk's, this never stands an index up, and an index paused for disk space is no
/// obstacle. A volume in the middle of a full scan is still refused: that scan is listing the same
/// ground, and a share would serve the two of them half as fast each.
fn context_for(volume_id: &str, caller: &CancellationToken) -> Result<GroundContext, NoCoverContext> {
    if let Some((kind, space, work)) = state::ground_context_for(volume_id, caller) {
        return Ok(GroundContext {
            volume_id: volume_id.to_string(),
            source: source_of(volume_id, kind.is_trait_scanned())?,
            space,
            work,
            _listed: None,
        });
    }
    if state::is_active(volume_id) {
        return Err(NoCoverContext::ScanInProgress);
    }
    let volume = walkable_volume(volume_id)?;
    let (work, listed) = unindexed_work(volume_id, &volume, caller);
    Ok(GroundContext {
        volume_id: volume_id.to_string(),
        source: source_of(volume_id, volume.kind.is_trait_scanned())?,
        space: IndexPathSpace::for_volume(volume.kind, &volume.root, volume.inodes_trustworthy),
        work,
        _listed: Some(listed),
    })
}

fn source_of(volume_id: &str, via_trait: bool) -> Result<GroundSource, NoCoverContext> {
    if !via_trait {
        return Ok(GroundSource::Local);
    }
    let volume = crate::indexing::host::volumes::current()
        .get(volume_id)
        .ok_or(NoCoverContext::NotMounted)?;
    let pacer = ScanPacer::for_volume(volume_id.to_string(), volume.as_ref());
    Ok(GroundSource::ViaTrait { volume, pacer })
}

// ── Reads of a volume with no index ──────────────────────────────────

/// The reads running on volumes with no index instance, whose stop signal nothing else holds. An
/// indexed volume's read hangs off the instance instead.
static UNINDEXED_READS: LazyLock<Mutex<HashMap<u64, (String, CancellationToken)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_READ: AtomicU64 = AtomicU64::new(0);

/// One read's entry in [`UNINDEXED_READS`], for as long as it runs.
struct UnindexedRead(u64);

impl Drop for UnindexedRead {
    fn drop(&mut self) {
        UNINDEXED_READS.lock_ignore_poison().remove(&self.0);
    }
}

/// Stop every read of `volume_id` that no index instance would stop. For a volume about to be unmounted;
/// its hold is what says when they've let go.
pub(in crate::indexing) fn stop_unindexed_reads(volume_id: &str) {
    for (volume, cancel) in UNINDEXED_READS.lock_ignore_poison().values() {
        if volume == volume_id {
            cancel.cancel();
        }
    }
}

/// A stake in a volume nothing has indexed: a generation of its own, so an eject waits for the read's
/// last `readdir` as it waits for an index's, and a drive that's gone never holds one up.
fn unindexed_work(volume_id: &str, volume: &WalkableVolume, caller: &CancellationToken) -> (VolumeWork, UnindexedRead) {
    // Only a local drive has a mount to name; the rest are never waited on by it.
    let identity = if volume.kind.uses_local_scanner() {
        app_text::native_root(&volume.root)
            .and_then(|root| crate::indexing::host::volumes::current().mount_identity(&root))
    } else {
        None
    };
    let root = VolumeWork::take(volume_id, identity);
    let work = VolumeWork::linked(caller, &root, HoldKind::SearchCover);
    let read = NEXT_READ.fetch_add(1, Ordering::Relaxed);
    UNINDEXED_READS
        .lock_ignore_poison()
        .insert(read, (volume_id.to_string(), work.cancel.clone()));
    (work, UnindexedRead(read))
}

// ── The read ─────────────────────────────────────────────────────────

/// What one root's reading came to.
pub(in crate::indexing) enum RootRead {
    /// Read to its end. Folders in it may still have been refused.
    Done,
    /// Somebody stopped the read.
    Stopped,
    /// The volume was there, and this root wouldn't open.
    Refused,
    /// The volume went away, so nothing after this root is worth asking for.
    VolumeGone,
}

fn read(
    context: &GroundContext,
    roots: &[GroundRoot],
    sink: &Arc<GroundSink>,
    heartbeat: &WalkHeartbeat,
) -> GroundOutcome {
    let started = std::time::Instant::now();
    if let GroundSource::ViaTrait { volume, .. } = &context.source {
        runtime::block_on(volume.begin_scan_session());
    }
    let mut outcome = read_roots(context, roots, sink, heartbeat);
    if let GroundSource::ViaTrait { volume, .. } = &context.source {
        runtime::block_on(volume.end_scan_session());
    }
    sink.finish();
    outcome.abandoned_ground = heartbeat.abandoned_count() > 0;
    log::debug!(
        "Ground read: {} under {} on '{}'{} in {:.1?}",
        pluralize_with(sink.entries_found(), "entry", "entries"),
        pluralize(roots.len() as u64, "root"),
        context.volume_id,
        if outcome.finished { "" } else { " (cut short)" },
        started.elapsed(),
    );
    outcome
}

/// ❌ No early return past [`read`]'s session calls: this is its own function so none can be written.
fn read_roots(
    context: &GroundContext,
    roots: &[GroundRoot],
    sink: &Arc<GroundSink>,
    heartbeat: &WalkHeartbeat,
) -> GroundOutcome {
    let mut outcome = GroundOutcome::default();
    for root in roots {
        if context.work.cancel.is_cancelled() {
            return outcome;
        }
        match read_root(context, root, sink, heartbeat) {
            RootRead::Done => {}
            RootRead::Refused => outcome.failed_roots.push(root.path.clone()),
            RootRead::Stopped | RootRead::VolumeGone => return outcome,
        }
    }
    outcome.finished = true;
    outcome
}

fn read_root(
    context: &GroundContext,
    root: &GroundRoot,
    sink: &Arc<GroundSink>,
    heartbeat: &WalkHeartbeat,
) -> RootRead {
    // The volume's own ground, or nothing of it: a path that isn't on it would be read as if it were.
    let Some(place) = context.space.index_relative(&context.space.absolute(&root.path)) else {
        return RootRead::Refused;
    };
    // A volume's own root is there as long as the volume is, and some backends have nothing to say of it.
    let entry = if root.known || place == "/" {
        None
    } else {
        let Some(entry) = stat_root(context, &root.path) else {
            log::debug!(
                "Ground read: {} isn't a folder to read",
                LogPrivate::dir_path(&root.path)
            );
            return RootRead::Refused;
        };
        Some(entry)
    };
    match &context.source {
        GroundSource::Local => {
            let Some(path) = app_text::local_path(&root.path) else {
                return RootRead::Refused;
            };
            let id = sink.root(&root.path, entry);
            scanner::read_ground(&path, id, &context.space, &context.work, sink, heartbeat)
        }
        GroundSource::ViaTrait { volume, pacer } => {
            let Some(path) = app_text::app_path_of(&root.path) else {
                return RootRead::Refused;
            };
            let id = sink.root(&root.path, entry);
            let read = network_scanner::read_ground(
                Arc::clone(volume),
                path.into_owned(),
                id,
                sink,
                &context.work.cancel,
                pacer,
                heartbeat,
            );
            match runtime::block_on(read) {
                Ok(end) => end,
                Err(e) => {
                    log::warn!(
                        "Ground read: couldn't read {}: {}",
                        LogPrivate::dir_path(&root.path),
                        LogError(&e)
                    );
                    if e.is_terminal_disconnect() {
                        RootRead::VolumeGone
                    } else {
                        RootRead::Refused
                    }
                }
            }
        }
    }
}

/// The entry a listing would show for a root, or `None` when it isn't a folder the read may enter:
/// gone, unreadable, or a link, whose contents belong to another place.
fn stat_root(context: &GroundContext, path: &str) -> Option<CoveredEntry> {
    let (native, modified_at) = match &context.source {
        GroundSource::Local => {
            let native = app_text::local_path(path)?.into_owned();
            let stat = cmdr_fs::dir_read::lstat_listed(&native).ok()?;
            if !stat.metadata().is_dir() {
                return None;
            }
            (native, extract_metadata(&stat, true, false).modified_at)
        }
        GroundSource::ViaTrait { volume, .. } => {
            let place = app_text::app_path_of(path)?.into_owned();
            let entry = runtime::block_on(stat_one_directory(Arc::clone(volume), place))?;
            (app_text::carried_path(path), entry.modified_at)
        }
    };
    Some(CoveredEntry {
        path: native,
        is_directory: true,
        is_symlink: false,
        logical_size: None,
        physical_size: None,
        modified_at,
    })
}

#[cfg(test)]
mod tests;
