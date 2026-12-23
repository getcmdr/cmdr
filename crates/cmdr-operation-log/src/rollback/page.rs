//! Which of one page's journal rows a run takes.

use std::collections::HashMap;

use cmdr_fs::app_path::AppPathBuf;
use rusqlite::Connection;

use super::super::store::{
    FirstOwner, OperationItemRow, OperationLogStoreError, UnitReader, UnitReading, name_given_back,
};
use super::super::tree::rollback_filter::RollbackFilter;

/// One page's rows as the run takes them: the units it will act on, each path
/// resolved, and how many the selection left out. Resolves the whole page before any
/// item runs, so a page with a row it can't read fails as a unit, as it always has.
pub(super) struct AdmittedPage {
    pub(super) units: Vec<UnitReading>,
    pub(super) left_out: u64,
    /// By `seq`, the units whose new name an earlier undo gave back to the item that had it
    /// first, so whatever is there isn't theirs. Only a resumed rename has any.
    pub(super) given_back: HashMap<i64, GivenBack>,
}

/// The item a name was given back to (`store::FirstOwner`), its places readable.
pub(super) struct GivenBack {
    pub(super) size: Option<i64>,
    pub(super) mtime: Option<i64>,
    /// Given back only if nothing is at this place (a volume and a path) any more.
    pub(super) left: Option<(String, AppPathBuf)>,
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
        given_back: HashMap::new(),
    };
    let mut filter = filter.map(|filter| filter.on(conn));
    for row in rows {
        if let Some(filter) = filter.as_mut()
            && !filter.admits(row)?
        {
            admitted.left_out += 1;
            continue;
        }
        if resumed_rename && let Some(FirstOwner { size, mtime, left }) = name_given_back(conn, row)? {
            let left = left
                .map(|(dir_id, name)| reader.place_of(conn, dir_id, &name))
                .transpose()?;
            // A place that doesn't read can't be looked at, so the unit goes the usual way.
            if let Ok(left) = left.transpose() {
                admitted.given_back.insert(row.seq, GivenBack { size, mtime, left });
            }
        }
        admitted.units.push(reader.unit_of(conn, row)?);
    }
    Ok(admitted)
}
