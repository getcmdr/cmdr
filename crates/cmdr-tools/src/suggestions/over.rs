//! `propose_suggestions`' checks over whatever facts and volumes a caller holds: the app's, or a test's own world.

use std::sync::Arc;

use cmdr_agent_tools::place::VolumeFacts;
use cmdr_fs::volume::{Volume, VolumeId};
use serde_json::Value;
#[cfg(any(test, feature = "testing"))]
use {
    super::propose::{answer_of, apply_planned_sweep, plan_refusal_content},
    crate::{ToolError, ToolResult},
    cmdr_operation_log::types::Initiator,
    cmdr_suggested_ops::SelectorIndex,
};

use super::input::{PlanRefusal, PlannedSweep, check_own_names, plan_sweep};

/// Everything a call goes through before the first write: its shape, its places over `facts`, its names, and one
/// stat per hand-listed source through the volume `registered` answers.
pub(super) async fn plan_over(
    params: &Value,
    now: i64,
    facts: &VolumeFacts,
    registered: impl Fn(&VolumeId) -> Option<Arc<dyn Volume>>,
) -> Result<PlannedSweep, PlanRefusal> {
    let mut planned = plan_sweep(params, now, facts)?;
    check_own_names(&planned, &registered)?;
    // Off the database thread: it's volume I/O, bounded by its own deadline.
    super::snapshot::freeze_named_sources(&mut planned, &registered).await;
    Ok(planned)
}

/// [`propose_in_thread`](super::propose::propose_in_thread) over facts, volumes, an index, and a store of the caller's own, at `now`: the same plan, the
/// same write, and the same answers, with no app.
#[cfg(any(test, feature = "testing"))]
pub(crate) async fn propose_over(
    db_path: &std::path::Path,
    conversation_id: i64,
    params: &Value,
    world: &ProposeWorld<'_>,
) -> ToolResult {
    let planned = match plan_over(params, world.now, world.facts, |_| Some(Arc::clone(world.volume))).await {
        Ok(planned) => planned,
        Err(refusal) => return Ok(plan_refusal_content(&refusal)),
    };
    let conn = cmdr_main_db::open_write_connection(db_path).map_err(|e| ToolError::internal(e.to_string()))?;
    answer_of(apply_planned_sweep(
        &conn,
        world.index,
        planned,
        Some(conversation_id),
        Initiator::Agent,
        world.now,
    ))
}

/// What [`propose_over`] checks a call against.
#[cfg(any(test, feature = "testing"))]
pub(crate) struct ProposeWorld<'a> {
    /// Unix seconds: what an age predicate counts from.
    pub now: i64,
    pub facts: &'a VolumeFacts,
    /// The one volume every source is on.
    pub volume: &'a Arc<dyn Volume>,
    pub index: &'a (dyn SelectorIndex + Sync),
}
