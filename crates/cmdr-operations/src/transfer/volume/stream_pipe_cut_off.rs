//! The two steps of [`stream_pipe_file`](super::stream_pipe_file)'s runner that
//! come first in a pass, because they settle what the last one left open: a
//! create the transport may have completed, and a landing it cut off. Beside
//! them, what the runner asks around a server that let the file down.

use std::future::Future;
use std::ops::ControlFlow;
use std::sync::Arc;

use super::{Fault, FileRun, LandingToResume, PipedFile, Stop};
use crate::transfer::interrupted_landing::{CompareEnded, settle_unanswered_create};
use crate::transfer::staged_write::{LandingSource, Resumed};
use crate::transfer::transfer_probe::{TaskPhase, set_task_phase};
use crate::transfer::volume::transfer_error::{AtPath, PathedVolumeError};
use crate::transfer::volume_outage::{self, LostConnection, OutageFailure, StartedOn};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::MetadataClasses;
use cmdr_fs::volume::{Volume, VolumeError};

/// A create at the FINAL name whose reply never came.
#[derive(Clone, Copy)]
pub(super) struct UnansweredCreate {
    pub(super) size: u64,
    pub(super) lost: MetadataClasses,
    /// The settle found nothing once, and a create sent after it was refused.
    pub(super) asked_before: bool,
}

impl FileRun<'_> {
    /// Checkpoint zero: a create at the final name whose reply the transport lost
    /// settles BEFORE the next open. `Some` when the server had completed it;
    /// a stop during its byte compare ends the file as the stop it is.
    pub(super) async fn settle_unanswered_create(&mut self) -> Result<Option<u64>, Stop> {
        let Some(create) = self.unanswered_create.take() else {
            return Ok(None);
        };
        let UnansweredCreate { size, lost, .. } = create;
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
                self.unanswered_create = Some(create);
                return Err(Stop::Faulted(Box::new(Fault::Settle { error, started_on })));
            }
        };
        let Some(stamp) = settled else {
            self.late_create = Some(create).filter(|create| !create.asked_before);
            return Ok(None);
        };
        log::info!(target: "copy", "stream_pipe_file: {} was written whole before the reply was lost", LogPrivate::file_path(self.dest_app));
        self.state.claimed_names.release_placeholder(self.dest_app);
        // The write's own stamp may be what the drop cut off (SMB stamps a small
        // write in a later request), so it goes on again by path.
        let refused = stamp.put_on(&**self.dest_volume, self.dest_app).await;
        self.state.metadata_losses.note_file(lost.union(refused));
        Ok(Some(size))
    }

    /// Whether a create refused with `error` may have met this file's own earlier one, which the
    /// server got to after the settle looked (a NAS that catches up on what it was sent before it
    /// fell silent). The next pass settles that one again, by the same proof; ❗ once, so a file
    /// that isn't ours meets the clash it is.
    pub(super) fn meets_its_own_late_create(&mut self, error: &VolumeError) -> bool {
        if !matches!(error, VolumeError::AlreadyExists(_)) {
            return false;
        }
        let Some(late) = self.late_create.take() else {
            return false;
        };
        self.unanswered_create = Some(UnansweredCreate {
            asked_before: true,
            ..late
        });
        true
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
            Resumed::Landed => {
                let lost = lost.union(self.put_the_stamp_on_again().await);
                Ok(Some(
                    self.landed(PipedFile::unreported(bytes, self.source_modified), lost, &after_landing)
                        .await,
                ))
            }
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

    /// What a write that lands its own file still owed it when the connection went
    /// (`staged_write::Arrived::restamp`), now that it's at its name. Answers what
    /// the destination refused of it.
    async fn put_the_stamp_on_again(&mut self) -> MetadataClasses {
        match self.restamp.take() {
            Some(stamp) => stamp.put_on(&**self.dest_volume, self.dest_app).await,
            None => MetadataClasses::NONE,
        }
    }

    /// A cut-off landing whose wait ended without the destination: settled by
    /// the refusal rules (`CutOffLanding::give_up`), and reported as the stop
    /// when the work `stopped`, else as the failure, carrying the server
    /// connection that ended it (`lost`) when that's what did.
    pub(super) async fn give_up_landing(
        &mut self,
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
            Ok(()) => {
                let lost = lost_metadata.union(self.put_the_stamp_on_again().await);
                ControlFlow::Break(Ok(self
                    .landed(PipedFile::unreported(bytes, self.source_modified), lost, &after_landing)
                    .await))
            }
            Err(_) if stopped => ControlFlow::Break(Err(volume_outage::cancelled()).at_destination(self.dest_app)),
            Err(failure) => ControlFlow::Break(Err(
                PathedVolumeError::from_landing(failure, self.dest_app).with_lost_connection(lost)
            )),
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
