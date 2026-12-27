//! Every file under one folder, at any depth, read off the index for a caller that sums
//! them up itself: the "Tell me about this" card's main kinds.
//!
//! Sized for a folder somebody is waiting on, so the caller holds the reins: it's asked
//! before every row whether to go on, and a "no" ends the read there. That bounds the
//! read whatever the subtree's shape: 20,000 files in one folder, or a million folders
//! with no file in them.

use std::ops::ControlFlow;

use cmdr_fs::firmlinks;
use cmdr_fs::volume::VolumeId;
use rusqlite::{Connection, params};

use super::queries::IndexReader;
use crate::indexing::store::{self, IndexStore, IndexStoreError};

/// One folder's child folders. `INDEXED BY` on both: left to choose, SQLite once picked
/// a plan for this walk that ran for minutes. An index that isn't there (a stopped
/// drive's older database, opened read-only) is a typed SQL failure, ❌ never that plan.
const CHILD_FOLDERS_SQL: &str =
    "SELECT id FROM entries INDEXED BY idx_child_dirs WHERE parent_id = ?1 AND is_directory = 1";

/// One folder's children, its folders among them: skipping those in SQL would step over
/// any number of them without the caller being asked.
const CHILDREN_SQL: &str = "SELECT is_directory, name, logical_size, is_symlink OR inode IS NOT NULL \
     FROM entries INDEXED BY idx_parent_name_folded WHERE parent_id = ?1";

/// Hand `each` every file under `path`: its name, and the bytes it adds to its folders'
/// recursive sizes ([`added_size`]). Before each row, and once at the end, `go_on` hears how
/// many files were handed over and may break the read off with its own reason.
///
/// `Ok(None)`: the volume has no index to read, the path isn't in it, or nothing has
/// listed that folder (as [`list_dir_children_on_volume`] answers). An unlisted folder
/// further down only makes the answer a lower bound, which the folder's `dir_stats` say.
///
/// Each query is its own short read, so a long walk pins no WAL snapshot and the writer
/// never waits. What does wait is a drive being turned off or ejected: it closes this
/// thread's connection first, and the read holds it. ❌ Neither closure may read the
/// index: the connection is this thread's, and it's in use.
///
/// [`list_dir_children_on_volume`]: super::queries::list_dir_children_on_volume
pub fn read_files_below_on_volume<B>(
    volume_id: &VolumeId,
    path: &str,
    go_on: impl FnMut(u64) -> ControlFlow<B>,
    each: impl FnMut(&str, Option<u64>),
) -> Result<Option<ControlFlow<B>>, String> {
    let Some(reader) = IndexReader::for_volume(volume_id) else {
        return Ok(None);
    };
    let normalized = firmlinks::normalize_path(path);
    let Some(index_path) = reader.index_path(volume_id, &normalized) else {
        return Ok(None);
    };
    reader.with_conn(|conn| {
        let read = || -> Result<Option<ControlFlow<B>>, IndexStoreError> {
            let Some(folder) = store::resolve_path(conn, &index_path)? else {
                return Ok(None);
            };
            if IndexStore::get_listed_epoch_by_id(conn, folder)?.unwrap_or(0) == 0 {
                return Ok(None);
            }
            files_below(conn, folder, go_on, each).map(Some)
        };
        read().map_err(|e| format!("Couldn't read the files under a folder: {e}"))
    })?
}

