//! One entry's row by path: the point read behind the agent's `folder_sizes`, so asking about
//! a file doesn't list its folder. Same reader, routing, and firmlink wiring as the per-path
//! reads in `queries.rs` (a volume the host doesn't serve answers from its stored database).

use cmdr_fs::firmlinks;
use cmdr_fs::volume::VolumeId;

use super::queries::IndexReader;
use crate::indexing::store::{self, EntryRow, IndexStore};

/// The one row the index holds for `path` on `volume_id` (its stored index when the volume
/// isn't mounted): whether it's a folder or a link, a file's size, its mtime. `Ok(None)` when
/// the volume has no index to read or the path has no row. Reads the index only, never the disk,
/// so it's safe on a dead mount. A row under a directory nothing has LISTED still answers: it's
/// a fact about that entry, and only the directory's CONTENTS are a lower bound.
pub fn get_entry_on_volume(volume_id: &VolumeId, path: &str) -> Result<Option<EntryRow>, String> {
    let Some(reader) = IndexReader::for_volume(volume_id) else {
        return Ok(None);
    };
    let normalized = firmlinks::normalize_path(path);
    let Some(index_path) = reader.index_path(volume_id, &normalized) else {
        return Ok(None);
    };
    reader.with_conn(|conn| entry_at(conn, &index_path).map_err(|e| format!("Couldn't read the entry: {e}")))?
}

/// The row at `index_path` (in the index's own path space), or `None` when no row has that path.
fn entry_at(conn: &rusqlite::Connection, index_path: &str) -> Result<Option<EntryRow>, store::IndexStoreError> {
    match store::resolve_path(conn, index_path)? {
        Some(id) => IndexStore::get_entry_by_id(conn, id),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexing::read::test_support::index_with_sub_and_file;

    /// An entry is read by its path: a file's size, a folder's kind, and nothing for a path with
    /// no row. The folder was never listed, and still answers.
    #[test]
    fn an_entry_is_read_by_its_path() {
        let (conn, _sub, _dir) = index_with_sub_and_file("entry-test-index.db");

        let file = entry_at(&conn, "/sub/seen.txt").expect("read").expect("a row");
        assert_eq!((file.is_directory, file.logical_size), (false, Some(1)));
        let folder = entry_at(&conn, "/sub").expect("read").expect("a row");
        assert!(folder.is_directory);
        assert!(entry_at(&conn, "/sub/missing.txt").expect("read").is_none());
    }
}
