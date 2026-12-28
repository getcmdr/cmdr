//! A staged write whose destination may give the file its final name along with its
//! bytes (`Volume::write_and_land`, a small upload to a share), and what's left of
//! the landing once it answered. Beside `staged_write.rs`, which owns where a write
//! goes, and `staged_write_landing.rs`, whose rules every answer ends in.

use std::ops::ControlFlow;
use std::sync::Arc;

use super::super::super::not_sure::InTheAir;
use super::super::interrupted_landing::{WriteStamp, create_went_unanswered};
use super::super::transfer_probe::{TaskPhase, set_task_phase};
use super::landing::{LandingError, after_the_first_rename, cut_off_at_the_first_rename};
use super::{LandingName, StagedWrite};
use cmdr_fs::volume::{
    LandedWrite, StreamLength, StreamWriteProgress, StreamWritten, UnstagedWrite, Volume, VolumeError, VolumeReadStream,
};

/// Where a finished write left its file.
#[derive(Debug)]
pub(crate) enum Arrival {
    /// At the write's own target: a temp still to land, or the final name of a
    /// write that never staged.
    AtTheTarget,
    /// At its final name, the temp gone (or never made).
    Landed,
    /// At its final name, on a server that then wouldn't rename the temp, which is
    /// still there.
    LandedBesideTheTemp,
    /// On its temp: the destination answered the landing's rename with this.
    RenameRefused(VolumeError),
    /// Whole under the temp's name or the final one, and nobody heard which.
    RenameUnanswered(VolumeError),
}

/// A write whose bytes all arrived.
pub(crate) struct Arrived {
    pub(crate) written: StreamWritten,
    pub(crate) arrival: Arrival,
    /// What a landing settled after the fact still has to put on the file: this
    /// write puts its metadata on after the rename, so a cut can come before it.
    pub(crate) restamp: Option<WriteStamp>,
}

impl Arrived {
    pub(crate) fn at_the_target(written: StreamWritten) -> Self {
        Self {
            written,
            arrival: Arrival::AtTheTarget,
            restamp: None,
        }
    }

    /// Whether what `written` says about the file holds for its final name.
    pub(crate) fn is_landed(&self) -> bool {
        matches!(self.arrival, Arrival::Landed | Arrival::LandedBesideTheTemp)
    }
}

/// A write that failed.
#[derive(Debug)]
pub(crate) struct WriteFailure {
    pub(crate) error: VolumeError,
    /// It was a create at the FINAL name whose answer got lost, so the file there
    /// may be this write's own (`interrupted_landing::settle_unanswered_create`).
    pub(crate) create_unanswered: bool,
}

impl WriteFailure {
    /// A failed write whose bytes went to a temp.
    pub(crate) fn on_the_temp(error: VolumeError) -> Self {
        Self {
            error,
            create_unanswered: false,
        }
    }
}

