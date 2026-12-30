//! What the last few moves that were canceled or stopped had brought over, for the same job asked for again
//! without a row's Retry: the next ⌘V of a cut (#2681). A canceled one has no row at all.
//!
//! It's the very record "Move the rest" goes by (`types/landed_before.rs`), made by the same code
//! (`routing/retry.rs`), so the new operation does all of it the same way: what landed and is unchanged stays,
//! and both files are compared before an original goes (`both_places.rs`). ❌ Nothing here decides about a
//! file.
//!
//! ❗ In memory only, and any doubt means no record: the new operation then asks about every file, as a first
//! one does. `DETAILS.md` § "Pasting a cut again".

use std::collections::VecDeque;
use std::sync::{Arc, Weak};

use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::OperationId;

use super::Operations;
use super::types::{LandedBefore, VolumeCopyConfig};

/// How many stopped moves are remembered. The clipboard holds one cut, whose paste is seldom followed by
/// this many other stopped moves; one that's forgotten asks.
const REMEMBERED: usize = 8;

/// Between which places a job runs, as its start names them once each path is at its share's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ends {
    pub(crate) source: VolumeId,
    pub(crate) destination: VolumeId,
    /// The folder it lands in. ❗ By its text: another spelling is another folder until somebody proves
    /// otherwise, and then the person is asked.
    pub(crate) folder: String,
}

/// The two volumes that served a job. ❗ A drive that was pulled out and came back has a new one under the
/// same id, and may have lost what it had only in its cache.
// DEFAULT-OK: nobody served it, which is no volume of now either.
#[derive(Clone, Default)]
pub(crate) struct Served(Option<(Weak<dyn Volume>, Weak<dyn Volume>)>);

impl Served {
    /// The ones registered now.
    pub(crate) fn now(engine: &Operations, ends: &Ends) -> Self {
        let volumes = engine.host().volumes();
        let get = |id: &VolumeId| volumes.get(id).map(|volume| Arc::downgrade(&volume));
        Self(get(&ends.source).zip(get(&ends.destination)))
    }

    /// Whether the same two serve both ids still.
    fn still(&self, engine: &Operations, ends: &Ends) -> bool {
        let volumes = engine.host().volumes();
        let is_it = |was: &Weak<dyn Volume>, id: &VolumeId| matches!((was.upgrade(), volumes.get(id)), (Some(was), Some(now)) if Arc::ptr_eq(&was, &now));
        let Some((source, destination)) = &self.0 else {
            return false;
        };
        is_it(source, &ends.source) && is_it(destination, &ends.destination)
    }
}

/// What one stopped move brought, and between which places.
#[derive(Clone)]
pub(crate) struct StoppedMove {
    pub(crate) ends: Ends,
    pub(crate) served: Served,
    pub(crate) landed: LandedBefore,
}

/// The last few, the newest last.
// DEFAULT-OK: none was stopped yet.
#[derive(Default)]
pub(crate) struct StoppedMoves(VecDeque<(OperationId, StoppedMove)>);

impl StoppedMoves {
    pub(crate) fn remember(&mut self, operation_id: &OperationId, stopped: StoppedMove) {
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((operation_id.clone(), stopped));
    }

    pub(crate) fn of(&self, operation_id: &OperationId) -> Option<StoppedMove> {
        let mut known = self.0.iter().rev();
        known
            .find(|(id, _)| id == operation_id)
            .map(|(_, stopped)| stopped.clone())
    }
}

impl Operations {
    /// `config` for a move between `ends`, with what the one it goes on from brought. ❗ With nothing when
    /// that was another job, or a volume went away since.
    pub(crate) fn going_on(&self, mut config: VolumeCopyConfig, ends: &Ends) -> VolumeCopyConfig {
        if let Some(earlier) = config.landed_before.by.take() {
            let stopped = self.manager().stopped_move(&earlier);
            let same = stopped.filter(|stopped| stopped.ends == *ends && stopped.served.still(self, ends));
            log::info!(target: "move", "goes on from op={earlier}: {}", same.is_some());
            config.landed_before = same.map(|stopped| stopped.landed).unwrap_or_default();
        }
        config
    }
}

#[cfg(test)]
#[path = "stopped_moves_tests.rs"]
mod tests;
