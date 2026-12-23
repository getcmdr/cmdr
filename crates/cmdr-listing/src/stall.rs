//! Listing reads that stop answering: the stall watch, the background retries,
//! and the per-volume bound on reads stuck in the kernel.
//!
//! A read on a network mount whose server went silent blocks in the kernel until
//! the server answers again, holding a blocking-pool thread the whole time. This
//! module turns that silence into a state the pane can show (`listing-stalled`),
//! keeps the listing alive until the volume answers, and caps how many such
//! threads one volume can pin. Why each rule is what it is: `DETAILS.md` §
//! "Stalled listings".

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::rt::Runtime;
use crate::rt::time::Instant;
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::foreign_path::{Listed, list_as_stored};
use crate::host::MountTable;
use crate::listing_id::ListingId;
use crate::stalled_on::StalledOn;
use cmdr_fs::cloud_files::OnlineOnlyFile;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::friendly_error::{ErrorCategory, listing_error_at};
use cmdr_fs::volume::{BackendKind, ListingPhase, ListingProgress, RoutedKind, Volume, VolumeError, VolumeId};

/// When a listing counts as stalled, and how it retries once it has.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StallPolicy {
    /// How long a read may go without a new entry before the listing reports it stalled.
    pub stall_after: Duration,
    /// The wait before the first background attempt, doubling per attempt.
    pub first_backoff: Duration,
    /// The longest wait between two background attempts.
    pub max_backoff: Duration,
}

impl StallPolicy {
    /// 8 s clears the 0.3–6 s a busy NAS holds a single request for (`listing_done_level`),
    /// so a slow answer never reads as a dead server.
    pub(crate) const PRODUCTION: StallPolicy = StallPolicy {
        stall_after: Duration::from_secs(8),
        first_backoff: Duration::from_secs(2),
        max_backoff: Duration::from_secs(30),
    };
}

/// How many listing reads may be in flight at once on a volume that has a hung one.
///
/// Each one can pin a blocking thread until the kernel lets go. Four leaves room for
/// a stalled listing's two reads plus a user's Retry while the old ones still hang.
pub(crate) const MAX_READS_ON_A_HUNG_VOLUME: usize = 4;

/// How soon a listing waiting on a cloud-only file says so: the viewer's one second
/// (`PULL_BAR_DELAY_MS`), so a small file that downloads at once never flashes the notice,
/// and a big one says it's downloading long before the ordinary stall window would
/// (getcmdr/cmdr#1934).
pub(crate) const CLOUD_DOWNLOAD_NOTICE_AFTER: Duration = Duration::from_secs(1);

/// How many reads one listing keeps in flight once it has stalled, on a volume
/// whose reads block in the kernel: the stuck one, plus one fresh probe that can
/// answer the moment the server is back, even if the stuck one stays stuck.
const MAX_READS_PER_STALLED_LISTING: usize = 2;

// ============================================================================
// The per-volume registry of reads
// ============================================================================

// DEFAULT-OK: a read that was just filed is neither through the gate nor hung,
// which is exactly the zero value. It claims nothing about the disk.
#[derive(Clone, Copy, Default)]
struct ReadState {
    /// Let through the gate, so it's (or will be) holding a thread.
    admitted: bool,
    /// Its listing saw it go `stall_after` without a new entry.
    hung: bool,
}

/// Every volume's listing reads, and which of them are hung.
///
/// One per engine (`Inner::stall_watch`); a test makes its own.
pub(crate) struct HungReads {
    /// Reads by gate key ([`gate_key_for`]).
    gates: Mutex<HashMap<String, HashMap<u64, ReadState>>>,
    /// Pinged whenever a read leaves or stops being hung, which can open the gate.
    loosened: Notify,
    next_id: AtomicU64,
}

impl HungReads {
    pub(crate) fn new() -> Self {
        Self {
            gates: Mutex::new(HashMap::new()),
            loosened: Notify::new(),
            next_id: AtomicU64::new(0),
        }
    }

    /// Files a read that hasn't started yet. Its slot goes when the returned guard drops.
    pub(crate) fn register(self: &Arc<Self>, gate_key: &str) -> ReadSlot {
        let read_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.gates
            .lock_ignore_poison()
            .entry(gate_key.to_string())
            .or_default()
            .insert(read_id, ReadState::default());
        ReadSlot {
            reads: Arc::clone(self),
            gate_key: gate_key.to_string(),
            read_id,
        }
    }

