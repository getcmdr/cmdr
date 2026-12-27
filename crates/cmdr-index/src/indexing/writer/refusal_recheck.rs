//! The one-time second look at refusals an older build filed.
//!
//! [`UnreadableCause::OffLimits`] came later than [`UnreadableCause::Denied`], so an index from
//! before it holds every refusal as `Denied`, and Cmdr offers Full Disk Access over folders it
//! can't open. A mark takes its folder out of the search frontier, so none of them would be read,
//! and refiled, before a rebuild.
//!
//! Clearing them all once puts the folders back in the frontier, and the next search over them
//! files each one through the walk's own classifier (`scanner/refusal.rs`). ❌ Not re-probed here:
//! that would be a second caller to keep in step with it. ❌ Never more than once per index, since
//! a refusal is an answer and each clear re-pays it.

use cmdr_fs::pluralize::pluralize;
use cmdr_fs::volume::VolumeId;
use rusqlite::Connection;

use crate::indexing::IndexFailureSignal;
use crate::indexing::store::{IndexStore, IndexStoreError, REFUSALS_RECHECKED_KEY, UnreadableCause};

/// The second look, on the writer thread as it opens the index.
pub(super) fn run(conn: &Connection, volume_id: &VolumeId, signal: &IndexFailureSignal) {
    match reopen_denied_once(conn) {
        Ok(Some(reopened)) if reopened > 0 => log::info!(
            target: "cmdr_index::indexing::writer",
            "Index writer: reopened {} on '{volume_id}' that an earlier build was refused, so the next search asks again",
            pluralize(reopened as u64, "dir")
        ),
        Ok(_) => {}
        // Not stamped, so the next open tries again.
        Err(e) => signal.note_maintenance(&e, "recheck the folders this index was refused"),
    }
}

/// Clear every `Denied` mark, unless this index has had its second look. Returns how many folders
/// that reopened (`None` when it was done before).
///
/// It runs ahead of the writer's first message, so no mark from a walk of this
/// session is among them: those are filed right already. The column carries no index, so it's one
/// full scan of `entries`, which a new index pays while it's still empty.
fn reopen_denied_once(conn: &Connection) -> Result<Option<usize>, IndexStoreError> {
    if IndexStore::get_meta(conn, REFUSALS_RECHECKED_KEY)?.is_some() {
        return Ok(None);
    }
    // The clear first: stopped between the two, the next open looks again, which costs a scan. The
    // other order would leave the old marks standing for good.
    let reopened = IndexStore::clear_unreadable_cause(conn, UnreadableCause::Denied)?;
    IndexStore::update_meta(conn, REFUSALS_RECHECKED_KEY, "1")?;
    Ok(Some(reopened))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexing::events::NoopEventSink;
    use crate::indexing::store::ROOT_ID;
    use crate::indexing::writer::IndexWriter;
    use crate::indexing::writer::tests::{open_read, setup_db};
    use std::path::Path;
    use std::sync::Arc;

    /// A folder under the root carrying `cause`.
    fn marked(conn: &Connection, name: &str, cause: UnreadableCause) -> i64 {
        let id = IndexStore::insert_entry_v2(conn, ROOT_ID, name, true, false, None, None, None, None).expect("insert");
        IndexStore::mark_dirs_unreadable(conn, &[id], Some(cause)).expect("mark");
        id
    }

    /// One app session over this index: the writer opens it, and goes.
    fn open_and_close(db_path: &Path) {
        let writer = IndexWriter::spawn(db_path, Arc::new(NoopEventSink)).expect("spawn");
        writer.flush_blocking().expect("flush");
        writer.shutdown();
    }

    fn cause_of(db_path: &Path, id: i64) -> Option<UnreadableCause> {
        IndexStore::get_unreadable_cause_by_id(open_read(db_path).read_conn(), id)
            .expect("read")
            .expect("the row is there")
    }

    #[test]
    fn an_older_index_reopens_its_denied_folders_and_no_others() {
        let (db_path, _dir) = setup_db();
        let conn = IndexStore::open_write_connection(&db_path).expect("write connection");
        let denied = marked(&conn, "denied", UnreadableCause::Denied);
        let others = [
            UnreadableCause::OffLimits,
            UnreadableCause::Declined,
            UnreadableCause::Abandoned,
        ]
        .map(|cause| (marked(&conn, &format!("{cause:?}"), cause), cause));
        drop(conn);

        open_and_close(&db_path);

        assert_eq!(cause_of(&db_path, denied), None, "the next search reads it again");
        for (id, cause) in others {
            assert_eq!(cause_of(&db_path, id), Some(cause), "{cause:?} was filed right");
        }
    }

    #[test]
    fn a_refusal_filed_since_stays_filed_on_the_next_open() {
        let (db_path, _dir) = setup_db();
        open_and_close(&db_path);
        let conn = IndexStore::open_write_connection(&db_path).expect("write connection");
        let denied = marked(&conn, "denied", UnreadableCause::Denied);
        drop(conn);

        open_and_close(&db_path);

        assert_eq!(cause_of(&db_path, denied), Some(UnreadableCause::Denied));
    }
}
