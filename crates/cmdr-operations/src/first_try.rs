//! What a stopped or canceled copy or move had brought over, for the same job asked for again without its
//! row's Retry: the next ⌘V of a cut (#2681).
//!
//! It's the very record "Move the rest" goes by (`types/landed_before.rs`), made by the same code
//! (`routing/retry.rs`), so the new operation does all of it the same way: what landed and is unchanged stays,
//! and a move compares both files before an original goes (`both_places.rs`). ❌ Nothing here decides about a
//! file.
//!
//! ❗ In memory only, and any doubt means no record: the new operation then asks about every file, as a first
//! one does. `DETAILS.md` § "Pasting a cut again".

use std::sync::{Arc, Weak};

use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::OperationId;

use super::Operations;
use super::types::{Ends, FirstTry, LandedBefore, Served, Tried, VolumeCopyConfig, WriteOperationError};
use crate::brought_before::landed_whole;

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

impl FirstTry {
    /// `None` when nobody vouches for what landed.
    pub(crate) fn new(ends: Ends, served: Served, landed: LandedBefore) -> Option<Self> {
        landed.all.as_ref()?;
        Some(Self(Arc::new(Tried { ends, served, landed })))
    }

    /// What it brought, for a start between `ends`. `None` when that's another job, or a volume went away
    /// since.
    pub(crate) fn landed_for(&self, engine: &Operations, ends: &Ends) -> Option<LandedBefore> {
        let is_the_same = self.0.ends == *ends && self.0.served.still(engine, ends);
        is_the_same.then(|| self.0.landed.clone())
    }
}

impl Operations {
    /// `config` for a move into `folder`, with what the try it goes on from brought, if this is that job.
    pub(crate) fn going_on(
        &self,
        mut config: VolumeCopyConfig,
        source: &VolumeId,
        destination: &VolumeId,
        folder: &str,
    ) -> VolumeCopyConfig {
        if let Some(first) = config.goes_on_from.take() {
            let ends = Ends {
                source: source.clone(),
                destination: destination.clone(),
                folder: folder.to_owned(),
            };
            let landed = first.landed_for(self, &ends);
            log::info!(target: "move", "goes on from an earlier try: {}", landed.is_some());
            config.landed_before = landed.unwrap_or_default();
        }
        config
    }

    /// What the copy or move `operation_id` brought, for the same job asked for again: hand it to that
    /// start as `VolumeCopyConfig::goes_on_from`. `error` is what stopped it, `None` for a Cancel. ❗ Ask it
    /// from the terminal event, while the operation is still known, and ❌ not once a rollback took anything
    /// back.
    ///
    /// `None` when nobody can vouch for it: a drive was pulled out, or a write wasn't confirmed.
    pub fn first_try(&self, operation_id: &OperationId, error: Option<&WriteOperationError>) -> Option<FirstTry> {
        let state = self.registry().get(operation_id)?;
        if !error.is_none_or(landed_whole) || state.is_in_doubt_about_what_landed() {
            return None;
        }
        self.manager().start_of(operation_id)?.first_try(&state.what_stayed()?)
    }
}

#[cfg(test)]
#[path = "first_try_tests.rs"]
mod tests;
