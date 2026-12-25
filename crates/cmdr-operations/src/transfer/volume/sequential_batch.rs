//! One decode pass for several top-level FILES of one SEQUENTIAL archive (a
//! compressed tar, 7z, cab, or RAR), where reading each through its own
//! `open_read_stream` re-decodes the archive's prefix per file: F5 on twenty
//! files of a solid archive would decode its group twenty times.
//!
//! The drivers still run each file as its own top-level source (its conflict,
//! skip, rename, landing, journal row, and outcome are exactly a one-file copy's);
//! only where its bytes come from changes. The batch opens ONE one-pass extract
//! over every batched file, lazily on the first one asked for, and hands each
//! file's first attempt the member stream it yields ([`SequentialBatch::take`]),
//! letting go of members nobody asks for (the archive skips them, seeking where
//! it can) and stopping or parking per drained chunk. Anything it can't hand out, the file reads
//! the usual way, so the batch can only make a copy cheaper, ❌ never fail one:
//!
//! - a retry or an outage's rerun (each path is taken once),
//! - a file the stream already passed (the driver starts the batched files in
//!   archive order, [`SequentialBatch::in_stream_order`], so only a file the
//!   volume couldn't place lands here),
//! - every file once the extract refused or failed (the per-file read then
//!   reports that file's own error, typed).
//!
//! A folder source keeps its own one-pass (`sequential_extract.rs`), and a lone
//! file is its own single decode, so the batch forms only for two or more files
//! of known length (`volume/DETAILS.md` § "One-pass sequential extract").

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{ExtractStep, SequentialExtract, Volume, VolumeReadStream};

use super::super::super::state::WriteOperationState;

use super::preflight::SourceHint;
use super::stoppable_extract::stoppable_extract;

/// The one-pass read behind several top-level file sources of one copy.
pub(super) struct SequentialBatch {
    source_volume: Arc<dyn Volume>,
    /// Every batched file, in the order the extract is asked for them.
    files: Vec<AppPathBuf>,
    pass: tokio::sync::Mutex<Pass>,
}

/// Where the one pass is.
struct Pass {
    /// The batched files nobody has asked for yet.
    unasked: HashSet<AppPathBuf>,
    extract: Extract,
}

enum Extract {
    NotOpened,
    Open(Box<dyn SequentialExtract>),
    /// It ended, refused, or failed: every file left reads the usual way.
    Spent,
}

impl SequentialBatch {
    /// The batch for `sources`, or `None` when it wouldn't save a decode: fewer
    /// than two FILE sources of known length (per their `hints`) on a
    /// sequential source.
    pub(super) fn for_sources(
        source_volume: &Arc<dyn Volume>,
        sources: &[AppPathBuf],
        hints: &HashMap<AppPathBuf, SourceHint>,
    ) -> Option<Arc<Self>> {
        // A missing hint is unknown, ❌ never "a file": it keeps its own read.
        let files: Vec<AppPathBuf> = sources
            .iter()
            .filter(|path| hints.get(*path).is_some_and(|h| !h.is_directory && h.size.is_some()))
            .filter(|path| source_volume.extraction_is_sequential(path))
            .cloned()
            .collect();
        (files.len() >= 2).then(|| {
            Arc::new(Self {
                source_volume: Arc::clone(source_volume),
                pass: tokio::sync::Mutex::new(Pass {
                    unasked: files.iter().cloned().collect(),
                    extract: Extract::NotOpened,
                }),
                files,
            })
        })
    }

    /// `sources` (the driver's top-level order) with the batched files in the
    /// order the one pass yields them, each in one of the batched files' own
    /// slots: every other source keeps its place, so folders still come first
    /// and only the files' order among themselves changes. Asking in this order,
    /// the driver never asks for a file the pass already went by.
    pub(super) async fn in_stream_order(&self, sources: &[AppPathBuf]) -> Vec<AppPathBuf> {
        let in_stream = self.source_volume.sequential_extract_order(&self.files).await;
        let batched: HashSet<&AppPathBuf> = self.files.iter().collect();
        // Only ever a reordering: anything but the same files keeps the given
        // order, ❌ never a source dropped or run twice.
        let same_files = in_stream.len() == self.files.len() && in_stream.iter().collect::<HashSet<_>>() == batched;
        if !same_files {
            return sources.to_vec();
        }
        let mut in_stream = in_stream.into_iter();
        sources
            .iter()
            .map(|source| {
                if batched.contains(source) {
                    in_stream.next().unwrap_or_else(|| source.clone())
                } else {
                    source.clone()
                }
            })
            .collect()
    }

    /// `path`'s bytes from the one pass ([`Taken::Stream`]), or
    /// [`Taken::ReadAlone`] when the file should read the usual way: it isn't
    /// batched, it was asked for before (a retry), the pass already went by it,
    /// or the pass is spent. Lets go of the members before it that nobody asked
    /// for yet (a file skipped on a conflict never is): the archive skips them,
    /// seeking where it can, and a later ask reads alone. A drain on the way
    /// (a solid prefix) parks per chunk with `state`, and stops at once:
    /// [`Taken::Stopped`] when the copy stopped meanwhile.
    pub(super) async fn take(&self, path: &AppPath, state: &WriteOperationState) -> Taken {
        let mut pass = self.pass.lock().await;
        if !pass.unasked.remove(path) {
            return Taken::ReadAlone;
        }
        if matches!(pass.extract, Extract::NotOpened) {
            pass.extract = match self.source_volume.open_sequential_extract(&self.files).await {
                Ok(extract) => Extract::Open(stoppable_extract(extract, &state.stop_work)),
                Err(e) => {
                    log::debug!(target: "transfer", "One pass over the selected files refused, so each reads alone: {}", LogError(&e));
                    Extract::Spent
                }
            };
        }
        let Extract::Open(extract) = &mut pass.extract else {
            return Taken::ReadAlone;
        };
        loop {
            match extract.step().await {
                Ok(ExtractStep::File(file)) if *file.source_path == *path => {
                    return Taken::Stream(extract.current_stream());
                }
                // Passed on the way (the next step lets it go): a later ask
                // for it reads alone.
                Ok(ExtractStep::File(_) | ExtractStep::Draining) => {}
                Ok(ExtractStep::Done) => break,
                Err(e) => {
                    log::debug!(target: "transfer", "One pass over the selected files stopped, so the rest read alone: {}", LogError(&e));
                    break;
                }
            }
            // Between chunks of the drain, and between passed files.
            if state.stop_or_park_async().await {
                // Dropping the extract stops its decode.
                pass.extract = Extract::Spent;
                return Taken::Stopped;
            }
        }
        pass.extract = Extract::Spent;
        Taken::ReadAlone
    }
}

/// What [`SequentialBatch::take`] hands a file's first open.
pub(super) enum Taken {
    /// The file's bytes, from the one pass.
    Stream(Box<dyn VolumeReadStream>),
    /// Read the file the usual way.
    ReadAlone,
    /// The copy stopped while the pass drained on the way to it.
    Stopped,
}

/// Through a whole copy: a folder and a multi-file selection decode in one pass.
#[cfg(test)]
#[path = "copy_sequential_batch_tests.rs"]
mod copy_tests;
#[cfg(test)]
#[path = "sequential_batch_tests.rs"]
mod tests;