/// The walk behind [`read_files_below_on_volume`], from the folder `top`.
///
/// Depth-first, a folder's files before its folders. A `parent_id` cycle (a damaged
/// index) goes round until `go_on` breaks it off.
fn files_below<B>(
    conn: &Connection,
    top: i64,
    mut go_on: impl FnMut(u64) -> ControlFlow<B>,
    mut each: impl FnMut(&str, Option<u64>),
) -> Result<ControlFlow<B>, IndexStoreError> {
    let mut children_of = conn.prepare_cached(CHILDREN_SQL)?;
    let mut child_folders_of = conn.prepare_cached(CHILD_FOLDERS_SQL)?;
    let mut files: u64 = 0;
    let mut to_read = vec![top];
    while let Some(folder) = to_read.pop() {
        if let ControlFlow::Break(why) = go_on(files) {
            return Ok(ControlFlow::Break(why));
        }
        let mut children = children_of.query(params![folder])?;
        while let Some(row) = children.next()? {
            if let ControlFlow::Break(why) = go_on(files) {
                return Ok(ControlFlow::Break(why));
            }
            if row.get::<_, bool>(0)? {
                continue;
            }
            // `get_ref` borrows SQLite's own buffer, so no `String` is allocated per row.
            let name = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
            each(name, added_size(row.get(2)?, row.get(3)?));
            files += 1;
        }
        let mut child_folders = child_folders_of.query(params![folder])?;
        while let Some(row) = child_folders.next()? {
            if let ControlFlow::Break(why) = go_on(files) {
                return Ok(ControlFlow::Break(why));
            }
            to_read.push(row.get(0)?);
        }
    }
    // Once more with the last file counted, so a cap holds for that one too.
    Ok(go_on(files))
}

