//! The per-file streaming write: one file's bytes from `open_read_stream` into
//! the destination's `write_from_stream`, staged on a `.cmdr-tmp-*` sibling,
//! retried per file, parked and yielded between chunks, and raced against both
//! cancel tiers. `strategy.rs` dispatches here for every FILE source; `merge.rs`
//! for every file child of a walked tree.
//!
//! [`stream_pipe_file`] is a step runner: this file holds the runner and its one
//! fault decision ([`FileRun::on_fault`]), `stream_pipe_steps.rs` the steps, and
//! `stream_pipe_cut_off.rs` the ones that settle what a cut-off call did.

use cmdr_fs::app_path::AppPath;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::host::AnnouncedOnVolume;
use super::super::super::state::WriteOperationState;
use super::super::super::types::SkipCause;
use super::super::retry;
use super::super::staged_write::{CutOffLanding, StagedWrite, WriteStaging, announce_app_on};
use super::super::transfer_driver::FileProgress;
use super::super::transfer_probe::{TaskPhase, set_task_phase};
use super::super::volume_outage::{
    self, LostConnection, OutageEnd, OutageFailure, StartedOn, lost_connection, wait_after_failure_of,
    wait_to_run_again,
};
use super::link_carry;
use super::piped_file::{PipedFile, listed_date};
use super::preflight::SourceFileFacts;
use super::sequential_batch::SequentialBatch;
use super::server_side_copy::{ServerSideCopy, try_server_side_copy};
use super::source_reads::SourceReads;
use super::transfer_error::{AtPath, PathRole, PathedVolumeError, failed_path_text};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

#[path = "stream_pipe_steps.rs"]
mod steps;

#[path = "stream_pipe_cut_off.rs"]
mod cut_off;

#[path = "stream_pipe_measure.rs"]
mod measure;

/// Debounce window for the foreground auto-yield: after foreground work drains,
/// the checkpoint stays parked until the device has been quiet for this long
/// before starting the next window, so a BURST of listings (e.g. arrow-keying
/// down a folder tree) is served as ONE suspension instead of re-checking every
/// window. ~400 ms balances nav responsiveness (the copy is suspended the whole
/// window) against park thrash; a starting value, to be tuned on real hardware.
const FOREGROUND_YIELD_DEBOUNCE: Duration = Duration::from_millis(400);

/// Minimum-progress floor for the foreground auto-yield: after a resume, the
/// transfer must move at least this many bytes before it will honor the next
/// foreground yield. Without it, continuous foreground nav would park the copy
/// before every window and starve it to zero throughput.
///
/// An MTP read hands over at most 8 MiB per call (`MTP_READ_PACING.call_limit`),
/// from windows mtp-rs sizes to about 2 s of transfer (never under 1 MiB), and a
/// call that ends mid-window answers "don't yield" (its session still holds the
/// device). So the copy yields only at a window's end, and 4 MiB means "at least
/// one window, a few on a slow link, between yields". Real-device verified to
/// feel right with fixed 8 MiB windows; re-verify against the time-paced ones.
///
/// ⚠️ Don't naively raise this to a "big" number to make it look meaningful: the
/// gate SKIPS the yield until this many bytes have moved since the last resume,
/// and the count starts at zero for EVERY file, so a floor ≥ a typical file size
/// means the copy never yields at all for files smaller than the floor — i.e. it
/// would disable navigate-during-transfer for normal files. If you want it to
/// read as a real multi-window guard, raise it to a small multiple of the 8 MiB
/// call limit (e.g. 2-4×); that changes behavior, so re-verify on a real device.
///
/// The destination arm exempts a SINGLE-SHOT write from the floor for exactly
/// that reason: such a write holds nothing open on the server while it drains, so
/// the floor has nothing to protect, and without the exemption a folder of photos
/// uploaded to a NAS stood aside for the user zero times. A streaming write under
/// the floor still never yields; that gap is deferred, see `transfer/DETAILS.md`
/// § "Foreground auto-yield".
pub(super) const MIN_PROGRESS_FLOOR_BYTES: u64 = 4 * 1024 * 1024;

