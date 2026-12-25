//! One fresh-ZIP pipeline run: the producer streaming into one unknown-length
//! destination write, the remote feed beside them, and the join that names how
//! each participant ended. Plus what every run of one compress shares
//! ([`ProducerRuns`]), and how a run that didn't finish is named.

use crate::transfer::volume::failed_path_text;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use cmdr_archive::mutator::{MutationHooks, MutationProgress};

use super::super::state::WriteOperationState;
use super::super::types::{ArchiveReadLimit, CompressFormat, CompressSettings, WriteOperationError};
use super::edit_error::EditError;
use super::engine::MutatorHooks;
use super::fresh_7z::{SevenZOptions, produce_7z};
use super::fresh_openable::Openable;
use super::fresh_plan::{FreshPlan, RemoteFeed};
use super::fresh_rows::CompressRows;
use super::fresh_sidecars::SidecarWork;
use super::fresh_validate::ReadBack;
use super::fresh_zip::{FreshZipCancellation, FreshZipError, FreshZipProgressObserver, spawn_fresh_zip_with_progress};
use super::outage_wait::StepError;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::{StreamLength, StreamWriteProgress, Volume, VolumeError, WriteMode};

/// How one pipeline run ended, participant by participant.
pub(super) struct PipelineEnd {
    /// The destination write: the bytes it took.
    pub(super) written: Result<u64, VolumeError>,
    /// The producer, joined with the remote feed: the bytes it made.
    pub(super) produced: Result<u64, FreshZipError>,
    /// What the source VOLUME said when a remote feed stopped on its error,
    /// typed, so the compress can tell a dropped share it can wait for from
    /// any other source failure (the producer's error only words it).
    pub(super) source_fault: Option<VolumeError>,
}

/// Runs one producer over `plan` into one unknown-length destination write and
/// joins every participant: the writer, the producer thread, and the remote
/// feed task. The feed and the producer's join run on `runtime` (the
/// engine's). The plan stays the caller's, for another run.
#[allow(
    clippy::too_many_arguments,
    reason = "one run of the pipeline: its plan, both ends, and what every run shares"
)]
pub(super) async fn produce_into(
    runtime: &Handle,
    plan: &FreshPlan,
    dest_volume: Arc<dyn Volume>,
    dest_path: AppPathBuf,
    settings: &CompressSettings,
    progress: FreshZipProgressObserver,
    cancellation: FreshZipCancellation,
    sidecars: SidecarWork,
) -> PipelineEnd {
    let source_volume = Arc::clone(&plan.source_volume);
    let (entries, remote_feeds) = plan.bridged();
    let output = match spawn_fresh_zip_with_progress(entries, settings, Some(progress), cancellation.clone(), sidecars)
    {
        Ok(output) => output,
        Err(error) => {
            return PipelineEnd {
                written: Err(VolumeError::NotSupported),
                produced: Err(error),
                source_fault: None,
            };
        }
    };
    let (stream, completion) = output.into_parts();
    let feed_task = runtime.spawn(feed_remote(remote_feeds, source_volume, cancellation.clone()));
    let callback = |_tick: StreamWriteProgress| continue_unless(&cancellation);
    let written = dest_volume
        .write_from_stream(
            &dest_path,
            WriteMode::CreateNew,
            StreamLength::Unknown,
            Box::new(stream),
            &callback,
        )
        .await
        .map(|written| written.bytes);
    // The written archive is the op's output: its device barrier before anyone
    // reports it done (`Volume::flush_writes`; nothing on a remote backend).
    let written = match written {
        Ok(bytes) => dest_volume.flush_writes().await.map(|()| bytes),
        Err(error) => Err(error),
    };
    let produced = completion.finish(runtime).await;
    let (produced, source_fault) = join_feed(produced, feed_task, &cancellation).await;
    PipelineEnd {
        written,
        produced,
        source_fault,
    }
}

/// Runs one 7z producer over `plan` straight into the LOCAL file at `out_path`
/// (a 7z needs `Seek`, so it can't stream into a destination write), with the
/// remote feed beside it, and joins both. `written` and `produced` are both the
/// finished file's size: there is no separate writer to disagree with.
pub(super) async fn produce_7z_into(
    runtime: &Handle,
    plan: &FreshPlan,
    out_path: PathBuf,
    settings: &CompressSettings,
    progress: FreshZipProgressObserver,
    cancellation: FreshZipCancellation,
) -> PipelineEnd {
    let source_volume = Arc::clone(&plan.source_volume);
    let (entries, remote_feeds) = plan.bridged();
    let feed_task = runtime.spawn(feed_remote(remote_feeds, source_volume, cancellation.clone()));
    let level = settings.level;
    let password = settings.password().cloned();
    let encrypt_filenames = settings.encrypts_filenames();
    let worker_cancellation = cancellation.clone();
    let produced = runtime
        .spawn_blocking(move || {
            let options = SevenZOptions {
                level,
                password: password.as_ref(),
                encrypt_filenames,
            };
            produce_7z(entries, &options, &out_path, &worker_cancellation, Some(progress))
        })
        .await
        .unwrap_or(Err(FreshZipError::ProducerPanicked));
    let (produced, source_fault) = join_feed(produced, feed_task, &cancellation).await;
    PipelineEnd {
        // The producer IS the writer here, so a stop is never the destination's:
        // derivative, the way a cancelled write is, leaving `produced` the cause.
        written: produced
            .as_ref()
            .map(|bytes| *bytes)
            .map_err(|_| VolumeError::Cancelled("the 7z producer stopped".into())),
        produced,
        source_fault,
    }
}

