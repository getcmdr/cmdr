//! What the last few moves that were canceled or stopped had brought over, for the same job asked for again
//! without a row's Retry: the next ⌘V of a cut (#2681). A canceled one has no row in the queue.
//!
//! It's the very record "Move the rest" goes by (`types/landed_before.rs`), made by the same code
//! (`routing/retry.rs`), so the new operation does all of it the same way: what landed and is unchanged stays,
//! and both files are compared before an original goes (`both_places.rs`). ❌ Nothing here decides about a
//! file.
//!
//! A canceled one keeps its way to start again here too, for the button beside what its Cancel says (#261). So
//! the button and the clipboard go by one record, and whichever starts the rest takes it from the other.
//!
//! ❗ In memory only, and any doubt means no record: the new operation then asks about every file, as a first
//! one does. `DETAILS.md` § "Pasting a cut again".

use std::collections::VecDeque;
use std::sync::{Arc, Weak};

use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::OperationId;

use super::{RetainedFailure, StartAgain};
use crate::Operations;
use crate::host::EngineHost;
use crate::types::{LandedBefore, VolumeCopyConfig};

/// How many stopped moves, and canceled copies, are remembered. The clipboard holds one cut, whose paste is seldom followed by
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

    /// Whether the same two serve both ids still. ❗ It asks the host, so ❌ not under an engine lock.
    pub(crate) fn still(&self, host: &EngineHost, ends: &Ends) -> bool {
        let volumes = host.volumes();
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
    /// Its whole start again, leaving alone what `landed`: what a canceled one's button starts.
    pub(crate) rest: Arc<dyn StartAgain>,
}

/// What's known of one that stopped.
pub(super) enum Known {
    Brought {
        stopped: StoppedMove,
        /// The way on that its canceled dialog offers, as a kept row has one. ❌ Never in the queue: a cancel is
        /// no failure to read about.
        canceled: Option<Box<RetainedFailure>>,
        /// Somebody is starting its rest right now. ❗ Here and not on the row alone, which can be dismissed
        /// meanwhile.
        claimed: bool,
    },
    /// Its rest started as this operation, which hands on what both brought.
    WentOnAs(OperationId),
    /// A rest that was canceled while it waited in the queue: all there is to know is this one's still.
    NeverBegan(OperationId),
}

impl Known {
    /// Whether a canceled one's dialog offers its rest.
    pub(super) fn has_a_button(&self) -> bool {
        matches!(self, Self::Brought { canceled: Some(canceled), .. } if canceled.retry.is_some())
    }
}

/// The last few, the newest last.
// DEFAULT-OK: none was stopped yet.
#[derive(Default)]
pub(crate) struct StoppedMoves(VecDeque<(OperationId, Known)>);

impl StoppedMoves {
    pub(crate) fn remember(
        &mut self,
        operation_id: &OperationId,
        stopped: StoppedMove,
        canceled: Option<RetainedFailure>,
    ) {
        let known = Known::Brought {
            stopped,
            canceled: canceled.map(Box::new),
            claimed: false,
        };
        self.keep(operation_id, known);
    }

    fn keep(&mut self, operation_id: &OperationId, known: Known) {
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((operation_id.clone(), known));
    }

    fn known(&self, operation_id: &OperationId) -> Option<&Known> {
        let mut known = self.0.iter().rev();
        known.find(|(id, _)| id == operation_id).map(|(_, known)| known)
    }

    /// What `operation_id` brought. ❗ Once its rest started, that's what the rest's own stop says: nothing while
    /// it runs, or the same job would be under way twice. With the one whose word it is, since that's whose button
    /// offers the same.
    pub(crate) fn of(&self, operation_id: &OperationId) -> Option<(OperationId, StoppedMove)> {
        let mut at = operation_id;
        // Each step is one of the few kept, so more steps than those would be a circle.
        for _ in 0..=REMEMBERED {
            match self.known(at)? {
                Known::Brought { stopped, .. } => return Some((at.clone(), stopped.clone())),
                Known::WentOnAs(next) | Known::NeverBegan(next) => at = next,
            }
        }
        None
    }

    /// Whose button `operation_id`'s is: its own, but for a rest that never began.
    pub(crate) fn stands_for(&self, operation_id: &OperationId) -> OperationId {
        let mut at = operation_id;
        // As in `of`.
        for _ in 0..REMEMBERED {
            match self.known(at) {
                Some(Known::NeverBegan(earlier)) => at = earlier,
                _ => break,
            }
        }
        at.clone()
    }

