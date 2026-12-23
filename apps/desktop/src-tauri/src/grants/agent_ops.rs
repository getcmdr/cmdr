//! Which agent each live operation belongs to, in memory: "is this operation mine?" holds from the start of one,
//! before its journal row says so (a queued operation has none until it runs, and with history off none comes).
//!
//! An entry goes once its operation is over AND the journal holds whatever credit it was going to. The map is
//! bounded: past [`MAX_LIVE`] an operation is credited in the journal alone.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_grants::AgentId;
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::types::{OperationAgent, OperationId};
use cmdr_operations::{LifecycleStatus, OperationSnapshot};

use crate::ignore_poison::IgnorePoison;

/// The most operations held at once.
pub(crate) const MAX_LIVE: usize = 1_024;

/// Where an entry's operation stands, as far as its removal goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The call that credited it is still starting it, so its absence from the queue says nothing.
    Starting,
    /// Started: once the queue no longer holds it, it's over.
    Started,
    /// Over, waiting for the journal to have stored its credit.
    Closing,
}

/// The live operations agents started.
#[derive(Default)]
pub(crate) struct AgentOps(Mutex<HashMap<OperationId, (AgentId, Stage)>>);

/// This app's.
pub(crate) fn agent_ops() -> &'static Arc<AgentOps> {
    static AGENT_OPS: LazyLock<Arc<AgentOps>> = LazyLock::new(Arc::default);
    &AGENT_OPS
}

impl AgentOps {
    /// The agent that started `operation_id`, while it's live. `None` says nothing about an operation that's over
    /// or past the bound: its journal row does.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "a granted agent's own operations (G4b2, G10) are what asks")
    )]
    pub(crate) fn agent_of(&self, operation_id: &OperationId) -> Option<AgentId> {
        self.0.lock_ignore_poison().get(operation_id).map(|(agent, _)| *agent)
    }

    /// `operation_id` is `agent`'s, and about to start or just started. The first agent stands.
    pub(crate) fn credit(&self, operation_id: &OperationId, agent: AgentId) {
        let mut entries = self.0.lock_ignore_poison();
        if entries.len() < MAX_LIVE {
            entries.entry(operation_id.clone()).or_insert((agent, Stage::Starting));
        }
    }

    /// The call is done starting `operation_id`: from here the queue letting go of it means it's over, and
    /// `is_live` says whether it still holds it.
    pub(crate) fn started(
        self: &Arc<Self>,
        operation_id: &OperationId,
        log: &OperationLog,
        is_live: impl FnOnce(&OperationId) -> bool,
    ) {
        // Marked BEFORE the look, so an end that comes between the two is the sweep's.
        self.mark(std::slice::from_ref(operation_id), Stage::Started);
        if !is_live(operation_id) {
            // Also for an operation past the bound: the journal may hold a credit for it.
            self.close(vec![operation_id.clone()], log);
        }
    }

    /// The queue changed: closes every started operation it no longer holds.
    pub(crate) fn sweep(self: &Arc<Self>, queue: &[OperationSnapshot], log: &OperationLog) {
        let over: Vec<OperationId> = {
            let entries = self.0.lock_ignore_poison();
            if entries.is_empty() {
                return;
            }
            let live: HashSet<&str> = queue
                .iter()
                .filter(|op| is_live(op.status))
                .map(|op| op.operation_id.as_str())
                .collect();
            entries
                .iter()
                .filter(|(id, (_, stage))| *stage == Stage::Started && !live.contains(id.as_str()))
                .map(|(id, _)| id.clone())
                .collect()
        };
        if !over.is_empty() {
            self.close(over, log);
        }
    }

    /// These are over: their entries go once the journal stored their credits, at once when it keeps none.
    ///
    /// ❌ Never waits: [`Self::sweep`] runs inside the queue's own announcement, which a person's Cancel stands
    /// behind. A writer too far behind to be asked is asked again at the queue's next change.
    fn close(self: &Arc<Self>, over: Vec<OperationId>, log: &OperationLog) {
        self.mark(&over, Stage::Closing);
        let Some(writer) = log.writer() else {
            return self.remove(&over);
        };
        let (ops, stored) = (Arc::clone(self), over.clone());
        match writer.release_attributions(over.clone(), Box::new(move || ops.remove(&stored))) {
            Ok(true) => {}
            Ok(false) => self.mark(&over, Stage::Started),
            Err(_) => self.remove(&over),
        }
    }

    fn mark(&self, operation_ids: &[OperationId], to: Stage) {
        let mut entries = self.0.lock_ignore_poison();
        for id in operation_ids {
            if let Some((_, stage)) = entries.get_mut(id) {
                *stage = to;
            }
        }
    }

    fn remove(&self, operation_ids: &[OperationId]) {
        let mut entries = self.0.lock_ignore_poison();
        for id in operation_ids {
            entries.remove(id);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock_ignore_poison().len()
    }
}

/// Whether a queue row's operation can still do something. A failed one stays listed until a person dismisses it.
pub(crate) fn is_live(status: LifecycleStatus) -> bool {
    match status {
        LifecycleStatus::Queued | LifecycleStatus::Running | LifecycleStatus::Paused => true,
        LifecycleStatus::Done | LifecycleStatus::Cancelled | LifecycleStatus::Failed => false,
    }
}

/// An agent as the journal records it.
pub(crate) fn journaled(agent: &cmdr_grants::AgentRef) -> OperationAgent {
    OperationAgent {
        id: agent.id.to_string(),
        name: agent.name.clone(),
        verified: agent.verified,
        client_name: agent.client_name.as_ref().map(|name| name.as_str().to_string()),
    }
}

#[cfg(test)]
#[path = "agent_ops_tests.rs"]
mod tests;