/// Joins the remote feed after its producer: what the run made, and the source
/// volume's own fault when that's what stopped the feed. A producer error wins over
/// the feed's. Shared by the zip and 7z runs.
async fn join_feed<JoinError>(
    produced: Result<u64, FreshZipError>,
    feed_task: impl Future<Output = Result<Result<(), FeedStop>, JoinError>>,
    cancellation: &FreshZipCancellation,
) -> (Result<u64, FreshZipError>, Option<VolumeError>) {
    if produced.is_err() {
        // A producer that ended early leaves the feed nothing to feed; stop a
        // source read that may never answer instead of awaiting it.
        cancellation.request();
    }
    let (feed_result, source_fault) = match feed_task.await {
        Ok(Ok(())) => (Ok(()), None),
        Ok(Err(stop)) => (Err(stop.error), stop.source_fault),
        Err(_) => (Err(FreshZipError::ProducerPanicked), None),
    };
    let produced = match (produced, feed_result) {
        (Ok(bytes), Ok(())) => Ok(bytes),
        (Err(error), _) | (_, Err(error)) => Err(error),
    };
    (produced, source_fault)
}

/// Why the remote feed stopped: the producer's error, and the source volume's
/// own when that's what stopped it.
struct FeedStop {
    error: FreshZipError,
    source_fault: Option<VolumeError>,
}

impl From<FreshZipError> for FeedStop {
    fn from(error: FreshZipError) -> Self {
        Self {
            error,
            source_fault: None,
        }
    }
}

/// Breaks a destination write at its next acknowledgement once the pipeline's
/// one cancellation source fires; that callback is how SFTP, SMB, and ADB hear a
/// cancel mid-write.
pub(super) fn continue_unless(cancellation: &FreshZipCancellation) -> ControlFlow<()> {
    if cancellation.is_requested() {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

/// Feeds each remote entry's planned bytes through its bridge, one entry at a time.
///
/// Every source read races the pipeline's cancellation: a `ChannelReadStream`
/// read is a queue wait, and dropping the stream is the backend's documented
/// stop. Opening a stream is one protocol round trip and is allowed to finish,
/// as the copy engine does. Returning drops every remaining feeder, which is
/// what wakes a producer parked on the bridge.
async fn feed_remote(
    feeds: Vec<RemoteFeed>,
    source_volume: Arc<dyn Volume>,
    cancellation: FreshZipCancellation,
) -> Result<(), FeedStop> {
    for feed in feeds {
        if cancellation.is_requested() {
            return Err(FreshZipError::Cancelled.into());
        }
        let mut left = feed.size;
        let mut grew = false;
        let mut stream = match source_volume.open_read_stream(&feed.path).await {
            Ok(stream) => stream,
            Err(error) => return Err(source_failed(&feed, error, &cancellation).await),
        };
        while !grew {
            let chunk = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(FreshZipError::Cancelled.into()),
                chunk = stream.next_chunk() => chunk,
            };
            let Some(chunk) = chunk else { break };
            let mut bytes = match chunk {
                Ok(bytes) => bytes,
                Err(error) => return Err(source_failed(&feed, error, &cancellation).await),
            };
            // The planned bytes and no more: a live log may never come to an end.
            if let Ok(room) = usize::try_from(left)
                && bytes.len() > room
            {
                grew = true;
                bytes.truncate(room);
            }
            left -= bytes.len() as u64;
            feed.feeder.send(Ok(bytes), &cancellation).await?;
        }
        // Before asking the server anything else: some answer one thing at a time.
        drop(stream);
        if grew {
            let noted = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(FreshZipError::Cancelled.into()),
                noted = feed.growth.note_remote(&feed.entry_name, &*source_volume, &feed.path) => noted,
            };
            if let Err(replaced) = noted {
                feed.feeder.send(Err(replaced.clone()), &cancellation).await?;
                return Err(replaced.into());
            }
        }
        feed.feeder.finish(&cancellation).await?;
    }
    Ok(())
}