    /// Waits until `slot`'s read may start: at once on a volume with no hung read,
    /// else once fewer than `MAX_READS_ON_A_HUNG_VOLUME` are in flight. Waits as a
    /// future, never a thread. `false` when `cancel` fired first.
    async fn admit(&self, slot: &ReadSlot, cancel: &CancellationToken) -> bool {
        loop {
            // Armed BEFORE the check, so a release between the check and the await
            // still wakes us.
            let loosened = self.loosened.notified();
            tokio::pin!(loosened);
            loosened.as_mut().enable();
            {
                let mut gates = self.gates.lock_ignore_poison();
                let Some(reads) = gates.get_mut(&slot.gate_key) else {
                    return false;
                };
                let any_hung = reads.values().any(|r| r.admitted && r.hung);
                let admitted = reads.values().filter(|r| r.admitted).count();
                if !any_hung || admitted < MAX_READS_ON_A_HUNG_VOLUME {
                    if let Some(read) = reads.get_mut(&slot.read_id) {
                        read.admitted = true;
                    }
                    return true;
                }
            }
            tokio::select! {
                () = cancel.cancelled() => return false,
                () = &mut loosened => {}
            }
        }
    }

    pub(crate) fn set_hung(&self, gate_key: &str, read_id: u64, hung: bool) {
        let changed = {
            let mut gates = self.gates.lock_ignore_poison();
            match gates.get_mut(gate_key).and_then(|reads| reads.get_mut(&read_id)) {
                Some(read) if read.hung != hung => {
                    read.hung = hung;
                    true
                }
                _ => false,
            }
        };
        if changed && !hung {
            self.loosened.notify_waiters();
        }
    }

    fn release(&self, gate_key: &str, read_id: u64) {
        {
            let mut gates = self.gates.lock_ignore_poison();
            if let Some(reads) = gates.get_mut(gate_key) {
                reads.remove(&read_id);
                if reads.is_empty() {
                    gates.remove(gate_key);
                }
            }
        }
        self.loosened.notify_waiters();
    }
}

/// A read's place in `HungReads`. Lives in the read's task, so the slot frees when
/// the kernel lets go of the read, not when the listing that asked moves on.
pub(crate) struct ReadSlot {
    reads: Arc<HungReads>,
    /// What the read counts against ([`gate_key_for`]): not always a volume's id, so ❌ never
    /// a `VolumeId`.
    gate_key: String,
    read_id: u64,
}

impl ReadSlot {
    /// What [`HungReads::set_hung`] knows this read by.
    pub(crate) fn id(&self) -> u64 {
        self.read_id
    }

    /// [`HungReads::admit`] for this slot.
    pub(crate) async fn admitted(&self, cancel: &CancellationToken) -> bool {
        self.reads.admit(self, cancel).await
    }
}

impl Drop for ReadSlot {
    fn drop(&mut self) {
        self.reads.release(&self.gate_key, self.read_id);
    }
}

/// What a listing needs to watch its reads: the policy and the shared registry.
#[derive(Clone)]
pub(crate) struct StallWatch {
    pub policy: StallPolicy,
    pub reads: Arc<HungReads>,
}

/// How long a listing has heard nothing from its volume, and whether its pane knows.
/// One per listing: the question which volume serves the path and the read after it
/// share it, so the pane never waits for both in turn.
pub(crate) struct Silence {
    since: Instant,
    /// What the listing said it waits on, once it has.
    pub(crate) stalled_on: Option<StalledOn>,
}

impl Silence {
    pub(crate) fn from_now() -> Self {
        Self {
            since: crate::rt::time::now(),
            stalled_on: None,
        }
    }

    /// The volume answered, so the silence starts over.
    pub(crate) fn heard(&mut self) {
        self.since = crate::rt::time::now();
    }

    /// When it has gone on for long enough to call it a stall.
    pub(crate) fn stalls_at(&self, policy: &StallPolicy) -> Instant {
        self.since + policy.stall_after
    }
}

// ============================================================================
// The listing loop
// ============================================================================

/// How a listing's read ended.
pub(crate) enum ReadOutcome {
    Listed(Listed),
    Refused(VolumeError),
    Cancelled,
}

/// The most entries any of a listing's reads has reported, the phase it last
/// reported, and when either last moved.
struct Beat {
    best: AtomicUsize,
    phase: Mutex<Option<ListingPhase>>,
    last_moved: Mutex<Instant>,
    moved: Notify,
}

impl Beat {
    fn quiet_since(since: Instant) -> Self {
        Self {
            best: AtomicUsize::new(0),
            phase: Mutex::new(None),
            last_moved: Mutex::new(since),
            moved: Notify::new(),
        }
    }

