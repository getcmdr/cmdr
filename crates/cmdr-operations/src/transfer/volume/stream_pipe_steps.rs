//! The steps of [`stream_pipe_file`](super::stream_pipe_file)'s runner, in
//! pass order: settle a create the transport may have completed, finish a
//! landing the transport cut off, open the source, write, land. Each hands its
//! outcome back to the runner; a step that fails returns a [`Fault`] for
//! [`FileRun::on_fault`], ❌ never a wait of its own.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::measure::Basis;
use super::{Fault, FileRun, LandingToResume, PipedFile, Stop, auto_yield_tuning};
use crate::metadata_losses;
use crate::transfer::checkpoint_stream::CheckpointStream;
use crate::transfer::interrupted_landing::{create_went_unanswered, settle_unanswered_create};
use crate::transfer::recovered_name::FinalizeFailure;
use crate::transfer::retry;
use crate::transfer::staged_write::{
    LandingError, LandingName, LandingSource, Resumed, StagedWrite, WriteStaging, resolve_staging,
};
use crate::transfer::transfer_driver::FileProgress;
use crate::transfer::transfer_probe::{
    TaskPhase, arm_current_task_stall_abort, note_destination_flush, set_task_bytes, set_task_phase,
};
use crate::transfer::volume::piped_file::{landed_at_final_name, unix_seconds};
use crate::transfer::volume::remembered_source::{self, Remembered};
use crate::transfer::volume::sequential_batch::Taken;
use crate::transfer::volume::source_reads::{self, SourceReads};
use crate::transfer::volume::stoppable_extract::stop_for_reads_of;
use crate::transfer::volume::transfer_error::{AtPath, PathedVolumeError, failed_path_text, hard_abort_error};
use crate::transfer::volume::{extract_quarantine, landed_flags};
use crate::transfer::volume_outage::{self, StartedOn};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, MetadataAsk, MetadataClasses};
use cmdr_fs::volume::{SourceVersion, StreamLength, StreamWritten, VolumeError, VolumeReadStream};

/// The source, open and wrapped, with what was asked of it before the write
/// consumes it.
pub(super) struct Opened {
    stream: Box<dyn VolumeReadStream>,
    source_reads: SourceReads,
    /// The length the destination is told: the source's own, or what a
    /// measuring pass counted, or `Unknown` for a destination that takes one.
    length: StreamLength,
    /// How a source of unknown length reports its progress (`None` for one of
    /// known length, whose bytes are its progress).
    basis: Option<Basis>,
    /// What the destination can't keep of what this file had worth keeping.
    lost: MetadataClasses,
    /// What can't go on until the file has its final name (Locked).
    after_landing: CarriedMetadata,
    /// Which version of the file the source reads, when it can say: what lets
    /// the write carry on after a failure (`Volume::resume_read_stream`).
    version: Option<SourceVersion>,
    /// What the stream tells the destination beyond its bytes, for a
    /// carried-on stream to tell it again.
    remembered: Remembered,
}

/// What a write needs to carry on from the last byte its destination
/// confirmed, rather than run the file again from its first: a source that
/// named its version, a destination that continues its writes
/// (`Volume::continues_writes`), and a temp of this attempt's own.
/// `transfer/DETAILS.md` § "Carrying a file on after a long outage".
pub(super) struct CarryOn {
    version: SourceVersion,
    remembered: Remembered,
    /// The destination's last `StreamWriteProgress::continues_from`: a
    /// contiguous prefix of the temp, by `Volume::continues_writes`' promise.
    confirmed: Arc<AtomicU64>,
    size: u64,
    /// A measured source's progress basis, so a carried-on write's bar picks
    /// up where it was.
    basis: Option<Basis>,
    lost: MetadataClasses,
    after_landing: CarriedMetadata,
}

/// A write to carry on, at its next pass: the temp it writes into, and the
/// byte to carry on from.
pub(super) struct Continuation {
    staged: StagedWrite,
    carry: CarryOn,
    at: u64,
}