/// Tells the producer its remote source failed, and keeps the volume's own
/// error for the compress.
async fn source_failed(feed: &RemoteFeed, error: VolumeError, cancellation: &FreshZipCancellation) -> FeedStop {
    let source_error = FreshZipError::Source {
        entry: feed.entry_name.clone(),
        message: error.to_string(),
    };
    if let Err(stopped) = feed.feeder.send(Err(source_error.clone()), cancellation).await {
        return stopped.into();
    }
    FeedStop {
        error: source_error,
        source_fault: Some(error),
    }
}

/// What every producer run of one compress shares. A run that a dropped share
/// cut off runs again from the plan, so each run gets its own cancellation
/// source (a pipeline that stopped requests its own) and the progress
/// observer that watches it ([`controls`](Self::controls)).
pub(super) struct ProducerRuns {
    pub(super) state: Arc<WriteOperationState>,
    pub(super) hooks: Arc<MutatorHooks>,
    pub(super) rows: Arc<CompressRows>,
    pub(super) total_entries: usize,
    pub(super) total_bytes: u64,
    /// The level and password every run writes with. The password is shared,
    /// ❌ never moved out: a run a dropped share cut off runs again.
    pub(super) settings: CompressSettings,
    /// What the check settled about the archive before the packing.
    pub(super) openable: Openable,
    /// What a zip's producer does about the sidecars it writes.
    pub(super) sidecars: SidecarWork,
}

impl ProducerRuns {
    /// One run's stop signal, and the progress observer that reports its ticks.
    ///
    /// One source for every stop: the op's tier-1 cancel plus the pipeline's
    /// own internal requests. ❌ Never race a write against it; it reaches the
    /// backend through the write callback, so the backend removes its own
    /// partial.
    fn controls(&self) -> (FreshZipCancellation, FreshZipProgressObserver) {
        let cancellation = self.cancellation();
        let hooks = Arc::clone(&self.hooks);
        let state = Arc::clone(&self.state);
        let rows = Arc::clone(&self.rows);
        let (total_entries, total_bytes) = (self.total_entries, self.total_bytes);
        let watched = cancellation.clone();
        let progress: FreshZipProgressObserver = Arc::new(move |tick| {
            rows.on_tick(tick);
            MutationHooks::on_progress(
                &*hooks,
                MutationProgress {
                    entries_done: tick.entries_done,
                    entries_total: total_entries,
                    entries_changed: total_entries,
                    bytes_done: tick.source_bytes_done,
                    bytes_total: total_bytes,
                },
            );
            state
                .pause_gate
                .wait_while_paused_sync_until(&|| watched.is_requested());
            watched.is_requested()
        });
        (cancellation, progress)
    }

    pub(super) fn cancellation(&self) -> FreshZipCancellation {
        let state = Arc::clone(&self.state);
        FreshZipCancellation::for_operation(
            &self.state.backend_cancel,
            Some(Arc::new(move || state.pause_gate.wake())),
        )
    }

    /// One 7z producer run over `plan` into the local file at `out_path`.
    pub(super) async fn produce_7z_into(&self, plan: &FreshPlan, out_path: PathBuf) -> PipelineEnd {
        let (cancellation, progress) = self.controls();
        produce_7z_into(
            &self.state.scope().host().runtime(),
            plan,
            out_path,
            &self.settings,
            progress,
            cancellation,
        )
        .await
    }

    /// Which format every run writes.
    pub(super) fn format(&self) -> CompressFormat {
        self.settings.format
    }

    /// How every run's stage is read back before publishing.
    pub(super) fn read_back(&self) -> ReadBack<'_> {
        ReadBack {
            format: self.settings.format,
            password: self
                .settings
                .encrypts_filenames()
                .then(|| self.settings.password())
                .flatten()
                .map(super::super::types::ArchivePassword::expose),
        }
    }

    /// One producer run over `plan` into `path` on `volume`.
    pub(super) async fn produce_into(
        &self,
        plan: &FreshPlan,
        volume: Arc<dyn Volume>,
        path: AppPathBuf,
    ) -> PipelineEnd {
        let (cancellation, progress) = self.controls();
        produce_into(
            &self.state.scope().host().runtime(),
            plan,
            volume,
            path,
            &self.settings,
            progress,
            cancellation,
            self.sidecars.clone(),
        )
        .await
    }
}

