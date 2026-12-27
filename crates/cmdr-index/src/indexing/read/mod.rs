//! The read side of indexing: serve recursive sizes and status back to the app.
//! Everything here reads via the per-volume `ReadPool` (lock-free thread-local
//! connections), NEVER the lifecycle registry lock.
//!
//! - [`enrichment`]: `ReadPool` + `enrich_entries_with_index[_on_volume]`, the
//!   hot path that populates a listing's recursive sizes.
//! - [`coverage`]: what a scope still needs walked before the index alone can
//!   answer for it — the search frontier and the token it was computed against.
//! - [`queries`]: the IPC read surface (status + dir-stats); no registry
//!   mutation.
//! - [`entry`]: one entry's row by path (the point read behind `folder_sizes`).
//! - [`files_below`]: every file under a folder, for a caller that sums them up and
//!   can stop the read at any row.
//! - [`expected_totals`]: index-derived write-op progress-bar denominators.
//! - [`pending_sizes`]: the per-directory "size updating" hourglass marked-set.
//! - [`handles`]: the volume-keyed tables the two handles above live in, and the
//!   leaf-lock discipline that keeps this side underneath lifecycle.

pub(crate) mod coverage;
pub(crate) mod enrichment;
pub(crate) mod entry;
pub mod expected_totals;
pub(crate) mod files_below;
mod handles;
pub(crate) mod pending_sizes;
pub(crate) mod queries;

/// Test fixtures shared by the read modules' tests.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::indexing::store::{IndexStore, ROOT_ID};

    /// A temp index with `/sub` (a directory, never listed) holding `seen.txt` (one byte). Returns a write
    /// connection, `/sub`'s id, and the temp dir guard.
    pub(crate) fn index_with_sub_and_file(db_name: &str) -> (rusqlite::Connection, i64, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = IndexStore::open(&dir.path().join(db_name)).expect("open store");
        let conn = IndexStore::open_write_connection(store.db_path()).expect("write connection");
        let sub = IndexStore::insert_entry_v2(&conn, ROOT_ID, "sub", true, false, None, None, None, None)
            .expect("insert dir");
        IndexStore::insert_entry_v2(&conn, sub, "seen.txt", false, false, Some(1), Some(1), None, None)
            .expect("insert file");
        (conn, sub, dir)
    }
}
