//! Whether any rollback of an operation brought anything back, for
//! `OperationRow::nothing_rolled_back`.

use rusqlite::Connection;

use super::{OperationLogStoreError, ROLLBACK_PAGE, decode, op_id_at};
use crate::types::{EntryType, ItemOutcome, OperationId, SearchCoverageReason, TreeSummaryState};

/// Whether any rollback of `op_id` took anything back, a leftover folder it swept away
/// included: Cmdr removed that from the disk, so "nothing" would be untrue.
///
/// ❗ Every row of a history page may ask, so it never reads an operation's items to learn
/// "nothing". The tree summary's volume-root rows (a handful, exact with the outcomes
/// themselves) answer for an operation that has one. Two cases they can't vouch for look at
/// the last [`ROLLBACK_PAGE`] rows of the inverse, ❌ never more: a crash, which can lose the
/// original's outcomes of the page it cut off, and an operation from before the summary
/// existed. Rows past those that could still hold something read as "something came back": an
/// unproven "nothing" isn't said. Pinned by
/// `whether_anything_came_back_stays_flat_as_the_operation_grows`.
pub(super) fn anything(conn: &Connection, op_id: &OperationId) -> Result<bool, OperationLogStoreError> {
    let (in_summary, has_summary) = conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM operation_tree_dirs \
                 WHERE op_id = ?1 AND parent_dir_id IS NULL AND units_rolled_back > 0), \
             EXISTS (SELECT 1 FROM operations WHERE op_id = ?1 AND tree_summary = ?2)",
        )?
        .query_row(rusqlite::params![op_id, TreeSummaryState::Built.as_token()], |row| {
            Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?))
        })?;
    if in_summary {
        return Ok(true);
    }
    for inverse in inverses_of(conn, op_id)? {
        if inverse.items_done > 0 {
            return Ok(true);
        }
        if has_summary && !inverse.interrupted {
            continue;
        }
        let tail = read_tail(conn, &inverse.op_id)?;
        if tail.took_back {
            return Ok(true);
        }
        // The run's own count already says no item came back, and it journals the folders it
        // sweeps after every file, so a file among these rows means every folder was, too. (A
        // chained move sweeps the folder in the way of an item right before it,
        // `rollback/folder_sweep.rs`: only an operation from before the summary, whose item then
        // stayed all the same, could hide one here.) A crashed run has no count.
        let all_seen = !tail.is_full || (tail.has_file && !inverse.interrupted);
        if !has_summary && !all_seen {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What an inverse's header says of it.
struct Inverse {
    op_id: OperationId,
    /// The items it brought back, a file whose moved copy stayed included; folders it only swept away aren't counted.
    items_done: i64,
    /// A crash cut it off, so `items_done` was never written.
    interrupted: bool,
}

fn inverses_of(conn: &Connection, op_id: &OperationId) -> Result<Vec<Inverse>, OperationLogStoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT op_id, items_done, search_coverage_reason IS ?2 FROM operations WHERE rolls_back_op_id = ?1",
    )?;
    let inverses = stmt.query_map(
        rusqlite::params![op_id, SearchCoverageReason::Interrupted.as_token()],
        |row| {
            Ok(Inverse {
                op_id: op_id_at(row, 0)?,
                items_done: row.get(1)?,
                interrupted: row.get(2)?,
            })
        },
    )?;
    Ok(inverses.collect::<Result<_, _>>()?)
}

/// The last rows an inverse journaled.
struct Tail {
    took_back: bool,
    has_file: bool,
    /// As many rows as were asked for, so there may be more before them.
    is_full: bool,
}

fn read_tail(conn: &Connection, inverse_op_id: &OperationId) -> Result<Tail, OperationLogStoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT entry_type, outcome FROM operation_items WHERE op_id = ?1 ORDER BY seq DESC LIMIT ?2",
    )?;
    let mut rows = stmt.query(rusqlite::params![inverse_op_id, ROLLBACK_PAGE])?;
    let mut tail = Tail {
        took_back: false,
        has_file: false,
        is_full: false,
    };
    let mut read = 0;
    while let Some(row) = rows.next()? {
        read += 1;
        tail.has_file |= decode(row.get(0)?, EntryType::from_token, "entry_type")? == EntryType::File;
        tail.took_back |= decode(row.get(1)?, ItemOutcome::from_token, "outcome")? == ItemOutcome::Done;
    }
    tail.is_full = read == ROLLBACK_PAGE;
    Ok(tail)
}