    /// The way on from the canceled `operation_id`.
    pub(crate) fn canceled(&self, operation_id: &OperationId) -> Option<&RetainedFailure> {
        match self.known(operation_id)? {
            Known::Brought { canceled, .. } => canceled.as_deref(),
            Known::WentOnAs(_) | Known::NeverBegan(_) => None,
        }
    }

    pub(crate) fn canceled_mut(&mut self, operation_id: &OperationId) -> Option<&mut RetainedFailure> {
        let mut known = self.0.iter_mut().rev();
        match known.find(|(id, _)| id == operation_id) {
            Some((_, Known::Brought { canceled, .. })) => canceled.as_deref_mut(),
            _ => None,
        }
    }

    /// Takes the rest of `operation_id` for one start. `Some(false)` when another has it, or it started already;
    /// `None` when nothing is known of it.
    pub(crate) fn claim(&mut self, operation_id: &OperationId) -> Option<bool> {
        let mut known = self.0.iter_mut().rev();
        match known.find(|(id, _)| id == operation_id)? {
            (_, Known::Brought { claimed, .. }) => Some(!std::mem::replace(claimed, true)),
            (_, Known::WentOnAs(_) | Known::NeverBegan(_)) => Some(false),
        }
    }

    /// The start that claimed it was refused.
    pub(crate) fn give_back(&mut self, operation_id: &OperationId) {
        for (_, known) in self.0.iter_mut().filter(|(id, _)| id == operation_id) {
            if let Known::Brought { claimed, .. } = known {
                *claimed = false;
            }
        }
    }

    /// The rest of `operation_id` started as `rest`, so neither its button nor the clipboard starts it again. What
    /// was known of it, for [`Self::stands_again`].
    pub(super) fn went_on_as(&mut self, operation_id: &OperationId, rest: &OperationId) -> Option<Known> {
        let mut known = self.0.iter_mut().rev();
        let (_, known) = known.find(|(id, _)| id == operation_id)?;
        Some(std::mem::replace(known, Known::WentOnAs(rest.clone())))
    }

    /// `rest` never began, so `earlier` is as it was `before`, and whoever goes by `rest` goes by that one.
    pub(super) fn stands_again(&mut self, earlier: &OperationId, rest: &OperationId, before: Option<Known>) {
        if let Some(mut before) = before {
            if let Known::Brought { canceled, claimed, .. } = &mut before {
                *claimed = false;
                if let Some(canceled) = canceled {
                    canceled.retrying = false;
                }
            }
            // The newest again, or the room `rest` takes could be this one's.
            self.0.retain(|(id, _)| id != earlier);
            self.keep(earlier, before);
        }
        self.keep(rest, Known::NeverBegan(earlier.clone()));
    }
}

impl Operations {
    /// `config` for a move between `ends`, with what the one it goes on from brought. ❗ With nothing when
    /// that was another job, a volume went away since, or its button started the rest already. Also the one it
    /// goes on from, for [`Self::went_on`] once the start said how it went.
    pub(crate) fn going_on(
        &self,
        mut config: VolumeCopyConfig,
        ends: &Ends,
    ) -> (VolumeCopyConfig, Option<OperationId>) {
        let Some(earlier) = config.landed_before.by.take() else {
            return (config, None);
        };
        let stopped = self.manager().stopped_move(&earlier);
        let same = stopped.filter(|(_, stopped)| stopped.ends == *ends && stopped.served.still(self.host(), ends));
        let same = same.filter(|(last, _)| self.manager().claims_the_rest(last));
        log::info!(target: "move", "goes on from op={earlier}: {}", same.is_some());
        let (last, landed) = same.map(|(last, stopped)| (last, stopped.landed)).unzip();
        config.landed_before = landed.unwrap_or_default();
        (config, last)
    }

    /// The start that goes on from `earlier` said how it went: it runs as `started`, or was refused.
    pub(crate) fn went_on(&self, earlier: Option<&OperationId>, started: Option<&OperationId>) {
        if let Some(earlier) = earlier {
            self.manager().rest_was_claimed(earlier, started);
        }
    }
}

#[cfg(test)]
#[path = "stopped_moves_tests.rs"]
mod tests;
