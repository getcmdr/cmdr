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
    /// The write engine's own text (`JobSaid` in `crates/cmdr-operations/src/interrupted_jobs.rs`). The log
    /// reads from it what it lists of a job a crash cut off ([`CutOffJob`]), and nothing else.
    pub text: String,
}

/// What a job that a crash cut off was doing, for the history: its rows may name nothing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CutOffJob {
    /// The operation was a part of a synchronize run, whose two folders `name` and `to` are.
    pub in_sync: bool,
    /// The lone item it worked on. `None` for several.
    pub name: Option<String>,
    /// How many items the person had picked, where the job counts them.
    pub items: Option<u32>,
    /// Where it was going, as a person reads it (`~/Movies`, `Backup/Movies`).
    pub to: Option<String>,
}

/// The part of the engine's text that [`CutOffJob`] is made of.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    operation_type: String,
    summary: SaidSummary,
}

#[derive(serde::Deserialize)]
struct SaidSummary {
    source: Option<String>,
    destination: Option<String>,
    items: Option<SaidItems>,
}

#[derive(serde::Deserialize)]
struct SaidItems {
    count: u32,
    names: Vec<String>,
    to: Option<String>,
}

/// What `op_id` was doing when a crash cut it off. `None` where no note says it, or none that reads.
pub(super) fn cut_off(conn: &Connection, op_id: &OperationId) -> Result<Option<CutOffJob>, OperationLogStoreError> {
    let said = read(conn, op_id)?
        .job
        .and_then(|job| serde_json::from_str::<Said>(&job.text).ok());
    Ok(said.map(
        |Said {
             operation_type,
             summary,
         }| match summary.items {
            Some(items) => CutOffJob {
                in_sync: false,
                name: items.names.into_iter().next().filter(|_| items.count == 1),
                items: Some(items.count),
                to: items.to,
            },
            None => CutOffJob {
                in_sync: operation_type == "sync",
                name: summary.source,
                items: None,
                to: summary.destination,
            },
        },
    ))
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
/// per launch, as `ops_in_rolling_back` does). The columns alone, without what
/// `fill_beside_the_row` adds: ending an operation and naming it reads none of that.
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

/// The jobs that wait in the queue, by their id: they have no row in `operations` yet. Made at open where
/// it's missing, outside the ladder, since no earlier version has to know it.
pub(super) const WAITING: &str = "CREATE TABLE IF NOT EXISTS waiting_jobs (
    run  TEXT PRIMARY KEY,
    text TEXT NOT NULL
);";

/// What was still waiting, in the order it joined the queue.
pub(crate) fn waiting(conn: &Connection) -> Result<Vec<JobNote>, OperationLogStoreError> {
    let mut stmt = conn.prepare_cached("SELECT run, text FROM waiting_jobs ORDER BY rowid")?;
    let jobs = stmt.query_map([], |row| {
        Ok(JobNote {
            run: OperationId::from_wire(row.get::<_, String>(0)?),
            text: row.get(1)?,
        })
    })?;
    Ok(jobs.collect::<Result<_, _>>()?)
}

/// `run` waits no more, or none does.
pub(crate) fn stop_waiting(conn: &Connection, run: Option<&OperationId>) -> Result<(), OperationLogStoreError> {
    conn.prepare_cached("DELETE FROM waiting_jobs WHERE ?1 IS NULL OR run = ?1")?
        .execute(rusqlite::params![run])?;
    Ok(())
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

/// Notes `job` on `op_id`'s row, and that it waits no more; without a row it waits.
pub(crate) fn write(conn: &Connection, op_id: &OperationId, job: &JobNote) -> Result<(), OperationLogStoreError> {
    let has_row = conn.execute(
        "UPDATE operations SET job_run = ?2, job = ?3 WHERE op_id = ?1",
        rusqlite::params![op_id, job.run, job.text],
    )? > 0;
    if has_row {
        return stop_waiting(conn, Some(&job.run));
    }
    conn.execute(
        "INSERT OR REPLACE INTO waiting_jobs (run, text) VALUES (?1, ?2)",
        rusqlite::params![job.run, job.text],
    )?;
    Ok(())
}

/// Marks what is still under way as stopped on purpose: all of `run`'s operations, or every one.
/// One that ended already keeps its ending and gets no mark, and one that waited is forgotten.
pub(crate) fn mark_stopped(conn: &Connection, run: Option<&OperationId>) -> Result<(), OperationLogStoreError> {
    stop_waiting(conn, run)?;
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