    /// A count that only repeats isn't movement: a local read stuck on one `stat`
    /// reports the same number every tick. A phase that changed is: an index load
    /// enumerates nothing for seconds, and its bytes arriving are the read
    /// answering.
    fn report(&self, progress: &ListingProgress) {
        let entries = progress.entries();
        let grew = entries > self.best.fetch_max(entries, Ordering::Relaxed);
        let phase_moved = progress.phase.is_some() && {
            let mut last = self.phase.lock_ignore_poison();
            std::mem::replace(&mut *last, progress.phase) != progress.phase
        };
        if grew || phase_moved {
            *self.last_moved.lock_ignore_poison() = crate::rt::time::now();
            self.moved.notify_one();
        }
    }

    fn last_moved(&self) -> Instant {
        *self.last_moved.lock_ignore_poison()
    }
}

struct Backoff {
    next: Duration,
    max: Duration,
}

impl Backoff {
    fn new(policy: &StallPolicy) -> Self {
        Self {
            next: policy.first_backoff,
            max: policy.max_backoff,
        }
    }

    fn step(&mut self) -> Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(self.max);
        wait
    }
}

struct Attempt {
    started: Instant,
    hung: bool,
}

type AttemptFuture = Pin<Box<dyn Future<Output = (u64, Result<Listed, VolumeError>)> + Send>>;

/// Who's asking, and where to report: what every attempt of one listing shares.
///
/// Reports go through plain callbacks, ❌ never `streaming::ListingEventSink`: the
/// streaming listing calls in here, so naming its sink would weld the two modules
/// into a cycle (`module-cycles`).
pub(crate) struct ListingRead<'a> {
    /// Where each read's task runs.
    pub runtime: &'a Runtime,
    /// What a stalled folder is mounted on.
    pub mounts: &'a Arc<dyn MountTable>,
    /// The read went `stall_after` without a new entry, with what it waits on.
    pub on_stalled: &'a (dyn Fn(StalledOn, Option<&OnlineOnlyFile>) + Sync),
    /// A read's running tally, for the pane's "Loaded N files…" line and any
    /// phase it shows before the first entry.
    pub on_progress: Arc<dyn Fn(ListingProgress) + Send + Sync>,
    pub listing_id: &'a ListingId,
    pub volume_id: &'a VolumeId,
    /// What the hung-volume gate counts this read against: the volume that would hang
    /// with it. `volume_id` for an ordinary folder; the archive for a read inside one,
    /// which blocks on that one file, never on its drive ([`gate_key_for`]).
    pub gate_key: &'a str,
    pub volume: &'a Arc<dyn Volume>,
    pub path: &'a AppPath,
    /// The cloud-only file the read waits on (`stalled_on::cloud_file_behind`), asked before
    /// it starts. Its read blocks for the whole download, so the listing says so after
    /// [`CLOUD_DOWNLOAD_NOTICE_AFTER`] and keeps ONE read on it: no retry stacks another
    /// blocked read on the file, and its provider's late refusal is the answer.
    pub cloud_file: Option<OnlineOnlyFile>,
    pub cancel: &'a CancellationToken,
}

/// The key the hung-volume gate counts a listing's reads against. A read inside an
/// archive blocks on that one file (a large cloud-only zip downloads for minutes, and a
/// read of it blocks the whole time), not on the drive it sits on, so its hang is the
/// archive's: counted against the drive, a few tries into the zip held every other folder
/// on the drive, the way back out included, until the download ended (getcmdr/cmdr#1934).
/// Every other read is its volume's.
pub(crate) fn gate_key_for(volume_id: &VolumeId, routed: Option<RoutedKind>, volume: &dyn Volume) -> String {
    match routed {
        Some(RoutedKind::Archive | RoutedKind::ArchiveInSnapshot | RoutedKind::NestedArchive) => {
            format!("{volume_id}\u{0}{}", volume.root().wire())
        }
        Some(RoutedKind::GitPortal | RoutedKind::Restic) | None => volume_id.to_string(),
    }
}

/// The key the gate counts the question which volume serves `path` against. A hung one says
/// only that the server is silent about this container: counted against the drive, a few tries
/// into it held every other folder on the server, the way back out included, for as long as
/// the questions hung. Apart from the archive's own reads too ([`gate_key_for`]), since a big
/// cloud-only file that's downloading still answers what it is.
pub(crate) fn question_key_for(volume_id: &VolumeId, path: &AppPath) -> String {
    format!("{volume_id}\u{0}?{}", path.wire())
}

