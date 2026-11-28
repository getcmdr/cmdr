//! A source of unknown length in [`stream_pipe_file`](super::stream_pipe_file):
//! how its progress reads ([`Basis`]), and the measuring pass a destination
//! that needs the length before it starts gets first ([`FileRun::measure`]).
//! `DETAILS.md` § "A source of unknown length".

use std::sync::Arc;

use super::{Fault, FileRun, Stop, auto_yield_tuning};
use crate::transfer::checkpoint_stream::CheckpointStream;
use crate::transfer::transfer_driver::{FileEstimate, FileProgress};
use crate::transfer::transfer_probe::{TaskPhase, set_task_phase};
use crate::transfer::volume::transfer_error::{AtPath, hard_abort_error};
use crate::transfer::volume_outage::{self, StartedOn};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeReadStream;

/// How a file of unknown length reports its progress: off the stored bytes its
/// decode consumes (a compressed file's, whose size IS known), once for each
/// pass the copy makes over them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Basis {
    /// The stored bytes, all of them.
    stored: u64,
    /// Passes over them already behind this one.
    passes_before: u64,
    /// Passes in all: one when the destination takes the unknown length, two
    /// when a measuring pass comes first.
    passes: u64,
    /// The length the measuring pass counted, once it has.
    measured: Option<u64>,
}

impl Basis {
    /// The one pass a destination that takes an unknown length needs.
    pub(super) fn one_pass(stored: u64) -> Self {
        Self {
            stored,
            passes_before: 0,
            passes: 1,
            measured: None,
        }
    }

    /// The measuring pass, first of two.
    fn measuring(stored: u64) -> Self {
        Self {
            passes: 2,
            ..Self::one_pass(stored)
        }
    }

    /// The copying pass after a measure counted `measured` bytes, second of two.
    pub(super) fn after_measure(stored: u64, measured: u64) -> Self {
        Self {
            passes_before: 1,
            measured: Some(measured),
            ..Self::measuring(stored)
        }
    }

    /// The file's progress, `written` bytes in, with its decode `read` stored
    /// bytes into this pass.
    ///
    /// Its size is the measured one when there is one, else extrapolated from
    /// how far the write is through the stored bytes, ❌ never a ratio guessed
    /// up front: nothing at all before the first byte. It converges on the exact
    /// size as the decode reaches the end.
    pub(super) fn progress(self, written: u64, read: u64) -> FileProgress {
        let read = read.min(self.stored);
        let size = self.measured.or_else(|| {
            (read > 0 && written > 0).then(|| {
                let extrapolated = u128::from(written) * u128::from(self.stored) / u128::from(read);
                u64::try_from(extrapolated).unwrap_or(u64::MAX).max(written)
            })
        });
        FileProgress {
            written,
            estimate: Some(FileEstimate {
                done: self.passes_before * self.stored + read,
                total: self.passes * self.stored,
                size,
            }),
        }
    }
}

impl FileRun<'_> {
    /// Reads `stream`, a source of unknown length, to its end, keeping nothing,
    /// and answers how many bytes it held: the length a destination that needs
    /// one before it starts (MTP's object info) is then told, and the copying
    /// pass is held to (`source_reads.rs`), so a file that changes between the
    /// two passes fails as a changed source, ❌ never lands short or long.
    ///
    /// The bar moves through it (the first of two passes over the stored
    /// bytes), a pause parks it between chunks through the same checkpoint a
    /// write reads through, and a Cancel ends it within a chunk. A read that
    /// fails is the open's failure: the next pass opens and measures again.
    pub(super) async fn measure(&self, stream: Box<dyn VolumeReadStream>) -> Result<u64, Stop> {
        let (state, source_path) = (self.state, self.source_path);
        set_task_phase(TaskPhase::Measuring);
        log::info!(
            target: "copy",
            "stream_pipe_file: measuring {} first: its length shows only at its end, and the destination needs it up front",
            LogPrivate::file_path(source_path),
        );
        let basis = stream.stored_progress().map(|stored| Basis::measuring(stored.total));
        let started_on = StartedOn::now(&[self.source_volume, self.dest_volume]);
        let (foreground_debounce, min_progress_floor, dest_yield_hard_cap) = auto_yield_tuning();
        let mut stream = CheckpointStream::new(
            stream,
            Arc::clone(state),
            Arc::clone(self.source_volume),
            Arc::clone(self.dest_volume),
            foreground_debounce,
            min_progress_floor,
            dest_yield_hard_cap,
            false,
        );
        let mut counted = 0u64;
        loop {
            let chunk = tokio::select! {
                biased;
                () = state.backend_abort.cancelled() => {
                    return Err(hard_abort_error(source_path)).at_source(source_path).map_err(Stop::Over);
                }
                chunk = stream.next_chunk() => chunk,
            };
            match chunk {
                None => return Ok(counted),
                Some(Ok(bytes)) => {
                    counted += bytes.len() as u64;
                    let read = stream.stored_progress().map_or(0, |stored| stored.read);
                    let progress = basis.map_or(FileProgress::from(0), |basis| basis.progress(0, read));
                    if (self.on_file_progress)(progress).is_break() {
                        return Err(volume_outage::cancelled())
                            .at_source(source_path)
                            .map_err(Stop::Over);
                    }
                }
                Some(Err(error)) => return Err(Stop::Faulted(Box::new(Fault::OpenSource { error, started_on }))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimate(progress: FileProgress) -> FileEstimate {
        progress.estimate.expect("a file of unknown length reports an estimate")
    }

    #[test]
    fn one_pass_runs_on_the_stored_bytes_and_extrapolates_the_size() {
        let basis = Basis::one_pass(1_000);
        assert_eq!(
            estimate(basis.progress(0, 0)).size,
            None,
            "nothing to base a size on yet"
        );
        let quarter = estimate(basis.progress(2_500, 250));
        assert_eq!((quarter.done, quarter.total), (250, 1_000));
        assert_eq!(quarter.size, Some(10_000));
        let end = estimate(basis.progress(9_876, 1_000));
        assert_eq!((end.done, end.size), (1_000, Some(9_876)), "exact at the end");
    }

    #[test]
    fn a_measured_file_fills_the_second_half_and_knows_its_size() {
        let measuring = estimate(Basis::measuring(1_000).progress(0, 500));
        assert_eq!((measuring.done, measuring.total, measuring.size), (500, 2_000, None));
        let copying = estimate(Basis::after_measure(1_000, 9_876).progress(100, 10));
        assert_eq!((copying.done, copying.total, copying.size), (1_010, 2_000, Some(9_876)));
    }

    #[test]
    fn a_read_past_the_stored_total_never_runs_the_bar_past_its_end() {
        let over = estimate(Basis::one_pass(1_000).progress(5_000, 4_000));
        assert_eq!(over.done, 1_000);
        assert_eq!(over.size, Some(5_000), "never below what's written");
    }
}
