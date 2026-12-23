//! The two steps of [`stream_pipe_file`](super::stream_pipe_file)'s runner that
//! come first in a pass, because they settle what the last one left open: a
//! create the transport may have completed, and a landing it cut off. Beside
//! them, what the runner asks around a server that let the file down.

use std::future::Future;
use std::sync::Arc;

use super::{Fault, FileRun, LandingToResume, PipedFile, Stop};
use crate::transfer::interrupted_landing::{CompareEnded, settle_unanswered_create};
use crate::transfer::staged_write::{LandingSource, Resumed};
use crate::transfer::transfer_probe::{TaskPhase, set_task_phase};
use crate::transfer::volume::transfer_error::{AtPath, PathedVolumeError};
use crate::transfer::volume_outage::{self, StartedOn};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::Volume;

impl FileRun<'_> {
    /// Checkpoint zero: a single-shot create whose reply the transport lost
    /// settles BEFORE the next open. `Some` when the server had completed it;
    /// a stop during its byte compare ends the file as the stop it is.
    pub(super) async fn settle_unanswered_create(&mut self) -> Result<Option<u64>, Stop> {
        let Some((size, lost)) = self.unanswered_create.take() else {
            return Ok(None);
        };
        let started_on = StartedOn::now(&[self.source_volume, self.dest_volume]);
        let settled = Box::pin(settle_unanswered_create(
            self.source_volume,
            self.source_app,
            size,
            self.dest_volume,
            self.dest_app,
            &self.state.stop_work,
        ))
        .await;
        let settled = match settled {
            Ok(settled) => settled,
            Err(CompareEnded::Stopped) => {
                return Err(volume_outage::cancelled())
                    .at_destination(self.dest_app)
                    .map_err(Stop::Over);
            }
            // Still no answer to what the create did, so it's still open.
            Err(CompareEnded::CutOff(error)) => {
                self.unanswered_create = Some((size, lost));
                return Err(Stop::Faulted(Box::new(Fault::Settle { error, started_on })));
            }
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
        // Dropped mid-settle, a landing stays recorded for the cleanup or the
        // volume's next arrival, whichever it takes (`Landing`'s `Drop`).
        let resumed = self
            .unless_stopped_while_waiting(Box::pin(cut_off.resume(self.dest_volume, source)))
            .await;
        match resumed.unwrap_or(Resumed::Stopped) {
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

    /// The volume `fault` came from, then the other one. The settle of a lost
    /// create reads both and can't say, so its server is the one.
    pub(super) fn failed_side_first(&self, fault: &Fault) -> [&Arc<dyn Volume>; 2] {
        let source_failed = match fault {
            Fault::OpenSource { .. } => true,
            Fault::Write { source_reads, .. } => source_reads.source_failed(),
            Fault::Settle { .. } => !self.dest_volume.backend_kind().is_server(),
            Fault::Land { .. } => false,
        };
        if source_failed {
            [self.source_volume, self.dest_volume]
        } else {
            [self.dest_volume, self.source_volume]
        }
    }

    /// Runs `step`, or `None` when the work stops while the server still owes
    /// this file a byte since it last let it down (`WaitBudget::is_waiting`).
    ///
    /// ❗ Only then: a step on a healthy connection stops through its backend,
    /// which cleans up after itself (`DETAILS.md` § "Two tiers of cancel"). One
    /// more try on a server that isn't answering is part of the wait, and a Cancel
    /// ends a wait at once. What the dropped step leaves is recorded, for the
    /// operation's cleanup.
    pub(super) async fn unless_stopped_while_waiting<T>(&self, step: impl Future<Output = T>) -> Option<T> {
        let stopped = async {
            self.state.stop_work.cancelled().await;
            if !self.budget.is_waiting() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            () = stopped => None,
            done = step => Some(done),
        }
    }
}
