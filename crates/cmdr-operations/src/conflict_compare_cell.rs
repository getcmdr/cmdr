//! The slot's half of comparing a clash's two files (`conflict_compare.rs`):
//! the clash's readable sides, which the slot keeps beside the question, and
//! where a requested comparison of them stands ([`CompareCell`]). Plain data
//! with no engine state, so the slot holds it without reaching the driver that
//! runs the comparison.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{EntryKind, Volume};
use tokio_util::sync::CancellationToken;

use super::types::{CompareRefusal, ConflictCompareStatus, ConflictCompareVerdict, ConflictId};

/// One file of a clash, as the engine reads it.
#[derive(Clone)]
pub(crate) struct ClashFile {
    pub(crate) volume: Arc<dyn Volume>,
    pub(crate) path: AppPathBuf,
    /// Its size, when the clash knows it.
    pub(crate) size: Option<u64>,
}

/// A clash's two files, readable. Kept in the conflict slot while the clash is
/// on screen, ❌ never on the wire.
#[derive(Clone)]
pub(crate) struct ClashReadSides {
    pub(crate) source: ClashFile,
    pub(crate) destination: ClashFile,
}

impl ClashReadSides {
    /// The size both files share: `None` when either is unknown or they
    /// differ.
    pub(crate) fn shared_size(&self) -> Option<u64> {
        match (self.source.size, self.destination.size) {
            (Some(source), Some(destination)) if source == destination => Some(source),
            _ => None,
        }
    }
}

/// The two files of a clash, when both sides are plain files the engine can
/// read: `None` for a folder or a link on either side, or a kind nobody knows.
pub(crate) fn readable_sides(
    source: (EntryKind, ClashFile),
    destination: (EntryKind, ClashFile),
) -> Option<ClashReadSides> {
    match (source, destination) {
        ((EntryKind::File, source), (EntryKind::File, destination)) => Some(ClashReadSides { source, destination }),
        _ => None,
    }
}

/// `sides` when skip identical could find them identical: two plain files
/// whose sizes are known and equal. Two sizes that differ, or one unknown, are
/// never compared (and never skipped).
pub(crate) fn identical_candidate(sides: Option<ClashReadSides>) -> Option<ClashReadSides> {
    sides.filter(|sides| sides.shared_size().is_some())
}

/// A clash's readable sides and where comparing them stands, held in the
/// conflict slot beside the question.
pub(crate) struct CompareCell {
    sides: Option<Arc<ClashReadSides>>,
    run: CompareRun,
}

enum CompareRun {
    /// Never compared.
    Never,
    Running {
        run: u64,
        cancel: CancellationToken,
        bytes_compared: u64,
    },
    Settled {
        verdict: ConflictCompareVerdict,
        bytes_compared: u64,
    },
}

/// What one started comparison runs under.
pub(crate) struct CompareTicket {
    pub(crate) run: u64,
    pub(crate) sides: Arc<ClashReadSides>,
    pub(crate) cancel: CancellationToken,
}

impl CompareCell {
    pub(crate) fn new(sides: Option<ClashReadSides>) -> Self {
        Self {
            sides: sides.map(Arc::new),
            run: CompareRun::Never,
        }
    }

    /// Starts run `run`, unless the clash has nothing to compare or a run is
    /// already going. A settled one is compared again (an unreadable side may
    /// read now).
    pub(crate) fn begin(&mut self, run: u64) -> Result<CompareTicket, CompareRefusal> {
        let sides = self.sides.as_ref().ok_or(CompareRefusal::NotComparable)?;
        if matches!(self.run, CompareRun::Running { .. }) {
            return Err(CompareRefusal::AlreadyRunning);
        }
        let cancel = CancellationToken::new();
        self.run = CompareRun::Running {
            run,
            cancel: cancel.clone(),
            bytes_compared: 0,
        };
        Ok(CompareTicket {
            run,
            sides: Arc::clone(sides),
            cancel,
        })
    }

    pub(crate) fn progress(&mut self, of: u64, bytes: u64) {
        if let CompareRun::Running {
            run, bytes_compared, ..
        } = &mut self.run
            && *run == of
        {
            *bytes_compared = bytes;
        }
    }

    pub(crate) fn settle(&mut self, of: u64, verdict: ConflictCompareVerdict) {
        if let CompareRun::Running {
            run, bytes_compared, ..
        } = &self.run
            && *run == of
        {
            self.run = CompareRun::Settled {
                verdict,
                bytes_compared: *bytes_compared,
            };
        }
    }

    /// Stops a running comparison; `true` when one was running.
    pub(crate) fn cancel(&self) -> bool {
        match &self.run {
            CompareRun::Running { cancel, .. } => {
                cancel.cancel();
                true
            }
            CompareRun::Never | CompareRun::Settled { .. } => false,
        }
    }

    pub(crate) fn status(&self, conflict_id: ConflictId) -> Option<ConflictCompareStatus> {
        let total_bytes = self.sides.as_ref().and_then(|sides| sides.shared_size());
        let (bytes_compared, verdict) = match &self.run {
            CompareRun::Never => return None,
            CompareRun::Running { bytes_compared, .. } => (*bytes_compared, None),
            CompareRun::Settled {
                verdict,
                bytes_compared,
            } => (*bytes_compared, Some(*verdict)),
        };
        Some(ConflictCompareStatus {
            conflict_id,
            bytes_compared,
            total_bytes,
            verdict,
        })
    }
}
