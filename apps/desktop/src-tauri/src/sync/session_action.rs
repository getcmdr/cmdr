//! A person's pick for a row: the plan's rules and the cascade. A pick never
//! changes the mode; one past the mode's promise shows as the review's
//! `ModeDeviation`. `DETAILS.md` § "Sessions".

use cmdr_sync::model::{ItemId, PlanAction, SyncPairs};
use cmdr_sync::plan::set_action;

use super::super::error::SyncError;
use super::super::steps::is_reserved;
use super::super::wire::SyncActionChanged;
use super::{State, SyncSessions, next_plan_revision};
use crate::ignore_poison::IgnorePoison;

impl SyncSessions {
    /// The person's action for a row of comparison `generation` (`None`: back to
    /// the plan's), cascading as `plan::set_action` does. Answers the visible rows
    /// it touched; `StaleRows` when the rows were rebuilt since.
    pub(crate) fn set_action(
        &self,
        id: &str,
        generation: u32,
        item: u32,
        action: Option<PlanAction>,
    ) -> Result<SyncActionChanged, SyncError> {
        let session = self.get(id)?;
        let mut guard = session.state.lock_ignore_poison();
        let State {
            compared,
            mode,
            generation: current,
            plan_revision,
            ..
        } = &mut *guard;
        if compared.is_some() && *current != generation {
            return Err(SyncError::StaleRows);
        }
        let c = compared.as_mut().ok_or(SyncError::NotReady)?;
        let item = c.view.item(item).ok_or(SyncError::UnknownItem)?;
        if is_reserved(&c.pairs, &c.left, &c.right, item) {
            return Err(SyncError::SetAsideFolder);
        }
        let action = action.unwrap_or(c.pairs.get(item).default_action);
        let ancestors = ancestors(&c.pairs, item);
        let before: Vec<PlanAction> = ancestors.iter().map(|&a| c.pairs.get(a).action).collect();
        *plan_revision = next_plan_revision();
        set_action(&mut c.pairs, *mode, item, action).map_err(|refusal| SyncError::ActionRefused { refusal })?;
        // The highest folder a copy pulled along, else the row itself.
        let top = ancestors
            .iter()
            .zip(before)
            .rev()
            .find(|(a, was)| c.pairs.get(**a).action != *was)
            .map_or(item, |(a, _)| *a);
        Ok(SyncActionChanged {
            changed: c.view.span(top, item),
            total_rows: c.total_rows(),
        })
    }
}

/// `item`'s folders, nearest first.
fn ancestors(pairs: &SyncPairs, item: ItemId) -> Vec<ItemId> {
    let mut chain = Vec::new();
    let mut next = pairs.get(item).parent;
    while let Some(id) = next {
        chain.push(id);
        next = pairs.get(id).parent;
    }
    chain
}