/// Reads `path` until the volume answers, reporting a stall the moment the read
/// goes `stall_after` without a new entry.
///
/// Until the first stall this is one read, raced against `cancel`, exactly as
/// before. After it, the listing waits on: a stuck read's refusal is stale (it
/// spent the outage in the kernel), so it asks again at once, unless it's a verdict
/// on an archive's contents ([`VolumeError::is_archive_verdict`]); a prompt transient
/// refusal is retried with backoff; a prompt lasting refusal is the answer. On a
/// volume whose reads block in the kernel, one fresh probe runs beside the stuck
/// read, since the stuck one can stay stuck after the server is back. A read that moved
/// clears the stall, and a refusal after that reports it again while the retries wait.
///
/// `silence` is the listing's so far: what the route question left of the wait
/// (`route_question.rs`), and whether the pane already shows the stall. It comes back
/// telling whether this read stalled.
///
/// ❌ Never aborts a read: a cancel or a winning sibling detaches it, and it runs
/// to its own end (an MTP transaction dropped mid-flight wedges the phone).
pub(crate) async fn read_until_answered(
    read: ListingRead<'_>,
    silence: &mut Silence,
    watch: &StallWatch,
) -> ReadOutcome {
    let policy = watch.policy;
    let downloading = read.cloud_file.is_some();
    let stall_after = if downloading {
        policy.stall_after.min(CLOUD_DOWNLOAD_NOTICE_AFTER)
    } else {
        policy.stall_after
    };
    let beat = Arc::new(Beat::quiet_since(silence.since));
    let probes = read.volume.backend_kind() == BackendKind::Local && !downloading;
    let mut backoff = Backoff::new(&policy);
    let mut in_flight: FuturesUnordered<AttemptFuture> = FuturesUnordered::new();
    let mut attempts: HashMap<u64, Attempt> = HashMap::new();
    let mut stalled = false;
    let mut ever_stalled = silence.stalled_on.is_some();
    let mut next_attempt_at: Option<Instant> = None;
    // Every attempt's stop signal: the listing's own cancel, plus this function
    // returning. A read still waiting at the gate when a sibling answers would
    // otherwise start later for nobody.
    let attempts_cancel = read.cancel.child_token();
    let _stop_attempts_on_return = attempts_cancel.clone().drop_guard();

    let spawn_attempt =
        |in_flight: &mut FuturesUnordered<AttemptFuture>, attempts: &mut HashMap<u64, Attempt>, started: Instant| {
            let slot = watch.reads.register(read.gate_key);
            attempts.insert(slot.read_id, Attempt { started, hung: false });
            in_flight.push(spawn_read(&read, slot, Arc::clone(&beat), attempts_cancel.clone()));
        };
    spawn_attempt(&mut in_flight, &mut attempts, silence.since);

    loop {
        // The volume moved after a stall, which took the notice off the pane, and then the
        // last read was refused: nothing reads until the next retry, and a refused retry
        // never goes quiet for `stall_after`, so without this the pane kept the last
        // progress it heard for as long as the volume was gone.
        if let Some(on) = silence.stalled_on
            && !stalled
            && attempts.is_empty()
        {
            stalled = true;
            (read.on_stalled)(on, read.cloud_file.as_ref());
        }
        let last_moved = beat.last_moved();
        let stall_check = attempts
            .values()
            .filter(|a| !a.hung)
            .map(|a| a.started.max(last_moved) + stall_after)
            .min();
        let max_in_flight = if ever_stalled && probes {
            MAX_READS_PER_STALLED_LISTING
        } else {
            1
        };
        let may_start = in_flight.len() < max_in_flight;

        tokio::select! {
            biased;
            () = read.cancel.cancelled() => return ReadOutcome::Cancelled,
            Some((read_id, result)) = in_flight.next() => {
                let was_hung = attempts.remove(&read_id).is_some_and(|a| a.hung);
                let error = match result {
                    Ok(listed) => return ReadOutcome::Listed(listed),
                    Err(error) => error,
                };
                // A cloud download's refusal is its provider's answer (offline, signed out),
                // ❌ never a stale one to ask again: asking would block on the file anew.
                // Neither is a verdict on what an archive holds: only a read that got
                // through the archive can give one, so asking again just reads it all once more.
                if !ever_stalled
                    || downloading
                    || error.is_archive_verdict()
                    || !(was_hung || is_transient(&error, read.path))
                {
                    return ReadOutcome::Refused(error);
                }
                log::debug!(
                    "listing {} on volume {}: a {} read answered {}, asking again",
                    read.listing_id,
                    read.volume_id,
                    if was_hung { "stuck" } else { "retried" },
                    LogError(&error),
                );
                let wait = if was_hung { Duration::ZERO } else { backoff.step() };
                next_attempt_at = Some(next_attempt_at.map_or(crate::rt::time::now() + wait, |at| at.min(crate::rt::time::now() + wait)));
            }
            () = beat.moved.notified() => {
                // The volume answered: nothing is hung any more, and the pane's
                // progress line has already replaced the stalled notice.
                for (read_id, attempt) in attempts.iter_mut().filter(|(_, a)| a.hung) {
                    attempt.hung = false;
                    watch.reads.set_hung(read.gate_key, *read_id, false);
                }
                stalled = false;
            }
            () = sleep_until_opt(stall_check), if stall_check.is_some() => {
                let now = crate::rt::time::now();
                let last_moved = beat.last_moved();
                for (read_id, attempt) in attempts.iter_mut().filter(|(_, a)| !a.hung) {
                    if now >= attempt.started.max(last_moved) + stall_after {
                        attempt.hung = true;
                        watch.reads.set_hung(read.gate_key, *read_id, true);
                    }
                }
                if !stalled && !attempts.is_empty() && attempts.values().all(|a| a.hung) {
                    stalled = true;
                    ever_stalled = true;
                    log::warn!(
                        "listing {} on volume {} stalled: no answer for {:?}, still trying",
                        read.listing_id,
                        read.volume_id,
                        stall_after,
                    );
                    // Classified once per listing, and only once it stalls: the
                    // answer can't change mid-read, and a listing that never
                    // stalls never pays for it.
                    let on = match silence.stalled_on {
                        Some(on) => on,
                        None => {
                            let on =
                                super::stalled_on::stalled_on(read.runtime, Arc::clone(read.mounts), read.volume, read.path)
                                    .await;
                            silence.stalled_on = Some(on);
                            on
                        }
                    };
                    (read.on_stalled)(on, read.cloud_file.as_ref());
                    if probes && next_attempt_at.is_none() {
                        next_attempt_at = Some(now + backoff.step());
                    }
                }
            }
            () = sleep_until_opt(next_attempt_at), if next_attempt_at.is_some() && may_start => {
                next_attempt_at = None;
                spawn_attempt(&mut in_flight, &mut attempts, crate::rt::time::now());
            }
        }
    }
}