/// Hard cap on a SINGLE destination-side foreground park (uploads to SMB). Unlike
/// the SOURCE arm's `wait_until_foreground_idle` (unbounded, since a read holds
/// nothing scarce between windows), the destination arm holds an OPEN SMB write
/// handle across the pause, so it must resume and write at least this often even
/// under continuous browsing, keeping the handle warm so the server can't reap it
/// as idle. 1 s balances browsing responsiveness (the upload stands aside up to a
/// second at a time) against handle safety (a WRITE lands at least once a second).
/// The share's OWN session stays warm regardless (the user's navigation rides it),
/// so this cap protects only the write handle. ❌ Don't raise it toward any
/// server idle-timeout; keep it a small, safe fraction. Data-safety bound; see
/// `checkpoint_stream.rs::CheckpointStream::bounded_yield_to_dest_foreground`.
const DEST_FOREGROUND_YIELD_HARD_CAP: Duration = Duration::from_secs(1);

/// The (debounce, min-progress-floor, dest-yield-hard-cap) tuple a freshly-built
/// `CheckpointStream` uses. Production always returns the named constants. Tests
/// override all three (debounce ≈ 0, a tiny floor, a short cap) via
/// `AutoYieldTuningGuard` so both the source and destination auto-yield arms are
/// deterministic without real device latency or megabytes of synthetic data. The
/// stream construction lives behind `copy_single_path`, so a thread-local override
/// is how a test reaches it without widening the public copy API.
fn auto_yield_tuning() -> (Duration, u64, Duration) {
    #[cfg(test)]
    {
        if let Some(t) = super::strategy::test_support::auto_yield_tuning_override() {
            return t;
        }
    }
    (
        FOREGROUND_YIELD_DEBOUNCE,
        MIN_PROGRESS_FLOOR_BYTES,
        DEST_FOREGROUND_YIELD_HARD_CAP,
    )
}

/// Streams one file from source to destination via `open_read_stream` /
/// `write_from_stream`. Per-chunk progress and cancellation are enforced by
/// the destination's `write_from_stream` implementation, which calls
/// `on_progress` between chunks and returns `VolumeError::Cancelled` on
/// `ControlFlow::Break(())`.
///
/// The source stream is wrapped in a `CheckpointStream` so a between-chunk
/// cooperative checkpoint (park-while-paused, then `yield_now`) runs once per
/// chunk: that's what makes a paused op stop advancing MID-FILE (the sync
/// `on_progress` callback can't `.await` to park), and what keeps a long
/// single-file transfer from starving foreground tasks.
///
/// The bytes never touch `dest_path` until the last one has landed: they go to
/// a `.cmdr-tmp-*` sibling that is renamed into place at the end
/// (`staged_write.rs`), delete-first when `dest_path` is the user's original a
/// file→file Overwrite replaces (`WriteStaging::StageOverOriginal`).
///
/// A step runner: each pass walks the file's checkpoints in order (settle a
/// create the transport may have completed, finish a landing the transport cut
/// off, open the source, write, land), and a step that fails hands its
/// [`Fault`] to ONE decision, [`FileRun::on_fault`], which classifies it,
/// waits out an outage with the step's own generation
/// snapshot, and says whether the file runs again or is over. The landed flags
/// (`landed_flags.rs`) are a best-effort tail of the landing, outside the
/// runner: a flag a drop cut off is a counted, reported metadata loss.
#[allow(
    clippy::too_many_arguments,
    reason = "One file's whole streaming context: both volumes, both paths, the size hint, shared state, the progress callback, and who staged the write."
)]
pub(super) async fn stream_pipe_file(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    source_facts: SourceFileFacts,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    on_file_progress: &(dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
    staging: WriteStaging,
) -> Result<PipedFile, PathedVolumeError> {
    let piped = PipedSource {
        volume: source_volume,
        app: source_app,
        facts: source_facts,
        batch: None,
    };
    stream_pipe_source(piped, dest_volume, dest_app, state, on_file_progress, staging).await
}

/// Where one piped file's bytes come from: its volume and path, what the caller
/// knows of it, and, for a top-level file of a several-file selection out of a
/// sequential archive, the one pass its first attempt reads from
/// (`sequential_batch.rs`).
pub(super) struct PipedSource<'a> {
    pub(super) volume: &'a Arc<dyn Volume>,
    pub(super) app: &'a AppPath,
    pub(super) facts: SourceFileFacts,
    pub(super) batch: Option<&'a SequentialBatch>,
}