impl StagedWrite {
    /// Writes `stream` to this write's target. `in_one_request` is the
    /// destination's `Volume::write_is_single_shot` for `length`: a write to a free
    /// name then goes out as `Volume::write_and_land`, which saves a small file its
    /// landing's round trips.
    ///
    /// ❗ Only a free name: an Overwrite lands over the original in a step of its
    /// own, and a claimed name holds a placeholder to clear.
    pub(crate) async fn write(
        &self,
        dest_volume: &dyn Volume,
        in_one_request: bool,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &(dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Result<Arrived, WriteFailure> {
        let lands_by_itself = in_one_request && self.lands_in_one_request(length);
        let in_the_air = self.in_the_air(lands_by_itself);
        let answer = self
            .write_as_asked(dest_volume, lands_by_itself, length, stream, on_progress)
            .await;
        let is_known = match &answer {
            Ok(_) => true,
            Err(failure) => {
                self.note_unconfirmed(&failure.error);
                !failure.create_unanswered && (self.temp.is_some() || failure.error.transport_fault().is_none())
            }
        };
        if is_known {
            in_the_air.answered();
        }
        answer
    }

    /// Whether a write of `length` that fits in one request goes out as [`Volume::write_and_land`].
    fn lands_in_one_request(&self, length: StreamLength) -> bool {
        let to_a_free_name = matches!(self.landing, LandingName::ExpectedFree | LandingName::FreeInFreshFolder);
        to_a_free_name && self.temp.is_some() && length.known().is_some()
    }

    /// A request to this write's target that is about to go out, which marks the final name unless it's
    /// answered: `lands_by_itself`, or the target is the final name.
    pub(crate) fn in_the_air(&self, lands_by_itself: bool) -> InTheAir<'_> {
        let is_there = lands_by_itself || self.temp.is_none();
        InTheAir::to(&self.state.carry_on.not_sure, is_there.then_some(&*self.final_path))
    }

    /// A destination that took every byte and never said it has them: the person is told to look, so
    /// nobody is sure here either, temp or not.
    pub(crate) fn note_unconfirmed(&self, failed_with: &VolumeError) {
        if matches!(failed_with, VolumeError::WriteNotConfirmed(_)) {
            self.state
                .carry_on
                .not_sure
                .may_have_landed(|| self.final_path.wire().into_owned());
        }
    }

    async fn write_as_asked(
        &self,
        dest_volume: &dyn Volume,
        lands_by_itself: bool,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &(dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Result<Arrived, WriteFailure> {
        let (Some(temp), Some(size), true) = (&self.temp, length.known(), lands_by_itself) else {
            return dest_volume
                .write_from_stream(self.target_app(), self.write_mode, length, stream, on_progress)
                .await
                .map(Arrived::at_the_target)
                .map_err(|error| WriteFailure {
                    create_unanswered: create_went_unanswered(self.write_mode, &error),
                    error,
                });
        };
        let stamp = WriteStamp::of(&*stream, dest_volume);
        let answer = dest_volume
            .write_and_land(temp.app(), &self.final_path, length, stream, on_progress)
            .await
            .map_err(WriteFailure::on_the_temp)?;
        let landed = |written, arrival| Arrived {
            written,
            arrival,
            restamp: None,
        };
        Ok(match answer {
            LandedWrite::OnTemp(written) => Arrived::at_the_target(written),
            LandedWrite::Landed(written) => landed(written, Arrival::Landed),
            LandedWrite::Unstaged(UnstagedWrite::Landed { written, temp_left }) => landed(
                written,
                match temp_left {
                    true => Arrival::LandedBesideTheTemp,
                    false => Arrival::Landed,
                },
            ),
            LandedWrite::RenameRefused(error) => {
                landed(StreamWritten::nothing_refused(size), Arrival::RenameRefused(error))
            }
            LandedWrite::CutOff(error) => Arrived {
                written: StreamWritten::nothing_refused(size),
                arrival: Arrival::RenameUnanswered(error),
                restamp: Some(stamp),
            },
            LandedWrite::Unstaged(UnstagedWrite::Unanswered(error)) => {
                return Err(WriteFailure {
                    error,
                    create_unanswered: true,
                });
            }
        })
    }

    /// The write SUCCEEDED: whatever its answer left of the landing.
    /// [`commit`](Self::commit) for a file still on its temp; an answer the
    /// destination already gave to the landing's rename ends as that rename's would.
    pub(crate) async fn arrive(
        mut self,
        arrival: Arrival,
        dest_volume: &Arc<dyn Volume>,
        size: u64,
    ) -> Result<(), LandingError> {
        let answer = match arrival {
            Arrival::AtTheTarget => return self.commit(dest_volume, size).await,
            Arrival::Landed => {
                if let Some(temp) = self.temp.take() {
                    self.retire_temp(temp.app());
                }
                return Ok(());
            }
            Arrival::LandedBesideTheTemp => {
                self.abandon(dest_volume).await;
                return Ok(());
            }
            Arrival::RenameRefused(error) => Ok(error),
            Arrival::RenameUnanswered(error) => Err(error),
        };
        set_task_phase(TaskPhase::Finalizing);
        let Some(landing) = self.landing_of(size) else {
            return Ok(());
        };
        match answer {
            Ok(refused) => after_the_first_rename(dest_volume, landing, refused).await,
            Err(unanswered) => Err(cut_off_at_the_first_rename(landing, unanswered)),
        }
    }
}

#[cfg(test)]
#[path = "staged_write_arrival_tests.rs"]
mod tests;
