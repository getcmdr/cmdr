//! The app's answer to `OperationCredit`: the agent goes into the operation log, and into `AgentOps` while the
//! operation is live. Nothing here waits for the operation or can fail it.

use crate::tools::from_app::from_app;
use std::sync::Arc;

use cmdr_agent_tools::OperationCredit;
use cmdr_grants::{AgentId, AgentRef};
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::Operations;

use crate::tools::ToolCtx;
use cmdr_agent_tools::granted::ops::{self as agent_ops, AgentOps};

/// Credits kept for one engine's operations, in the log that engine journals into.
pub(crate) struct AppOperationCredit {
    log: OperationLog,
    ops: Arc<AgentOps>,
    engine: Operations,
}

impl AppOperationCredit {
    /// Over `engine`, noting live operations in `ops`.
    pub(crate) fn over(engine: Operations, ops: Arc<AgentOps>) -> Self {
        Self {
            log: engine.operation_log().clone(),
            ops,
            engine,
        }
    }
}

impl OperationCredit for AppOperationCredit {
    fn credit(&self, operation_id: &OperationId, agent: &AgentRef) {
        self.ops.credit(operation_id, agent.id);
        // No writer is a log that never opened: there's no history to credit.
        if let Some(writer) = self.log.writer()
            && let Err(e) = writer.attribute_operation(operation_id, agent_ops::journaled(agent))
        {
            log::warn!(target: "operation_log", "couldn't credit an operation to its agent: {e}");
        }
    }

    fn started(&self, operation_id: &OperationId) {
        self.ops.started(operation_id, &self.log, |id| {
            self.engine
                .list_operations()
                .iter()
                .any(|op| op.operation_id == id.as_str() && agent_ops::is_live(op.status))
        });
    }

    fn agent_of(&self, operation_id: &OperationId) -> Option<AgentId> {
        self.ops.agent_of(operation_id)
    }
}

/// Credits an operation an app-side tool started to the agent behind its call, if one is.
#[allow(
    dead_code,
    reason = "off macOS nothing calls it: the pane `tag` tool, the one that starts something itself, is macOS's"
)]
pub(crate) fn credit_to_caller(ctx: &ToolCtx, operation_id: &OperationId) {
    let (Some(agent), Some(engine)) = (ctx.agent(), (from_app().engines.operations)()) else {
        return;
    };
    let seam = AppOperationCredit::over(engine.clone(), Arc::clone(crate::grants::agent_ops::agent_ops()));
    seam.credit(operation_id, &agent.agent_ref());
    seam.started(operation_id);
}

#[cfg(test)]
#[path = "operation_credit_tests.rs"]
mod tests;