/// What a file adds to its folders' recursive sizes: its logical size, or `Some(0)` where
/// the store keeps none on purpose, a link and the second and later names of one
/// hard-linked file (`../reconcile/DETAILS.md` § the diff is hardlink-dedup-aware).
/// `None` when the index doesn't know the size. An inode is what tells the two apart:
/// every row a disk walk wrote has one and a size, so only the dedup leaves an inode
/// alone, and a row from a volume without inodes is never deduped.
fn added_size(logical_size: Option<u64>, link_or_has_inode: bool) -> Option<u64> {
    logical_size.or(link_or_has_inode.then_some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexing::store::{ROOT_ID, explain_query_plan};

    struct Fixture {
        conn: Connection,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let store = IndexStore::open(&dir.path().join("files-below.db")).expect("open store");
            let conn = IndexStore::open_write_connection(store.db_path()).expect("write connection");
            Self { conn, _dir: dir }
        }

        fn folder(&self, parent: i64, name: &str) -> i64 {
            IndexStore::insert_entry_v2(&self.conn, parent, name, true, false, None, None, None, None)
                .expect("insert dir")
        }

        fn file(&self, parent: i64, name: &str, size: Option<u64>, inode: Option<u64>) {
            IndexStore::insert_entry_v2(&self.conn, parent, name, false, false, size, size, None, inode)
                .expect("insert file");
        }

        /// Every file under `top`, by name, with no stop.
        fn all(&self, top: i64) -> Vec<(String, Option<u64>)> {
            let mut files = Vec::new();
            let end = files_below(
                &self.conn,
                top,
                |_| ControlFlow::<()>::Continue(()),
                |name, size| files.push((name.to_string(), size)),
            )
            .expect("read");
            assert!(end.is_continue());
            files.sort();
            files
        }
    }

    fn named(files: &[(&str, Option<u64>)]) -> Vec<(String, Option<u64>)> {
        files.iter().map(|(name, size)| ((*name).to_string(), *size)).collect()
    }

    #[test]
    fn every_file_at_any_depth_is_handed_over_and_nothing_beside_the_folder() {
        let fx = Fixture::new();
        let photos = fx.folder(ROOT_ID, "photos");
        let year = fx.folder(photos, "2024");
        let trip = fx.folder(year, "trip");
        fx.folder(photos, "empty");
        fx.file(photos, "a.jpg", Some(1), Some(11));
        fx.file(year, "b.jpg", Some(2), Some(12));
        fx.file(trip, "c.mov", Some(3), Some(13));
        fx.file(ROOT_ID, "beside.txt", Some(9), Some(14));

        assert_eq!(
            fx.all(photos),
            named(&[("a.jpg", Some(1)), ("b.jpg", Some(2)), ("c.mov", Some(3))])
        );
        assert_eq!(fx.all(trip), named(&[("c.mov", Some(3))]));
    }

    /// The sizes add up to the folder's own recursive size, which counts a hard-linked
    /// file once and a link as nothing. Only a size the index doesn't know is `None`.
    #[test]
    fn a_link_and_a_second_hard_link_add_nothing_and_an_unknown_size_says_so() {
        let fx = Fixture::new();
        let top = fx.folder(ROOT_ID, "top");
        fx.file(top, "first-name.mov", Some(500), Some(7));
        fx.file(top, "second-name.mov", None, Some(7));
        fx.file(top, "from-a-phone.jpg", None, None);
        IndexStore::insert_entry_v2(&fx.conn, top, "link", false, true, None, None, None, None).expect("insert link");

        assert_eq!(
            fx.all(top),
            named(&[
                ("first-name.mov", Some(500)),
                ("from-a-phone.jpg", None),
                ("link", Some(0)),
                ("second-name.mov", Some(0)),
            ])
        );
    }

    /// The caller's cap holds inside one folder, not between two.
    #[test]
    fn the_read_stops_at_the_file_the_caller_says() {
        let fx = Fixture::new();
        let top = fx.folder(ROOT_ID, "top");
        for n in 0..50 {
            fx.file(top, &format!("{n}.jpg"), Some(1), None);
        }
        let mut handed_over = 0;
        let end = files_below(
            &fx.conn,
            top,
            |files| {
                if files > 9 {
                    ControlFlow::Break("enough")
                } else {
                    ControlFlow::Continue(())
                }
            },
            |_, _| handed_over += 1,
        )
        .expect("read");
        assert_eq!(end, ControlFlow::Break("enough"));
        assert_eq!(handed_over, 10);
    }

    /// ❗ Folders with no file in them ask too, whether they sit side by side or one
    /// inside the other: a subtree of folders alone stops as fast as one of files.
    #[test]
    fn folders_without_files_ask_before_every_row_too() {
        let fx = Fixture::new();
        let side_by_side = fx.folder(ROOT_ID, "side-by-side");
        for n in 0..100 {
            fx.folder(side_by_side, &format!("{n}"));
        }
        let nested = fx.folder(ROOT_ID, "nested");
        let mut deepest = nested;
        for n in 0..100 {
            deepest = fx.folder(deepest, &format!("{n}"));
        }
        for top in [side_by_side, nested] {
            let mut asked = 0;
            let end = files_below(
                &fx.conn,
                top,
                |files| {
                    assert_eq!(files, 0);
                    asked += 1;
                    if asked == 20 {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                },
                |_, _| panic!("no file here"),
            )
            .expect("read");
            assert_eq!(end, ControlFlow::Break(()));
            assert_eq!(asked, 20, "a stopped read asks no more");
        }
    }

    /// A damaged index whose folders hold each other goes round only until it's stopped.
    #[test]
    fn a_cycle_ends_when_the_caller_stops_it() {
        let fx = Fixture::new();
        let a = fx.folder(ROOT_ID, "a");
        let b = fx.folder(a, "b");
        fx.conn
            .execute("UPDATE entries SET parent_id = ?1 WHERE id = ?2", params![b, a])
            .expect("make a cycle");
        let mut asked = 0;
        let end = files_below(
            &fx.conn,
            a,
            |_| {
                asked += 1;
                if asked == 1_000 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
            |_, _| {},
        )
        .expect("read");
        assert_eq!(end, ControlFlow::Break(()));
    }

    /// Both queries name their index, and the folder one never touches the table.
    #[test]
    fn both_queries_run_off_their_index() {
        let fx = Fixture::new();
        let folders = explain_query_plan(&fx.conn, CHILD_FOLDERS_SQL);
        assert!(folders.contains("USING COVERING INDEX idx_child_dirs"), "{folders}");
        let children = explain_query_plan(&fx.conn, CHILDREN_SQL);
        assert!(
            children.contains("USING INDEX idx_parent_name_folded (parent_id=?)"),
            "{children}"
        );
    }
}