/// [`stream_pipe_file`] over a [`PipedSource`], so a batched top-level file
/// takes its first attempt's bytes from the batch's one pass.
pub(super) async fn stream_pipe_source(
    source: PipedSource<'_>,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    on_file_progress: &(dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
    staging: WriteStaging,
) -> Result<PipedFile, PathedVolumeError> {
    let PipedSource {
        volume: source_volume,
        app: source_app,
        facts: source_facts,
        batch,
    } = source;
    let (source_path, dest_path) = (source_app, dest_app);
    // From before the server-side copy: a sibling that waits to run again must
    // know this file moves.
    let budget = retry::WaitBudget::for_a_file(state);
    log::debug!(
        "stream_pipe_file: {} -> {}",
        LogPrivate::file_path(source_path),
        LogPrivate::file_path(dest_path)
    );

    // Register BOTH halves of the eventual rename with the downloads watcher's
    // ignore set when the destination is local-FS-backed (the only case where
    // the watcher could otherwise fire). Covers MTP→Local and SMB→Local imports
    // that land in ~/Downloads.
    let announced_dest = announce_app_on(state.scope().host(), &**dest_volume, dest_app);

    let listed_at = source_facts.listed_dates.modified_at;
    let listed_at = listed_date(state, &**source_volume, source_app, listed_at, &**dest_volume).await;

    // The server can copy for itself: the bytes never leave it. A pure
    // optimization, so anything short of a clean success falls through to the
    // streaming runner below rather than failing the file, and a landing the
    // transport cut off takes the runner's landing wait like a streamed one.
    let fault = match try_server_side_copy(
        source_volume,
        source_app,
        dest_volume,
        announced_dest,
        state,
        on_file_progress,
        staging,
    )
    .await
    .map_err(|f| PathedVolumeError::from_landing(f, dest_path))?
    {
        ServerSideCopy::Landed(piped) => {
            // Landed, so a ` (N)` placeholder at the name is filled, not ours to take back.
            state.claimed_names.release_placeholder(dest_app);
            state.placed.note_app(dest_app);
            return Ok(piped.or_listed_at(listed_at));
        }
        ServerSideCopy::Streams => None,
        ServerSideCopy::LandingCutOff {
            cut_off,
            started_on,
            bytes,
        } => Some(Fault::Land {
            cut_off,
            started_on,
            bytes,
            lost: MetadataClasses::NONE,
            after_landing: CarriedMetadata::default(),
        }),
    };

    let mut run = FileRun {
        source_volume,
        source_app,
        source_facts,
        batch,
        link_target: None,
        dest_volume,
        dest_app,
        announced_dest,
        state,
        on_file_progress,
        staging,
        budget,
        unanswered_create: None,
        landing_to_resume: None,
        write_to_continue: None,
        measured: None,
        measures_first: false,
        source_modified: None,
    };
    run.run_to_the_end(fault)
        .await
        .map(|piped| piped.or_listed_at(listed_at))
}

