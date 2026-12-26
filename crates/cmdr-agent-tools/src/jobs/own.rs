//! Whose an operation is, for a caller working under a grant: it reads and steers only what it started.
//!
//! ❗ Another's operation has to answer exactly like an id nobody ever had, so a tool asks here FIRST and
//! then takes the same way it takes for an unknown one. ❌ Never "not yours".

use std::collections::HashSet;

use cmdr_operation_log::store::read_operation;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::OperationSnapshot;

use super::journal::read_journal;
use crate::ctx::CallCtx;
use crate::host::Host;
use crate::tool::{Failure, NoRefusal};

/// Which of `ids` the agent behind `call` started: the host's record of live operations first, and the
/// journal for the rest. Empty for a call no agent made. An operation nothing says it started isn't its
/// own, and neither is any while the journal can't be read.
pub async fn own_operations(
    host: &Host,
    call: &CallCtx,
    ids: impl IntoIterator<Item = OperationId>,
) -> HashSet<OperationId> {
    let Some(agent) = &call.agent else {
        return HashSet::new();
    };
    let mut own = HashSet::new();
    let mut ask_the_journal = Vec::new();
    for id in ids {
        // The record first: it lets an entry go only once the journal has it.
        let live = host.operation_credit().and_then(|credits| credits.agent_of(&id));
        match live {
            Some(started_by) if started_by == agent.id => {
                own.insert(id);
            }
            Some(_) => {}
            None => ask_the_journal.push(id),
        }
    }
    if ask_the_journal.is_empty() || host.log_reads().is_none() {
        return own;
    }
    let me = agent.id.to_string();
    let journaled: Result<Vec<OperationId>, Failure<NoRefusal>> = read_journal(host, Vec::new(), move |conn| {
        let mut mine = Vec::new();
        for id in ask_the_journal {
            let row = read_operation(conn, &id)?;
            if row.and_then(|row| row.agent).is_some_and(|agent| agent.id == me) {
                mine.push(id);
            }
        }
        Ok(mine)
    })
    .await;
    own.extend(journaled.unwrap_or_default());
    own
}

/// Whether the caller may hear about `operation_id`: anyone without a grant may, and an agent under one
/// about its own.
pub(super) async fn may_hear_of(host: &Host, call: &CallCtx, operation_id: &OperationId) -> bool {
    call.scope.is_none()
        || own_operations(host, call, [operation_id.clone()])
            .await
            .contains(operation_id)
}

/// The ids in the queue the caller may steer: all of them without a grant.
pub(super) async fn steerable(host: &Host, call: &CallCtx, queue: &[OperationSnapshot]) -> HashSet<OperationId> {
    let ids = queue.iter().map(|op| OperationId::from_wire(op.operation_id.as_str()));
    if call.scope.is_none() {
        return ids.collect();
    }
    own_operations(host, call, ids).await
}