impl Continuation {
    /// The continuation of a write that failed holding `carry`: from the last
    /// byte the destination confirmed. `Err(staged)` when there's nothing to
    /// carry on (no carry, or not a byte confirmed yet).
    #[allow(
        clippy::result_large_err,
        reason = "the `Err` hands the caller's own staged write back by move, once, never up an error chain; its paths take it to 128 bytes on Windows"
    )]
    pub(super) fn of(staged: StagedWrite, carry: Option<CarryOn>) -> Result<Self, StagedWrite> {
        match carry {
            Some(carry) => {
                let at = carry.confirmed.load(Ordering::Acquire);
                if at == 0 || at > carry.size {
                    return Err(staged);
                }
                Ok(Self { staged, carry, at })
            }
            None => Err(staged),
        }
    }
}

/// One stream into one staged target, from byte `at` (`0`: a fresh write).
struct Streaming {
    staged: StagedWrite,
    stream: Box<dyn VolumeReadStream>,
    source_reads: SourceReads,
    length: StreamLength,
    basis: Option<Basis>,
    at: u64,
    lost: MetadataClasses,
    after_landing: CarriedMetadata,
    carry: Option<CarryOn>,
    /// What `Volume::write_is_single_shot` promised, for the yield floor.
    single_shot_promise: bool,
    /// The write goes to its final name in one frame: no stall watchdog.
    single_shot_staging: bool,
}

/// The write's last byte is down: what the landing needs.
pub(super) struct Written {
    staged: StagedWrite,
    written: StreamWritten,
    lost: MetadataClasses,
    after_landing: CarriedMetadata,
}

