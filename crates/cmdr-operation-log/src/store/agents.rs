//! Which outside agent an operation is credited to: the `operation_agents` rows.

use rusqlite::{Connection, OptionalExtension};

use super::{OperationLogStoreError, OperationRow};
use crate::types::{OperationAgent, OperationId};

/// The agent `op_id` is credited to, or `None`: a person's operation, Ask Cmdr's, or one from
/// before the journal recorded agents.
pub(super) fn read(conn: &Connection, op_id: &OperationId) -> Result<Option<OperationAgent>, OperationLogStoreError> {
    Ok(conn
        .prepare_cached("SELECT agent_id, agent_label, verified, client_name FROM operation_agents WHERE op_id = ?1")?
        .query_row(rusqlite::params![op_id], |row| {
            Ok(OperationAgent {
                id: row.get(0)?,
                name: row.get(1)?,
                verified: row.get(2)?,
                client_name: row.get(3)?,
            })
        })
        .optional()?)
}

/// Put each row's agent on it. ❌ Never fails the read it's part of: a rollback reads its
/// operation through this, and who did something decides nothing about undoing it. What can't
/// be read logs once and reads as no agent.
pub(super) fn fill(conn: &Connection, rows: &mut [OperationRow]) {
    for row in rows {
        match read(conn, &row.operation_id()) {
            Ok(agent) => row.agent = agent,
            Err(e) => {
                log::warn!(target: "operation_log", "couldn't read which agent did {}: {e}", row.op_id);
                return;
            }
        }
    }
}

/// Credit `op_id` to `agent`; the first credit stands. The operation's row has to exist (a
/// foreign key).
pub(crate) fn insert(
    conn: &Connection,
    op_id: &OperationId,
    agent: &OperationAgent,
) -> Result<(), OperationLogStoreError> {
    conn.prepare_cached(
        "INSERT INTO operation_agents (op_id, agent_id, agent_label, verified, client_name)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (op_id) DO NOTHING",
    )?
    .execute(rusqlite::params![
        op_id,
        agent.id,
        agent.name,
        agent.verified,
        agent.client_name
    ])?;
    Ok(())
}
