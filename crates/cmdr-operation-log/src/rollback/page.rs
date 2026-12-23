//! Which of one page's journal rows a run takes.

use rusqlite::Connection;

use super::super::store::{OperationItemRow, OperationLogStoreError, UnitReader, UnitReading};
use super::super::tree::rollback_filter::RollbackFilter;

/// One page's rows as the run takes them: the units it will act on, each path
/// resolved, and how many the selection left out. Resolves the whole page before any
/// item runs, so a page with a row it can't read fails as a unit, as it always has.
pub(super) struct AdmittedPage {
    pub(super) units: Vec<UnitReading>,
    pub(super) left_out: u64,
}

pub(super) fn admit_page(
    conn: &Connection,
    reader: &UnitReader<'_>,
    filter: Option<&mut RollbackFilter>,
    rows: &[OperationItemRow],
) -> Result<AdmittedPage, OperationLogStoreError> {
    let mut admitted = AdmittedPage {
        units: Vec::with_capacity(rows.len()),
        left_out: 0,
    };
    let mut filter = filter.map(|filter| filter.on(conn));
    for row in rows {
        if let Some(filter) = filter.as_mut()
            && !filter.admits(row)?
        {
            admitted.left_out += 1;
            continue;
        }
        admitted.units.push(reader.unit_of(conn, row)?);
    }
    Ok(admitted)
}