impl FileRun<'_> {
    /// Checkpoint zero: a single-shot create whose reply the transport lost
    /// settles BEFORE the next open. `Some` when the server had completed it;
    /// a stop during its byte compare ends the file as the stop it is.
    pub(super) async fn settle_unanswered_create(&mut self) -> Result<Option<u64>, Stop> {
        let Some((size, lost)) = self.unanswered_create.take() else {
            return Ok(None);
        };
        let settled = settle_unanswered_create(
            self.source_volume,
            self.source_app,
            size,
            self.dest_volume,
            self.dest_app,
            &self.state.stop_work,
        )
        .await;
        let Ok(settled) = settled else {
            return Err(volume_outage::cancelled())
                .at_destination(self.dest_app)
                .map_err(Stop::Over);
        };
        let Some(stamp) = settled else {
            return Ok(None);
        };
        log::info!(target: "copy", "stream_pipe_file: {} was written whole before the reply was lost", LogPrivate::file_path(self.dest_app));
        self.state.claimed_names.release_placeholder(self.dest_app);
        // The write's own stamp may be what the drop cut off (SMB stamps a
        // compound write in a later request), so it goes on again by path,
        // idempotent. What still won't go on is counted, ❌ never dropped
        // silently.
        let report = self
            .dest_volume
            .apply_metadata(self.dest_app, &stamp.carried, stamp.modified)
            .await;
        self.state
            .metadata_losses
            .note_file(lost.union(report.refused_classes()));
        Ok(Some(size))
    }

    /// Opens the source and settles the length the destination is told. It
    /// happens BEFORE the staging decision because that decision needs the
    /// length: the same number the destination gets, so the exemption is asked
    /// about exactly the write that will be performed. Nothing is staged yet, so
    /// a failure here has nothing to clean up.
    ///
    /// A source of unknown length (a single `.gz`) streams as it is into a
    /// destination that takes one; any other gets a measuring pass first
    /// (`stream_pipe_measure.rs`), and the copy that follows declares what it
    /// counted. So does one that took it and then needed the length after all
    /// (`FileRun::measures_first`). `DETAILS.md` § "A source of unknown length".
    pub(super) async fn open_source(&mut self) -> Result<Opened, Stop> {
        let stream = loop {
            let stream = self.open_raw_source().await?;
            let needs_measuring = stream.total_size() == StreamLength::Unknown
                && self.measured.is_none()
                && (self.measures_first || !self.dest_volume.supports_unknown_length_writes());
            if !needs_measuring {
                break stream;
            }
            self.measured = Some(self.measure(stream).await?);
        };
        let (state, source_volume, dest_volume) = (self.state, self.source_volume, self.dest_volume);
        // Both asked of the stream the backend handed out, before anything wraps it.
        self.source_modified = unix_seconds(stream.modified_at());
        let version = stream.source_version();
        let (stream, remembered) = remembered_source::remember(stream);
        let (length, basis) = match (stream.total_size(), self.measured) {
            (StreamLength::Known(size), _) => (StreamLength::Known(size), None),
            (StreamLength::Unknown, measured) => {
                let stored = stream.stored_progress().map(|stored| stored.total);
                match measured {
                    Some(size) => {
                        let basis = stored.map(|s| self.in_this_run(Basis::after_measure(s, size)));
                        (StreamLength::Known(size), basis)
                    }
                    None => (StreamLength::Unknown, stored.map(Basis::one_pass)),
                }
            }
        };
        // Holds the source to a known length (its own, or the measured one):
        // one that ends short or runs long fails the write as `SourceChanged`
        // before anything lands (`source_reads.rs`). An unknown one runs to its
        // end, and a decode that fails on the way fails the write the same way.
        let stop = stop_for_reads_of(&**source_volume, self.source_app, &state.stop_work);
        let (stream, source_reads) = source_reads::watch(stream, self.source_app, length, state.byte_budget(), stop);
        if let Some(basis) = basis {
            // Its work joins the bar's total now, before its first byte.
            // allowed-discarded-outcome: a stop is the write's to answer, on its first chunk.
            let _ = (self.on_file_progress)(basis.progress(0, 0));
        }
        // An extract carries the archive's quarantine with the rest of what
        // the source reports, so the destination puts it on before the landing
        // like any other xattr (`extract_quarantine.rs`).
        let stream = extract_quarantine::quarantine_stream(state, source_volume, stream);
        // What the destination can't keep of what this file had worth keeping,
        // asked before the write consumes the stream and counted once it
        // lands: nothing at all for a pair that keeps everything.
        let lost = metadata_losses::file_losses(&**source_volume, &**dest_volume, &*stream);
        // What can't go on until the file has its final name (Locked), asked
        // before the write consumes the stream; empty for a plain file.
        let after_landing = landed_flags::after_landing(&**source_volume, &**dest_volume, &*stream);
        Ok(Opened {
            stream,
            source_reads,
            length,
            basis,
            lost,
            after_landing,
            version,
            remembered,
        })
    }

    /// Opens the source. A device round-trip on MTP / SMB that can hang on its
    /// own, so it has a phase of its own in a dump.
    ///
    /// Raced against TIER 2 for the same reason the write is: on the SERIAL
    /// path nothing above this await can end it, and a device round trip that
    /// hangs before the first byte is half of the wedge shape. With nothing
    /// staged, the abort has nothing to do but return.
    async fn open_raw_source(&self) -> Result<Box<dyn VolumeReadStream>, Stop> {
        let (state, source_volume, dest_volume) = (self.state, self.source_volume, self.dest_volume);
        set_task_phase(TaskPhase::OpeningSource);
        // Each step snapshots which session its volumes are on before it runs,
        // so a failure that turns out to be a replaced session's is run again
        // rather than reported (`volume_outage::StartedOn`).
        let started_on = StartedOn::now(&[source_volume, dest_volume]);
        // What the destination and the loss note will ask the stream, so a
        // source that learns it in its open's own frame (SMB's stream listing)
        // asks only then.
        let ask = MetadataAsk::for_copy(source_volume.metadata_caps(), dest_volume.metadata_caps());
        // One of several selected files of a sequential archive: its first
        // open reads from the copy's one pass, when that can serve it.
        let open = async {
            if let Some(batch) = self.batch {
                match batch.take(self.source_app, state).await {
                    Taken::Stream(stream) => return Some(Ok(stream)),
                    Taken::ReadAlone => {}
                    Taken::Stopped => return None,
                }
            }
            Some(
                source_volume
                    .open_read_stream_for_copy(self.source_app, self.source_facts.size, ask)
                    .await,
            )
        };
        let opened = tokio::select! {
            biased;
            () = state.backend_abort.cancelled() => {
                return Err(hard_abort_error(self.source_app)).at_source(self.source_app).map_err(Stop::Over);
            }
            opened = open => opened,
        };
        // The copy stopped while the batch's pass drained on its way here.
        let Some(opened) = opened else {
            return Err(volume_outage::cancelled())
                .at_source(self.source_app)
                .map_err(Stop::Over);
        };
        opened.map_err(|error| Stop::Faulted(Box::new(Fault::OpenSource { error, started_on })))
    }

    /// Stages this attempt's target and streams the source into it, raced
    /// against tier 2 and (for a staged write) the stall watchdog.
    pub(super) async fn write(&mut self, opened: Opened) -> Result<Written, Stop> {
        let state = self.state;
        let dest_volume = self.dest_volume;
        let Opened {
            stream,
            source_reads,
            length,
            basis,
            lost,
            after_landing,
            version,
            remembered,
        } = opened;
        // ONE probe, two consumers: the staging decision below and the
        // destination-side foreground yield's floor exemption (handed to the
        // `CheckpointStream`). See `resolve_staging`.
        let write_is_single_shot = dest_volume.write_is_single_shot(length).await;
        // A whole-publishing destination (an object store) needs no staging
        // either, though it makes no single-shot promise: the yield floor and
        // the stall watchdog below keep reading the single-shot answer alone.
        let resolved_staging = resolve_staging(
            self.staging,
            write_is_single_shot || dest_volume.publishes_writes_whole(),
        );
        let staged = StagedWrite::begin(state, &**dest_volume, self.announced_dest, resolved_staging);
        // Only a write of known length carries on: the rest of an unknown one
        // has no length to declare.
        let carry = match (version, length) {
            (Some(version), StreamLength::Known(size)) if dest_volume.continues_writes() && staged.writes_a_temp() => {
                Some(CarryOn {
                    version,
                    remembered,
                    confirmed: Arc::new(AtomicU64::new(0)),
                    size,
                    basis,
                    lost,
                    after_landing: after_landing.clone(),
                })
            }
            _ => None,
        };
        self.stream_into(Streaming {
            staged,
            stream,
            source_reads,
            length,
            basis,
            at: 0,
            lost,
            after_landing,
            carry,
            single_shot_promise: write_is_single_shot,
            single_shot_staging: matches!(resolved_staging, WriteStaging::SingleShot(_)),
        })
        .await
    }

    /// Carries a write that failed on: reopens the source from the last byte
    /// the destination confirmed, once its backend has proven the file is the
    /// version the write started on, and streams the rest into the same temp
    /// (`Volume::continue_write_from_stream`). A file that changed meanwhile
    /// (or went) ends here, its partial with it; a source or destination that
    /// can't carry on runs the file again from its first byte.
    pub(super) async fn continue_write(&mut self, continuation: Continuation) -> Result<Written, Stop> {
        let (state, source_volume, source_path) = (self.state, self.source_volume, self.source_app);
        let Continuation { staged, carry, at } = continuation;
        set_task_phase(TaskPhase::OpeningSource);
        let started_on = StartedOn::now(&[source_volume, self.dest_volume]);
        let reopened = tokio::select! {
            biased;
            () = state.backend_abort.cancelled() => {
                return Err(hard_abort_error(source_path)).at_source(source_path).map_err(Stop::Over);
            }
            reopened = source_volume.resume_read_stream(self.source_app, &carry.version, at) => reopened,
        };
        let stream = match reopened {
            Ok(stream) => stream,
            // The share went again: the outage wait decides, and the write
            // carries on from the same byte once it's back.
            Err(error) if error.transport_fault().is_some() => {
                return Err(Stop::Faulted(Box::new(Fault::Write {
                    error,
                    started_on,
                    staged,
                    source_reads: SourceReads::failed(),
                    carry: Some(Box::new(carry)),
                })));
            }
            Err(VolumeError::NotSupported) => {
                log::info!(
                    target: "copy",
                    "stream_pipe_file: {} can't carry on from byte {at}; running it again",
                    LogPrivate::file_path(source_path),
                );
                staged.abandon_attempt(self.dest_volume).await;
                return Err(Stop::RunAgain);
            }
            // The file changed meanwhile, or went: what's in the temp is a
            // version that no longer exists, so it goes, and the file ends here.
            Err(error) => {
                log::warn!(
                    target: "copy",
                    "stream_pipe_file: not carrying {} on from byte {at}: {error}",
                    LogPrivate::file_path(source_path), error = LogError(&error),
                );
                staged.abandon(self.dest_volume).await;
                return Err(error).at_source(source_path).map_err(Stop::Over);
            }
        };
        log::info!(
            target: "copy",
            "stream_pipe_file: carrying {} on from byte {at} of {}",
            LogPrivate::file_path(source_path),
            carry.size,
        );
        let left = StreamLength::Known(carry.size - at);
        let stream = carry.remembered.answering(stream);
        let (stream, source_reads) = source_reads::watch(stream, source_path, left, state.byte_budget(), None);
        let stream = extract_quarantine::quarantine_stream(state, source_volume, stream);
        self.stream_into(Streaming {
            staged,
            stream,
            source_reads,
            length: StreamLength::Known(carry.size),
            basis: carry.basis,
            at,
            lost: carry.lost,
            after_landing: carry.after_landing.clone(),
            carry: Some(carry),
            single_shot_promise: false,
            single_shot_staging: false,
        })
        .await
    }

    /// Streams `streaming.stream` into its staged target, from its byte `at`,
    /// raced against tier 2 and (for a staged write) the stall watchdog.
    async fn stream_into(&mut self, streaming: Streaming) -> Result<Written, Stop> {
        let state = self.state;
        let (source_volume, dest_volume, dest_path) = (self.source_volume, self.dest_volume, self.dest_app);
        let Streaming {
            staged,
            stream,
            source_reads,
            length,
            basis,
            at,
            lost,
            after_landing,
            carry,
            single_shot_promise: write_is_single_shot,
            single_shot_staging,
        } = streaming;
        // Wrap so a paused op parks (and a long copy yields to foreground)
        // between bounded windows. `length` is read off the raw stream first — the
        // wrapper forwards `total_size()` unchanged, so the destination still sees
        // the real size. The wrapper carries BOTH volumes: the source drives the
        // read-side auto-yield (downloads), the destination drives the bounded
        // write-side yield (uploads to SMB). Each is a no-op unless its side opts
        // in (`supports_foreground_yield()` / `supports_foreground_yield_as_destination()`).
        let (foreground_debounce, min_progress_floor, dest_yield_hard_cap) = auto_yield_tuning();
        let stream: Box<dyn VolumeReadStream> = Box::new(CheckpointStream::new(
            stream,
            Arc::clone(state),
            Arc::clone(source_volume),
            Arc::clone(dest_volume),
            foreground_debounce,
            min_progress_floor,
            dest_yield_hard_cap,
            write_is_single_shot,
        ));
        set_task_phase(TaskPhase::Streaming);
        if let Some(size) = length.known() {
            set_task_bytes(at, size);
        }
        // The watchdog ACTING: a task that sits inside a backend call with
        // zero byte movement for `STALL_ABORT_AFTER` has its wait ended here, and
        // the transport error that produces feeds straight back into the retry.
        // It is the layer of last resort — every backend that can bound its
        // own waits already does, sooner — for the wedge shape that has no
        // deadline anywhere and left a user force-quitting the app. Re-armed
        // per attempt.
        //
        // ❌ Never armed for a SINGLE-SHOT write. Those land in one indivisible
        // frame at the file's FINAL name, and only the backend can tell "the
        // server created the file and then refused the bytes" from "the file was
        // already there and we never touched it" (`staged_write.rs` § abandon).
        // Abandoning one from out here would add a client-initiated instance of
        // the transport hazard that exemption already documents as unfixable.
        let stall_abort = if single_shot_staging {
            None
        } else {
            arm_current_task_stall_abort()
        };
        // TIER 2 (`state.backend_abort`) rides the same `select!`, and it is a
        // different animal from tier 1: the user's Cancel travels to the backend
        // through `on_file_progress` so the backend drops its own handle and
        // deletes its own partial, and that stays the default for every cancel.
        // This arm is the quit deadline saying it will not wait for a backend
        // that is not answering — armed for EVERY write, single-shot included
        // (dropping one indivisible frame is what the process dying would do
        // anyway, which `volume/DETAILS.md` § "The single-shot exemption" already
        // accounts for). ❌ Never fire it for anything a user clicked.
        //
        // Cost on the happy path: two already-live atomics polled per wakeup of
        // the write future. No allocation, no timer, no syscall, and no change to
        // any backend.
        let on_file_progress = self.on_file_progress;
        // The destination's proven prefix, from the start of the file either
        // way, is how far a write that fails can be carried on from
        // (`CarryOn`). ❌ Never its live count: SMB's runs ahead of what it
        // has proven.
        let confirmed = carry.as_ref().map(|carry| Arc::clone(&carry.confirmed));
        // A source of unknown length moves the bar by how far its decode is
        // through the stored bytes, as of the chunk just written.
        let stored_read = &source_reads;
        let write_progress = |progress: cmdr_fs::volume::StreamWriteProgress| {
            if let Some(confirmed) = &confirmed {
                confirmed.store(progress.continues_from, Ordering::Release);
            }
            note_destination_flush(progress.flushing);
            on_file_progress(match basis {
                Some(basis) => basis.progress(progress.bytes_written, stored_read.stored_read()),
                None => FileProgress::from(progress.bytes_written),
            })
        };
        let started_on = StartedOn::now(&[source_volume, dest_volume]);
        let target_app = staged.target_app();
        let write_fut = match at {
            0 => dest_volume.write_from_stream(target_app, staged.write_mode(), length, stream, &write_progress),
            at => dest_volume.continue_write_from_stream(target_app, at, length, stream, &write_progress),
        };
        let outcome = tokio::select! {
            biased;
            () = state.backend_abort.cancelled() => WriteAttemptOutcome::HardAborted,
            () = cancelled_or_never(stall_abort.as_ref()) => WriteAttemptOutcome::Finished(Err(
                VolumeError::ConnectionTimeout(cmdr_fs::error_detail::ErrorDetail::around(
                    "the write of ",
                    failed_path_text(dest_path),
                    " stopped moving and the transfer stopped waiting for it",
                )),
            )),
            result = write_fut => WriteAttemptOutcome::Finished(result),
        };
        let write_result = match outcome {
            WriteAttemptOutcome::Finished(result) => result,
            WriteAttemptOutcome::HardAborted => {
                log::warn!(
                    target: "copy",
                    "stream_pipe_file: stopped waiting for the write of {}; the app is shutting down. \
                     Its partial stays registered for the startup sweep.",
                    LogPrivate::file_path(dest_path),
                );
                // ❌ No `staged.abandon` here. The delete would go back through
                // the connection that just failed to answer, which is a second
                // hold on the very deadline this tier exists to keep. A staged
                // write's temp stays in `in_flight_temps` — in memory AND in the
                // persisted log — so `in_flight_temps::init_and_sweep` removes it
                // at the next launch, and nothing sits at a real name meanwhile.
                // A SINGLE-SHOT write has no temp and needs none: the destination
                // promised one indivisible frame, so dropping it leaves either the
                // whole file or nothing, which is the same outcome the process
                // dying produces. That holds because the frame never turns into a
                // stream at the real name: a source that broke its length fails
                // before anything is created (`source_reads.rs`, and SMB's own
                // drain check, #520).
                return Err(hard_abort_error(dest_path))
                    .at_destination(dest_path)
                    .map_err(Stop::Over);
            }
        };
        // Only a single-shot write goes unanswered, and only a known length is one.
        if let Some(size) = length.known()
            && create_went_unanswered(staged.write_mode(), &write_result)
        {
            self.unanswered_create = Some((size, lost));
        }
        match write_result {
            Ok(written) => {
                if self.attempt > 1 {
                    log::info!(
                        target: "copy",
                        "stream_pipe_file: {} landed on attempt {} of {}",
                        LogPrivate::file_path(dest_path),
                        self.attempt,
                        retry::MAX_ATTEMPTS,
                    );
                }
                Ok(Written {
                    staged,
                    written,
                    lost,
                    after_landing,
                })
            }
            // The destination couldn't carry its write on after all (its
            // temp is gone or short): the file runs again from its first byte.
            Err(VolumeError::NotSupported) if at > 0 => {
                log::info!(
                    target: "copy",
                    "stream_pipe_file: {} can't carry its write on from byte {at}; running the file again",
                    LogPrivate::file_path(dest_path),
                );
                staged.abandon_attempt(dest_volume).await;
                Err(Stop::RunAgain)
            }
            Err(error) => Err(Stop::Faulted(Box::new(Fault::Write {
                error,
                started_on,
                staged,
                source_reads,
                carry: carry.map(Box::new),
            }))),
        }
    }

    /// A symlink's own "write": stages a link holding `target` and hands it to
    /// the same landing a file's bytes take, so it can't clobber what a file
    /// couldn't. Raced against tier 2 like any write. No stall watchdog: one
    /// small request has no bytes to stop moving, and the transport's own
    /// deadline ends it.
    pub(super) async fn write_link(&mut self, target: &Path) -> Result<Written, Stop> {
        let (state, dest_volume, dest_path) = (self.state, self.dest_volume, self.dest_app);
        set_task_phase(TaskPhase::Finalizing);
        let staging = resolve_staging(self.staging, dest_volume.publishes_writes_whole());
        let staged = StagedWrite::begin(state, &**dest_volume, self.announced_dest, staging);
        let started_on = StartedOn::now(&[self.source_volume, dest_volume]);
        let target_app = staged.target_app();
        let made = tokio::select! {
            biased;
            () = state.backend_abort.cancelled() => {
                return Err(hard_abort_error(dest_path)).at_destination(dest_path).map_err(Stop::Over);
            }
            made = dest_volume.create_symlink(target_app, target) => made,
        };
        match made {
            Ok(()) => Ok(Written {
                staged,
                written: StreamWritten::nothing_refused(0),
                lost: MetadataClasses::NONE,
                after_landing: CarriedMetadata::default(),
            }),
            Err(error) => Err(Stop::Faulted(Box::new(Fault::Write {
                error,
                started_on,
                staged,
                source_reads: SourceReads::unwatched(),
                carry: None,
            }))),
        }
    }

    /// Past the last byte: give the file its final name. What the source
    /// carries beyond its bytes is already on it: the destination asked the
    /// stream and put it on the staged write (`Volume::write_from_stream`), all
    /// but the flags that wait for the final name. What it refused on the way
    /// joins what its caps couldn't hold, for the loss note.
    ///
    /// ❌ Not raced against tier 2: a task wedged here is ended by the driver's
    /// drain deadline rather than by an abort mid-rename.
    pub(super) async fn land(&mut self, written: Written) -> Result<PipedFile, Stop> {
        let (dest_volume, dest_path) = (self.dest_volume, self.dest_app);
        let Written {
            staged,
            written,
            lost,
            after_landing,
        } = written;
        let bytes = written.bytes;
        let piped = PipedFile {
            bytes,
            landed: landed_at_final_name(&written, staged.target_app(), dest_path),
            source_modified: self.source_modified,
        };
        let lost = lost.union(written.refused());
        let started_on = StartedOn::now(&[self.source_volume, dest_volume]);
        match staged.commit(dest_volume, bytes).await {
            Ok(()) => Ok(self.landed(piped, lost, &after_landing).await),
            Err(LandingError::Failed(FinalizeFailure {
                error: VolumeError::NotSupported,
                ..
            })) if matches!(self.staging, WriteStaging::Stage | WriteStaging::StageInFreshFolder) => {
                log::warn!(
                    target: "copy",
                    "stream_pipe_file: destination can't land a staged write for {}; falling back to a no-overwrite write at the final name",
                    LogPrivate::file_path(dest_path)
                );
                self.staging = WriteStaging::SingleShot(LandingName::ExpectedFree);
                Err(Stop::RunAgain)
            }
            // A step the transport cut off, a swap's clearing delete included:
            // the outage wait and the settle decide (`on_fault`), ❌ never a
            // guess made on whatever session answers next.
            Err(LandingError::CutOff(cut_off)) => Err(Stop::Faulted(Box::new(Fault::Land {
                cut_off,
                started_on,
                bytes,
                lost,
                after_landing,
            }))),
            // The write SUCCEEDED and the landing didn't. When the landing had
            // cleared the way, the temp holds the only complete copy of the new
            // bytes: `land` got them out of temp space, and `new_data_at` says
            // where they are. A swap that couldn't clear the way (or can't tell)
            // reaches here too. Either way `land` has settled what the temp is
            // in the ledgers. Surface the failure.
            Err(LandingError::Failed(failure)) => Err(Stop::Over(PathedVolumeError::from_landing(failure, dest_path))),
        }
    }

    /// The checkpoint after an outage that cut a landing off: settles what the
    /// cut-off step did and lands what's left, ❌ without streaming the file
    /// again while its temp is whole (`staged_write::CutOffLanding::resume`).
    /// `Some` once the file is at its name; `None` runs the file again.
    pub(super) async fn resume_landing(&mut self) -> Result<Option<PipedFile>, Stop> {
        let Some(LandingToResume {
            cut_off,
            bytes,
            lost,
            after_landing,
        }) = self.landing_to_resume.take()
        else {
            return Ok(None);
        };
        set_task_phase(TaskPhase::Finalizing);
        let started_on = StartedOn::now(&[self.source_volume, self.dest_volume]);
        // A link has no bytes at its source to compare the name against.
        let source = self.link_target.is_none().then_some(LandingSource {
            volume: self.source_volume,
            path: self.source_app,
        });
        match cut_off.resume(self.dest_volume, source).await {
            Resumed::Landed => Ok(Some(
                self.landed(PipedFile::unreported(bytes, self.source_modified), lost, &after_landing)
                    .await,
            )),
            Resumed::RunAgain(error) => {
                log::info!(
                    target: "copy",
                    "stream_pipe_file: nothing proves {} landed before the drop ({error}); running it again",
                    LogPrivate::file_path(self.dest_app), error = LogError(&error),
                );
                Ok(None)
            }
            Resumed::Failed(failure) => Err(Stop::Over(PathedVolumeError::from_landing(failure, self.dest_app))),
            Resumed::Stopped => Err(volume_outage::cancelled())
                .at_destination(self.dest_app)
                .map_err(Stop::Over),
            Resumed::CutOff(cut_off) => Err(Stop::Faulted(Box::new(Fault::Land {
                cut_off,
                started_on,
                bytes,
                lost,
                after_landing,
            }))),
        }
    }

    /// The file has its final name: what every landing that got there owes it.
    /// The flags it puts on keep the date (`apply_metadata` with no modified
    /// time), so `piped`'s landed time still holds after.
    pub(super) async fn landed(
        &self,
        piped: PipedFile,
        lost: MetadataClasses,
        after_landing: &CarriedMetadata,
    ) -> PipedFile {
        // Landed, so a ` (N)` placeholder at the name is filled, not ours to
        // take back (`naming.rs::take_back_unfilled_reservations`).
        self.state.claimed_names.release_placeholder(self.dest_app);
        self.state.metadata_losses.note_file(lost);
        landed_flags::put_on(self.dest_volume, self.dest_app, after_landing, self.state).await;
        piped
    }
}

/// The stall watchdog's abort for this attempt, or a future that never resolves
/// when it isn't armed (a single-shot write).
///
/// One `select!` arm covers both the armed and the unarmed case without a token
/// allocation, so an inert watchdog costs a poll of an already-live atomic.
async fn cancelled_or_never(token: Option<&tokio_util::sync::CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

/// How one attempt at a file's write ended.
enum WriteAttemptOutcome {
    /// The destination's `write_from_stream` returned, one way or the other.
    Finished(Result<StreamWritten, VolumeError>),
    /// TIER 2 ended the wait: the write future was dropped mid-flight and the
    /// backend ran none of its own cleanup. ❌ Nothing may go back through that
    /// connection now; the staged partial is left to the sweep.
    HardAborted,
}
