//! The `OperationCredit` seam: which outside agent started an operation, told to the host beside the start.
//!
//! The write engine never hears of an agent: it takes an `Initiator` and answers an operation id. So a tool that starts
//! something makes a [`Credited`] for the id, and the host keeps the pair (the app in its journal and in memory).

use std::sync::Arc;

use cmdr_grants::{AgentId, AgentRef};
use cmdr_operation_log::types::OperationId;

use super::Host;
use crate::ctx::CallCtx;

/// Where an agent's operations are credited to it. Neither method can fail or hold up the operation: the host logs what
/// it can't keep.
pub trait OperationCredit: Send + Sync {
    /// `operation_id` is `agent`'s. It may not have begun: an operation the call names up front is credited first.
    fn credit(&self, operation_id: &OperationId, agent: &AgentRef);

    /// The call that credited `operation_id` is done starting it. It may be running, waiting in the queue, over, or
    /// never begun; a host that keeps a credit only while its operation is live checks now.
    fn started(&self, operation_id: &OperationId);

    /// The agent that started `operation_id`, while the host's record of live operations holds it. `None` says
    /// nothing about one that's over or that it had no room for: the journal does.
    fn agent_of(&self, operation_id: &OperationId) -> Option<AgentId>;
}

/// One operation credited to the call's agent, from here until it drops. For a call no agent made (Ask Cmdr, the debug
/// HTTP door), and on a host without the seam, it does nothing.
///
/// **A guard, because a call can end without returning**: a client that disconnects drops its call mid-await. Make it
/// BEFORE an engine call that takes an operation id (it runs inside the await), and right after one that answers an id
/// (the operation is on its own by then).
#[must_use = "bind it to a name, so it lives across the start"]
pub(crate) struct Credited(Option<(Arc<dyn OperationCredit>, OperationId)>);

impl Credited {
    /// Credits `operation_id` to the agent behind `call`.
    pub(crate) fn to(host: &Host, call: &CallCtx, operation_id: &OperationId) -> Self {
        Self(host.operation_credit().zip(call.agent.as_ref()).map(|(seam, agent)| {
            seam.credit(operation_id, agent);
            (Arc::clone(seam), operation_id.clone())
        }))
    }

    /// [`Self::started`] for an operation another task starts: what it hands the id to.
    pub(crate) fn later(host: &Host, call: &CallCtx) -> impl FnMut(&OperationId) + Send + 'static {
        let credit = host.operation_credit().cloned().zip(call.agent.clone());
        move |operation_id| {
            if let Some((seam, agent)) = &credit {
                seam.credit(operation_id, agent);
                seam.started(operation_id);
            }
        }
    }

    /// [`Self::to`] for an operation that's already on its own, by the id its start answered.
    pub(crate) fn started(host: &Host, call: &CallCtx, operation_id: &OperationId) {
        drop(Self::to(host, call, operation_id));
    }

    /// [`Self::started`] for the id a start answered in, as text; hands it back typed.
    pub(crate) fn started_as(host: &Host, call: &CallCtx, answered: String) -> OperationId {
        let operation_id = OperationId::from_wire(answered);
        Self::started(host, call, &operation_id);
        operation_id
    }
}

#[cfg(all(test, unix))] // the write cells place real paths under `/`
impl Host {
    /// This host with `seam` hearing its credits, for the cells whose host another module builds.
    pub(crate) fn crediting(mut self, seam: Arc<dyn OperationCredit>) -> Self {
        self.operation_credit = Some(seam);
        self
    }
}

impl Drop for Credited {
    fn drop(&mut self) {
        if let Some((seam, operation_id)) = &self.0 {
            seam.started(operation_id);
        }
    }
}