pub(crate) async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => crate::rt::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Whether retrying might help, by the same typed classification the pane renders
/// from (`ErrorCategory::Transient`).
pub(crate) fn is_transient(error: &VolumeError, path: &AppPath) -> bool {
    listing_error_at(error, path).category == ErrorCategory::Transient
}

/// One read, in its own task so a cancel or a sibling's answer detaches it.
fn spawn_read(read: &ListingRead<'_>, slot: ReadSlot, beat: Arc<Beat>, cancel: CancellationToken) -> AttemptFuture {
    let read_id = slot.read_id;
    let volume = Arc::clone(read.volume);
    let path: AppPathBuf = read.path.to_owned();
    let report_progress = Arc::clone(&read.on_progress);
    let listing_id = read.listing_id.clone();
    let task = read.runtime.spawn(async move {
        // Stall-probe: marker logged as the FIRST executable line inside the spawned task.
        // If `read_directory_with_progress: entry` fires but this `task started` line doesn't,
        // the tokio runtime didn't schedule this task (worker starvation). If both fire but
        // `list_directory_core` doesn't follow, the Volume's list_directory itself is blocked.
        // Info-level (matches the other `stall_probe::*` lifecycle markers); always lands in
        // the prod file chain for organic-repro triage.
        log::info!(
            target: "stall_probe::listing_task",
            "task started: listing_id={}, path={}",
            listing_id,
            LogPrivate::dir_path(&path),
        );
        // The slot rides here, so it frees when THIS read ends, however long after
        // the listing gave up on it.
        let slot = slot;
        if !slot.reads.admit(&slot, &cancel).await {
            return Err(VolumeError::Cancelled(
                "listing cancelled before its read started".into(),
            ));
        }
        let on_progress = |p: ListingProgress| {
            // A cancelled listing keeps running until the backend reaches a safe
            // boundary, but its listing_id is spent: the caller already emitted
            // `listing-cancelled` and the pane moved on. Stay quiet so a superseded
            // listing can't post progress against an id the frontend has retired.
            if cancel.is_cancelled() {
                return;
            }
            beat.report(&p);
            report_progress(p);
        };
        // A pane can ask by a spelling its volume doesn't store (typed, restored,
        // carried over from the kernel mount); this lands it on the stored one.
        list_as_stored(volume.as_ref(), &path, Some(&on_progress), Some(&cancel)).await
    });
    Box::pin(async move {
        let result = task.await.unwrap_or_else(|e| {
            Err(VolumeError::IoError {
                message: format!("Directory listing task failed: {}", e).into(),
                raw_os_error: None,
            })
        });
        (read_id, result)
    })
}
