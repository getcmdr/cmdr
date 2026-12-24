//! Reads out of a sequential archive that a stop ends at once, whatever its decoder
//! is busy with.
//!
//! The engine looks for a stop between chunks, but an archive comes from anyone, and
//! a crafted one can keep its decoder at work for hours without a byte coming out. So
//! here the stop races the wait itself: for a one-pass extract's steps
//! ([`stoppable_extract`]), and for a file's stream, its own or the extract's, in
//! `source_reads::watch`, which takes the token [`stop_for_reads_of`] hands out.
//!
//! ❗ Only for a sequential archive's reads: dropping one mid-wait is its cancel
//! (`SequentialExtract`'s contract; the decoder runs on a thread of its own and stops
//! once nobody listens). ❌ Never for another backend's stream, where a dropped read can
//! wedge a device (MTP).

use std::future::Future;
use std::pin::Pin;

use tokio_util::sync::CancellationToken;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{ExtractStep, SequentialExtract, Volume, VolumeError, VolumeReadStream};

/// `extract`, its steps ending once `stop` fires with `Draining`, which is where every
/// caller looks for a stop.
pub(super) fn stoppable_extract(
    extract: Box<dyn SequentialExtract>,
    stop: &CancellationToken,
) -> Box<dyn SequentialExtract> {
    Box::new(StoppableExtract {
        inner: extract,
        stop: stop.clone(),
    })
}

/// What may end a wait on `source`'s stream of the file at `path`: `stop`, when a
/// sequential archive serves it.
pub(super) fn stop_for_reads_of<'a>(
    source: &dyn Volume,
    path: &AppPath,
    stop: &'a CancellationToken,
) -> Option<&'a CancellationToken> {
    source.extraction_is_sequential(path).then_some(stop)
}

struct StoppableExtract {
    inner: Box<dyn SequentialExtract>,
    stop: CancellationToken,
}

impl SequentialExtract for StoppableExtract {
    fn step(&mut self) -> Pin<Box<dyn Future<Output = Result<ExtractStep, VolumeError>> + Send + '_>> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = self.stop.cancelled() => Ok(ExtractStep::Draining),
                step = self.inner.step() => step,
            }
        })
    }

    fn current_stream(&self) -> Box<dyn VolumeReadStream> {
        self.inner.current_stream()
    }
}

#[cfg(test)]
#[path = "stoppable_extract_tests.rs"]
mod tests;