/// Lands a symlink at `dest_path`, holding `target` verbatim: the target is
/// never followed, resolved, or checked, wherever it points.
/// `DETAILS.md` § "A copy carries a link as the link".
///
/// One file's run with its open and its write swapped for making the link: it
/// stages, lands, retries, and waits out an outage exactly as a file does, so a
/// link can replace nothing a file couldn't.
///
/// A destination that turns out not to hold this link (`NotSupported`: a target
/// the protocol can't carry) answers `NoContent`, the typed "one skipped item"
/// the callers already count (`refused_item.rs::no_content_reason`).
pub(super) async fn land_link(
    source_volume: &Arc<dyn Volume>,
    source_app: &AppPath,
    target: &Path,
    dest_volume: &Arc<dyn Volume>,
    dest_app: &AppPath,
    state: &Arc<WriteOperationState>,
    staging: WriteStaging,
) -> Result<(), PathedVolumeError> {
    let source_path = source_app;
    if state.work_stopped() {
        return Err(volume_outage::cancelled()).at_source(source_path);
    }
    let no_progress = |_: FileProgress| ControlFlow::Continue(());
    let mut run = FileRun {
        source_volume,
        source_app,
        source_facts: SourceFileFacts::default(),
        batch: None,
        link_target: Some(target),
        dest_volume,
        dest_app,
        announced_dest: announce_app_on(state.scope().host(), &**dest_volume, dest_app),
        state,
        on_file_progress: &no_progress,
        staging,
        budget: retry::WaitBudget::for_a_file(state),
        unanswered_create: None,
        landing_to_resume: None,
        write_to_continue: None,
        measured: None,
        measures_first: false,
        source_modified: None,
    };
    match run.run_to_the_end(None).await {
        Ok(_) => Ok(()),
        Err(PathedVolumeError {
            error: VolumeError::NotSupported,
            role: PathRole::Destination,
            ..
        }) => Err(VolumeError::NoContent(failed_path_text(source_path))).at_source(source_path),
        // A landing the transport cut off that did reach the server: the run
        // came back to its own link at the name.
        Err(PathedVolumeError {
            error: VolumeError::AlreadyExists(_),
            role: PathRole::Destination,
            ..
        }) if run.budget.runs_again() > 0
            && dest_volume.read_link_target(dest_app).await.ok().flatten().as_deref() == Some(target) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// One file's run through [`stream_pipe_file`]'s checkpoints: what every step
/// reads, and what a file carries from one pass to the next.
struct FileRun<'a> {
    source_volume: &'a Arc<dyn Volume>,
    source_app: &'a AppPath,
    source_facts: SourceFileFacts,
    /// The one pass this file's first open reads from, when it's one of several
    /// selected files of a sequential archive (`sequential_batch.rs`). Every
    /// later open, and a file the batch can't serve, opens the volume as usual.
    batch: Option<&'a SequentialBatch>,
    /// `Some` when this run lands a symlink holding this target: no source to
    /// open, no bytes to stream.
    link_target: Option<&'a Path>,
    dest_volume: &'a Arc<dyn Volume>,
    dest_app: &'a AppPath,
    announced_dest: AnnouncedOnVolume<'a>,
    state: &'a Arc<WriteOperationState>,
    on_file_progress: &'a (dyn Fn(FileProgress) -> ControlFlow<()> + Sync),
    /// The staging the caller asked for, until a destination that can't land a
    /// staged write sends the file back to be written at its final name.
    ///
    /// A destination that can't rename can't stage: a WebDAV server that answers
    /// `MOVE` with 501, or a minimal `Volume` impl, which must stay usable as a copy
    /// destination. So a `NotSupported` landing on a name nobody claimed re-runs the
    /// file as `WriteStaging::SingleShot(ExpectedFree)` instead of failing. ❗ That
    /// asks for [`WriteMode::CreateNew`](cmdr_fs::volume::WriteMode::CreateNew):
    /// the name was free when the copy looked, a whole upload ago, and a write
    /// that may replace would take a file someone saved there since, or delete it
    /// as "our partial". ❌ Never a swap: an unstaged write over the original would
    /// replace it before the new bytes are whole, so a swap's `NotSupported` fails
    /// the file.
    staging: WriteStaging,
    /// How much longer THIS file keeps trying, across all of its steps. A
    /// failed step on the transport runs again, on a fresh source stream and a
    /// fresh staging temp or carried on from the last confirmed byte; see
    /// `retry.rs` for the policy and why it lives here rather than any layer
    /// above. Nothing partial survives a run that starts over, so no byte is
    /// written twice and no ledger records a file twice.
    budget: retry::WaitBudget,
    /// Set when an attempt's create at the FINAL name (a single-shot write)
    /// failed on the transport: the server may have completed it, so the next
    /// pass settles that before opening the source again
    /// (`interrupted_landing.rs`).
    unanswered_create: Option<(u64, MetadataClasses)>,
    /// Set when a landing the transport cut off waited out its outage: the next
    /// pass settles and finishes it before anything streams again
    /// (`staged_write::CutOffLanding::resume`).
    landing_to_resume: Option<LandingToResume>,
    /// Set when a write that failed on the transport can be carried on from
    /// the last byte its destination confirmed: the next pass does that rather
    /// than run the file again from its first byte (`steps::continue_write`).
    write_to_continue: Option<steps::Continuation>,
    /// The length a measuring pass counted for a source of unknown length
    /// (`measure.rs`), kept across this file's attempts so a retry measures
    /// nothing twice. The copying pass is held to it, so a file that changed
    /// since fails as a changed source.
    measured: Option<u64>,
    /// Set once this file's destination, handed a stream of unknown length,
    /// answered that it needs the length (`VolumeError::LengthRequired`): from
    /// then on this file is measured first, ❗ whatever the volume answers by
    /// then, which is what keeps the resend from looping
    /// (`retry::resends_measured`).
    measures_first: bool,
    /// When the source was last modified, by the latest open's stream
    /// ([`PipedFile::source_modified`]). A write carried on reads that same version.
    source_modified: Option<u64>,
}

/// A cut-off landing, with what its file's landed tail still needs.
struct LandingToResume {
    cut_off: Box<CutOffLanding>,
    bytes: u64,
    lost: MetadataClasses,
    after_landing: CarriedMetadata,
}

/// Why a pass over the checkpoints stopped short of a landed file.
enum Stop {
    /// A step failed: [`FileRun::on_fault`] decides what comes next. Boxed: a
    /// fault carries its step's whole state, and only a failure pays for that.
    Faulted(Box<Fault>),
    /// Run the file again from its first checkpoint, with no wait: the fallback
    /// to the final name, or a write that can't be carried on.
    RunAgain,
    /// The file failed for good.
    Over(PathedVolumeError),
}

/// A step that failed, named by its checkpoint and carrying what resuming
/// there needs, plus the generations its call started on (`StartedOn`).
enum Fault {
    /// Opening the source. Nothing is staged yet, so a resume opens it again.
    OpenSource { error: VolumeError, started_on: StartedOn },
    /// Settling a create at the final name whose reply was lost
    /// (`unanswered_create`), itself cut off by the transport. A resume settles
    /// it again, ❌ never streams the file first: its own bytes may be there.
    Settle { error: VolumeError, started_on: StartedOn },
    /// The write into the staged target. A resume carries the write on from
    /// the last byte the destination confirmed when `carry` allows
    /// (`steps::Continuation`); otherwise it clears the attempt's partial
    /// first, then runs the file again.
    Write {
        error: VolumeError,
        started_on: StartedOn,
        staged: StagedWrite,
        source_reads: SourceReads,
        carry: Option<Box<steps::CarryOn>>,
    },
    /// A landing step the transport cut off (a rename, or a swap's clearing
    /// delete), which the server may or may not have performed. A resume
    /// settles what it did and lands what's left, streaming the file again only
    /// when nothing proves it landed and no whole temp is left to land.
    Land {
        cut_off: Box<CutOffLanding>,
        started_on: StartedOn,
        bytes: u64,
        lost: MetadataClasses,
        after_landing: CarriedMetadata,
    },
}

impl Fault {
    fn error(&self) -> &VolumeError {
        match self {
            Self::OpenSource { error, .. } | Self::Settle { error, .. } | Self::Write { error, .. } => error,
            Self::Land { cut_off, .. } => cut_off.error(),
        }
    }

    fn started_on(&self) -> &StartedOn {
        match self {
            Self::OpenSource { started_on, .. }
            | Self::Settle { started_on, .. }
            | Self::Write { started_on, .. }
            | Self::Land { started_on, .. } => started_on,
        }
    }
}

impl FileRun<'_> {
    /// Runs the checkpoints until the file is landed or over, starting from
    /// `fault` when a step before the runner already failed. A landed file is
    /// this operation's own from here (`placed_entries.rs`).
    async fn run_to_the_end(&mut self, fault: Option<Fault>) -> Result<PipedFile, PathedVolumeError> {
        let ran = self.run_checkpoints(fault).await;
        if ran.is_ok() {
            self.state.placed.note_app(self.dest_app);
        }
        ran
    }

    /// [`Self::run_to_the_end`]'s loop.
    async fn run_checkpoints(&mut self, mut fault: Option<Fault>) -> Result<PipedFile, PathedVolumeError> {
        loop {
            let failed = match fault.take() {
                Some(fault) => fault,
                None => match self.checkpoints().await {
                    Ok(bytes) => return Ok(bytes),
                    Err(Stop::RunAgain) => continue,
                    Err(Stop::Over(error)) => return Err(error),
                    Err(Stop::Faulted(fault)) => *fault,
                },
            };
            // Boxed: only a failure waits, and a wait's whole state inline would
            // sit in every healthy file's future, several levels deep on the stack.
            if let ControlFlow::Break(result) = Box::pin(self.on_fault(failed)).await {
                return result;
            }
        }
    }

    /// One pass over the checkpoints, in order. `Ok` is the landed file.
    async fn checkpoints(&mut self) -> Result<PipedFile, Stop> {
        if let Some(bytes) = self.settle_unanswered_create().await? {
            return Ok(PipedFile::unreported(bytes, self.source_modified));
        }
        if let Some(piped) = self.resume_landing().await? {
            return Ok(piped);
        }
        if let Some(continuation) = self.write_to_continue.take() {
            let written = self.continue_write(continuation).await?;
            return self.land(written).await;
        }
        let written = match self.link_target {
            Some(target) => self.write_link(target).await?,
            None => {
                let opened = self.open_source().await?;
                self.write(opened).await?
            }
        };
        self.land(written).await
    }

    /// The ONE decision for a step that failed: wait for the server when that's
    /// what the failure was (`volume_outage.rs`, judged against the generations
    /// the step's call started on, within this file's `budget`), then resume at
    /// the step's checkpoint or end the file. `Continue` runs the file again. A
    /// file that ends on a server that's lost carries that
    /// (`volume_outage::lost_connection`), so the person hears the cause.
    async fn on_fault(&mut self, fault: Fault) -> ControlFlow<Result<PipedFile, PathedVolumeError>> {
        let volumes = [self.source_volume, self.dest_volume];
        let sides = self.failed_side_first(&fault);
        let (failed, error, started_on) = (&sides[..1], fault.error(), fault.started_on());
        let ended = match &fault {
            // A phone that won't open a file gets no quick tries: it never has.
            Fault::OpenSource { .. } => {
                wait_after_failure_of(self.state, failed, error, &volumes, started_on, &self.budget).await
            }
            Fault::Settle { .. } | Fault::Write { .. } | Fault::Land { .. } => {
                wait_to_run_again(self.state, failed, error, &volumes, started_on, &self.budget).await
            }
        };
        let connection_lost = lost_connection(ended, fault.error(), &sides);
        match fault {
            // A source share that's gone (a download from a NAS that dropped):
            // once it's back, open the file again. Nothing is staged yet, so
            // there's nothing to clear first.
            Fault::OpenSource { error, .. } => match ended {
                OutageEnd::Back => ControlFlow::Continue(()),
                OutageEnd::Cancelled => ControlFlow::Break(Err(volume_outage::cancelled()).at_source(self.source_app)),
                // A link whose target is gone has no contents to copy: the typed
                // skip, ❌ never the end of the transfer (#2287).
                OutageEnd::NotWaitable if self.leads_nowhere(&error).await => {
                    let link = failed_path_text(self.source_app);
                    self.state.skips.record(link.clone(), SkipCause::Link);
                    ControlFlow::Break(Err(link_carry::leads_nowhere(self.source_app, link)))
                }
                OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable => {
                    ControlFlow::Break(Err(PathedVolumeError::new(PathRole::Source, self.source_app, error)
                        .with_lost_connection(connection_lost)))
                }
            },
            // Nothing is staged, and what's at the name may be ours: said as
            // the lost connection it is, ❌ never claimed or cleared.
            Fault::Settle { error, .. } => match ended {
                OutageEnd::Back => ControlFlow::Continue(()),
                OutageEnd::Cancelled => {
                    ControlFlow::Break(Err(volume_outage::cancelled()).at_destination(self.dest_app))
                }
                OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable => {
                    ControlFlow::Break(Err(PathedVolumeError::new(PathRole::Destination, self.dest_app, error)
                        .with_lost_connection(connection_lost)))
                }
            },
            // The server went away, or stopped answering: once it's back, run
            // the file again, carried on from its last confirmed byte when both
            // ends can. The failed attempt's partial is cleared AFTER the wait,
            // when the delete can reach the share. A wait that ends without the
            // server, or a failure that isn't one to wait for, takes the write's
            // own failure handling.
            Fault::Write {
                error,
                staged,
                source_reads,
                carry,
                ..
            } => match ended {
                OutageEnd::Back => {
                    if self.carry_on_or_clear(staged, carry).await {
                        log::info!(
                            target: "copy",
                            "stream_pipe_file: carrying {} on now that its volume is back",
                            LogPrivate::file_path(self.dest_app),
                        );
                    } else {
                        log::info!(
                            target: "copy",
                            "stream_pipe_file: running {} again now that its volume is back",
                            LogPrivate::file_path(self.dest_app),
                        );
                    }
                    ControlFlow::Continue(())
                }
                OutageEnd::Cancelled | OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable => {
                    self.write_failed(error, staged, source_reads, carry, ended, connection_lost)
                        .await
                }
            },
            // A landing step the transport cut off: the destination went away
            // under it (or stopped answering, or answered with a session
            // someone else had already replaced), and the server may or may not
            // have performed it. After the wait, the next pass settles what it
            // did and lands what's left (`resume_landing`). A wait that ends
            // without the share meets the refusal rules
            // (`CutOffLanding::give_up`): nothing cleared leaves the temp to the
            // abandoned-write cleanup, and a cleared way rescues the new bytes
            // or leaves them recorded as a landing for the next sweep that
            // reaches the share, ❌ never cleaned. A cancel takes the same
            // give-up, and is reported as the cancel it is.
            Fault::Land {
                cut_off,
                bytes,
                lost,
                after_landing,
                ..
            } => {
                let to_resume = LandingToResume {
                    cut_off,
                    bytes,
                    lost,
                    after_landing,
                };
                if ended == OutageEnd::Back {
                    self.landing_to_resume = Some(to_resume);
                    return ControlFlow::Continue(());
                }
                self.give_up_landing(to_resume, ended == OutageEnd::Cancelled, connection_lost)
                    .await
            }
        }
    }

    /// Whether an open that failed with `error` met a link whose target is GONE:
    /// nothing is there, while the link itself still stands. A source that vanished
    /// has no link left either, and a target that won't open (no permission, a lost
    /// connection) never answers `NotFound`, so both stay failures.
    async fn leads_nowhere(&self, error: &VolumeError) -> bool {
        let gone = matches!(error, VolumeError::NotFound(_));
        gone && matches!(
            self.source_volume.entry_kind(self.source_app).await,
            Ok(EntryKind::Symlink)
        )
    }

    /// A cut-off landing whose wait ended without the destination: settled by
    /// the refusal rules (`CutOffLanding::give_up`), and reported as the stop
    /// when the work `stopped`, else as the failure, carrying the server
    /// connection that ended it (`lost`) when that's what did.
    async fn give_up_landing(
        &self,
        landing: LandingToResume,
        stopped: bool,
        lost: Option<LostConnection>,
    ) -> ControlFlow<Result<PipedFile, PathedVolumeError>> {
        let LandingToResume {
            cut_off,
            bytes,
            lost: lost_metadata,
            after_landing,
        } = landing;
        set_task_phase(TaskPhase::Finalizing);
        // One last look, which a server that still doesn't answer must not turn
        // into a wait. Dropped at the limit, the landing stays recorded for the
        // volume's next arrival. A phone's or a disk's look runs to its end.
        let unanswered = cut_off.error().clone();
        let last_look = cut_off.give_up(self.dest_volume);
        let given_up = if self.budget.is_waiting() {
            let limit = self.state.cleanup_policy.inline_budget;
            crate::rt::time::timeout(limit, last_look)
                .await
                .unwrap_or_else(|_| Err(unanswered.into()))
        } else {
            last_look.await
        };
        match given_up {
            Ok(()) => ControlFlow::Break(Ok(self
                .landed(
                    PipedFile::unreported(bytes, self.source_modified),
                    lost_metadata,
                    &after_landing,
                )
                .await)),
            Err(_) if stopped => ControlFlow::Break(Err(volume_outage::cancelled()).at_destination(self.dest_app)),
            Err(failure) => ControlFlow::Break(Err(
                PathedVolumeError::from_landing(failure, self.dest_app).with_lost_connection(lost)
            )),
        }
    }

    /// A write that failed and doesn't run again after a wait: a resend for free,
    /// a cancel reported as one, or the end of the file, carrying the server
    /// connection that ended it (`lost`) when that's what did.
    async fn write_failed(
        &mut self,
        error: VolumeError,
        staged: StagedWrite,
        source_reads: SourceReads,
        carry: Option<Box<steps::CarryOn>>,
        ended: OutageEnd,
        lost: Option<LostConnection>,
    ) -> ControlFlow<Result<PipedFile, PathedVolumeError>> {
        let (dest_volume, dest_path) = (self.dest_volume, self.dest_app);
        if retry::resends_for_free(&error, self.state) {
            // The server dropped the upload during the person's pause, and the
            // volume has waited for the resume: run the file again, its budget
            // untouched.
            self.carry_on_or_clear(staged, carry).await;
            log::info!(
                target: "copy",
                "stream_pipe_file: the server outlasted a pause on {}; running the file again",
                LogPrivate::file_path(dest_path),
            );
            return ControlFlow::Continue(());
        }
        if retry::resends_measured(&error, self.measures_first, self.state) {
            // The next pass opens the source again and measures it before it
            // writes (`open_source`), its budget untouched.
            self.measures_first = true;
            staged.abandon_attempt(dest_volume).await;
            log::info!(
                target: "copy",
                "stream_pipe_file: the destination needs the length of {} up front; measuring it and running it again",
                LogPrivate::file_path(dest_path),
            );
            return ControlFlow::Continue(());
        }
        if matches!(ended, OutageEnd::Cancelled | OutageEnd::GaveUp { .. }) {
            // The server that let this file down would let the delete hang too,
            // and nobody should wait for that now. The temp stays listed, so the
            // operation's own cleanup takes it (`leftover_cleanup.rs`).
            drop(staged);
        } else {
            // The staged bytes are a partial (a mid-stream failure, or the cancel
            // the backend turned into `Cancelled`); drop them.
            staged.abandon(dest_volume).await;
        }
        // A cancel landed while an attempt was failing on something we WOULD
        // have run again. The cancel is the reason this file stops here, so
        // report it as one: the post-loop keys `write-cancelled` off a
        // `Cancelled`-shaped error, and a transport error in its place would
        // log the user's own click as a failed transfer.
        let would_have_run_again = error.transport_fault().is_some()
            || matches!(error, VolumeError::LengthRequired(_)) && !self.measures_first;
        if would_have_run_again && self.state.work_stopped() {
            return ControlFlow::Break(Err(volume_outage::cancelled()).at_destination(dest_path));
        }
        let runs_again = self.budget.runs_again();
        if runs_again > 0 {
            log::warn!(
                target: "copy",
                "stream_pipe_file: giving up on {}, runs again: {runs_again}: {error}",
                LogPrivate::file_path(dest_path), error = LogError(&error),
            );
        }
        ControlFlow::Break(Err(source_reads
            .label(error, self.source_app, dest_path)
            .with_lost_connection(lost)))
    }

    /// Before the file runs again: carry its write on from the last byte the
    /// destination confirmed, when `carry` allows (the next pass then reopens
    /// the source there, `steps::continue_write`), else clear the attempt's
    /// partial so the file starts clean. `true` when it carries on.
    async fn carry_on_or_clear(&mut self, staged: StagedWrite, carry: Option<Box<steps::CarryOn>>) -> bool {
        match steps::Continuation::of(staged, carry.map(|carry| *carry)) {
            Ok(continuation) => {
                self.write_to_continue = Some(continuation);
                true
            }
            Err(staged) => {
                // Dropped mid-delete, the temp stays listed for the cleanup.
                self.unless_stopped_while_waiting(staged.abandon_attempt(self.dest_volume))
                    .await;
                false
            }
        }
    }
}
