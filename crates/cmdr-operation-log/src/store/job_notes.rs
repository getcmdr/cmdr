//! What an operation was doing, in the write engine's words, and whether somebody stopped it
//! (`operations.job`, `job_run`, and `stopped_on_purpose`, outside the ladder; `DETAILS.md` §
//! "Telling the person what a crash cut off"), and the read that finds the ones a crash cut off.

use rusqlite::{Connection, OptionalExtension};

use super::{OPERATION_COLUMNS, OperationLogStoreError, OperationRow, map_operation_row};
use crate::types::{ExecutionStatus, OperationId};

/// What an operation was doing, noted as it opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobNote {
    /// The job it belongs to: a synchronize run journals several operations, and a person started one
    /// job. The operation's own id everywhere else.
    pub run: OperationId,
    /// The write engine's own text. The log never reads it.
    pub text: String,
}

/// What is on record of one operation's job.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Noted {
    pub(crate) job: Option<JobNote>,
    /// Somebody cancelled it, or quit Cmdr over it.
    pub(crate) stopped_on_purpose: bool,
}

/// Every operation still `queued` or `running`: at open, before any engine runs, each
/// one is an operation a crash interrupted (`interrupted.rs`). A scan of `operations`
/// (no index on the status; the table is small next to its items, and this runs once
/// per launch, as `ops_in_rolling_back` does).
pub(crate) fn ops_left_running(conn: &Connection) -> Result<Vec<OperationRow>, OperationLogStoreError> {
    let sql = format!("SELECT {OPERATION_COLUMNS} FROM operations WHERE execution_status IN (?1, ?2)");
    let mut out = Vec::new();
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(rusqlite::params![
        ExecutionStatus::Queued.as_token(),
        ExecutionStatus::Running.as_token()
    ])?;
    while let Some(row) = rows.next()? {
        out.push(map_operation_row(row)?);
    }
    Ok(out)
}

/// What `op_id` has on record. Nothing for an operation from before these were kept.
pub(crate) fn read(conn: &Connection, op_id: &OperationId) -> Result<Noted, OperationLogStoreError> {
    let noted = conn
        .prepare_cached("SELECT job_run, job, stopped_on_purpose FROM operations WHERE op_id = ?1")?
        .query_row(rusqlite::params![op_id], |row| {
            let run: Option<String> = row.get(0)?;
            let text: Option<String> = row.get(1)?;
            Ok(Noted {
                job: run.zip(text).map(|(run, text)| JobNote {
                    run: OperationId::from_wire(run),
                    text,
                }),
                stopped_on_purpose: row.get::<_, Option<bool>>(2)?.unwrap_or(false),
            })
        })
        .optional()?;
    Ok(noted.unwrap_or_default())
}

pub(crate) fn write(conn: &Connection, op_id: &OperationId, job: &JobNote) -> Result<(), OperationLogStoreError> {
    conn.execute(
        "UPDATE operations SET job_run = ?2, job = ?3 WHERE op_id = ?1",
        rusqlite::params![op_id, job.run, job.text],
    )?;
    Ok(())
}

/// Marks what is still under way as stopped on purpose: all of `run`'s operations, or every one.
/// One that ended already keeps its ending and gets no mark.
pub(crate) fn mark_stopped(conn: &Connection, run: Option<&OperationId>) -> Result<(), OperationLogStoreError> {
    conn.execute(
        "UPDATE operations SET stopped_on_purpose = 1
         WHERE execution_status IN (?1, ?2) AND (?3 IS NULL OR op_id = ?3 OR job_run = ?3)",
        rusqlite::params![
            ExecutionStatus::Queued.as_token(),
            ExecutionStatus::Running.as_token(),
            run
        ],
    )?;
    Ok(())
}