/// A pipeline run that didn't finish, as a step's failure: its causal failure
/// (`prefer_pipeline_error`), carrying the volume error behind it when there
/// is one, the remote source's own or the destination write's, for the
/// compress's outage wait. `path` is the archive being written; a failure that
/// is a source's own names that source, out of `plan`.
pub(super) fn pipeline_failure(
    end: PipelineEnd,
    plan: &FreshPlan,
    path: &AppPath,
    state: &WriteOperationState,
) -> StepError {
    let PipelineEnd {
        written,
        produced,
        source_fault,
    } = end;
    let fault = match (&produced, &written) {
        (Err(error), _) if !is_derivative(error) => source_fault.clone(),
        (_, Err(error)) if !matches!(error, VolumeError::Cancelled(_)) => Some(error.clone()),
        _ => None,
    };
    let produced = produced.map_err(|error| ProducerFailure {
        // Read off the volume's typed error: the producer's only words it.
        source_changed: matches!(source_fault, Some(VolumeError::SourceChanged(_))),
        error,
    });
    let otherwise = prefer_pipeline_error(written, produced, plan, path, operation_cancelled(state));
    match fault {
        Some(error) => StepError::fault(error, otherwise),
        None => StepError::Ended(otherwise),
    }
}

/// Whether a PERSON (or the quit gate) stopped this op, as opposed to the
/// pipeline stopping itself. Only this makes a failure read as a cancel.
pub(super) fn operation_cancelled(state: &WriteOperationState) -> bool {
    state.intent().is_cancelled()
}

/// Why the producer stopped, and whether its source volume says that's because
/// the file changed.
struct ProducerFailure {
    error: FreshZipError,
    source_changed: bool,
}

/// Names the CAUSAL failure of a pipeline that didn't finish. A genuine producer
/// failure (source read, ZIP, count drift) wins, then a genuine destination
/// failure. What's left is derivative: one side stopped because the other did.
/// That reads as a cancel only when the operation itself was cancelled; a writer
/// that quit early on its own is a write failure, never a silent user cancel.
fn prefer_pipeline_error(
    writer: Result<u64, VolumeError>,
    producer: Result<u64, ProducerFailure>,
    plan: &FreshPlan,
    path: &AppPath,
    operation_cancelled: bool,
) -> EditError {
    match (writer, producer) {
        (_, Err(failure)) if !is_derivative(&failure.error) => fresh_error(plan, path, failure),
        (Err(error), _) if !matches!(error, VolumeError::Cancelled(_)) => volume_write_error(path, error),
        _ if operation_cancelled => EditError::Cancelled,
        _ => EditError::Op(WriteOperationError::WriteError {
            path: failed_path_text(path),
            message: "the ZIP pipeline stopped before the archive was complete".into(),
        }),
    }
}

/// A producer failure that only says the other side stopped first.
fn is_derivative(error: &FreshZipError) -> bool {
    matches!(error, FreshZipError::Cancelled | FreshZipError::OutputClosed)
}

/// The producer's own failure, on the item it's about: the source file for one
/// that changed or couldn't be read, the archive for everything else.
fn fresh_error(plan: &FreshPlan, path: &AppPath, failure: ProducerFailure) -> EditError {
    EditError::Op(match failure.error {
        FreshZipError::CountMismatch { entry, .. } | FreshZipError::SourceReplaced { entry } => {
            WriteOperationError::SourceChanged {
                path: source_path_text(plan, entry),
            }
        }
        FreshZipError::Source { entry, .. } if failure.source_changed => WriteOperationError::SourceChanged {
            path: source_path_text(plan, entry),
        },
        FreshZipError::Source { entry, message } => WriteOperationError::ReadError {
            path: source_path_text(plan, entry),
            message: message.into(),
        },
        FreshZipError::TooBigToOpen { max } => WriteOperationError::ArchiveTooBigToOpen {
            limit: ArchiveReadLimit::PathBytes,
            max,
        },
        // Cmdr's own machinery gave up, so neither end is to blame.
        error @ (FreshZipError::SourceChannelClosed
        | FreshZipError::WorkerStart(_)
        | FreshZipError::ProducerPanicked) => WriteOperationError::IoError {
            path: failed_path_text(path),
            message: format!("{error:?}").into(),
        },
        // `Cancelled` and `OutputClosed` are derivative, so they never get here.
        error @ (FreshZipError::Zip(_) | FreshZipError::OutputClosed | FreshZipError::Cancelled) => {
            WriteOperationError::WriteError {
                path: failed_path_text(path),
                message: format!("{error:?}").into(),
            }
        }
    })
}

/// Where the source packed as `entry` lives. The producer knows an entry only by
/// its name inside the archive, which is no place a person can look.
fn source_path_text(plan: &FreshPlan, entry: String) -> String {
    plan.entries
        .iter()
        .find(|planned| planned.name == entry)
        .map_or(entry, |planned| failed_path_text(&planned.original))
}

pub(super) fn volume_write_error(path: &AppPath, error: VolumeError) -> EditError {
    EditError::Op(WriteOperationError::WriteError {
        path: failed_path_text(path),
        message: cmdr_fs::error_detail::ErrorDetail::of(error),
    })
}
