//! Which of one page's journal rows a run takes.

use std::collections::HashSet;

use rusqlite::Connection;

use super::super::store::{OperationItemRow, OperationLogStoreError, UnitReader, UnitReading, name_given_back};
use super::super::tree::rollback_filter::RollbackFilter;

/// One page's rows as the run takes them: the units it will act on, each path
/// resolved, and how many the selection left out. Resolves the whole page before any
/// item runs, so a page with a row it can't read fails as a unit, as it always has.
pub(super) struct AdmittedPage {
    pub(super) units: Vec<UnitReading>,
    pub(super) left_out: u64,
    /// The `seq`s of the units whose new name an earlier undo gave back to the item that had it
    /// first, so whatever is there isn't theirs. Only a resumed rename has any.
    pub(super) given_back: HashSet<i64>,
}

pub(super) fn admit_page(
    conn: &Connection,
    reader: &UnitReader<'_>,
    filter: Option<&mut RollbackFilter>,
    rows: &[OperationItemRow],
    resumed_rename: bool,
) -> Result<AdmittedPage, OperationLogStoreError> {
    let mut admitted = AdmittedPage {
        units: Vec::with_capacity(rows.len()),
        left_out: 0,
        given_back: HashSet::new(),
    };
    let mut filter = filter.map(|filter| filter.on(conn));
    for row in rows {
        if let Some(filter) = filter.as_mut()
            && !filter.admits(row)?
        {
            admitted.left_out += 1;
            continue;
        }
        if resumed_rename && name_given_back(conn, row)? {
            admitted.given_back.insert(row.seq);
        }
        admitted.units.push(reader.unit_of(conn, row)?);
    }
    Ok(admitted)
}
