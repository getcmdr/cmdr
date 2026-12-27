//! Every file under one folder, at any depth, read off the index for a caller that sums
//! them up itself: the "Tell me about this" card's main kinds.
//!
//! Sized for a folder somebody is waiting on, so the caller holds the reins: it's asked
//! before every row whether to go on, and a "no" ends the read there. That bounds the
//! read whatever the subtree's shape: 20,000 files in one folder, or a million folders
//! with no file in them.

use std::ops::ControlFlow;
use std::rc::Rc;

use cmdr_fs::file_extension::has_package_suffix;
use cmdr_fs::firmlinks;
use cmdr_fs::volume::VolumeId;
use rusqlite::{Connection, params};

use super::queries::IndexReader;
use crate::indexing::store::{self, IndexStore, IndexStoreError};

/// One folder's children, files and folders. `INDEXED BY`: left to choose, SQLite once
/// picked a plan for this walk that ran for minutes. A database without that index is a
/// typed SQL failure, ❌ never that plan.
const CHILDREN_SQL: &str = "SELECT is_directory, name, logical_size, is_symlink OR inode IS NOT NULL, id \
     FROM entries INDEXED BY idx_parent_name_folded WHERE parent_id = ?1";

/// Hand `each` every file under `path`: its name, `false`, and the bytes it adds to its
/// folders' recursive sizes ([`added_size`]). Before each row, and once at the end, `go_on`
/// hears how many files were handed over and may break the read off with its own reason.
///
/// A package below `path` (`Editor.app`, by [`has_package_suffix`]) is one item, as in Finder:
/// one call with its name, `true`, and its stored recursive size, and one file for `go_on`. The
/// outermost one wins. Where the index has no size for it yet, its files are handed over one
/// by one instead, each under the package's name.
///
/// `Ok(None)`: the volume has no index to read, the path isn't in it, or nothing has
/// listed that folder (as [`list_dir_children_on_volume`] answers). An unlisted folder
/// further down only makes the answer a lower bound, which the folder's `dir_stats` say.
///
/// Each folder's query is its own short read, so a long walk pins no WAL snapshot and the writer
/// never waits. What does wait is a drive being turned off or ejected: it closes this
/// thread's connection first, and the read holds it. ❌ Neither closure may read the
/// index: the connection is this thread's, and it's in use.
///
/// [`list_dir_children_on_volume`]: super::queries::list_dir_children_on_volume
pub fn read_files_below_on_volume<B>(
    volume_id: &VolumeId,
    path: &str,
    go_on: impl FnMut(u64) -> ControlFlow<B>,
    each: impl FnMut(&str, bool, Option<u64>),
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
/// Depth-first, a folder's own rows before anything deeper. A `parent_id` cycle (a damaged
/// index) goes round until `go_on` breaks it off.
fn files_below<B>(
    conn: &Connection,
    top: i64,
    mut go_on: impl FnMut(u64) -> ControlFlow<B>,
    mut each: impl FnMut(&str, bool, Option<u64>),
) -> Result<ControlFlow<B>, IndexStoreError> {
    let mut children_of = conn.prepare_cached(CHILDREN_SQL)?;
    let mut files: u64 = 0;
    // Each folder with the package it's in, never `top` itself.
    let mut to_read: Vec<(i64, Option<Rc<str>>)> = vec![(top, None)];
    while let Some((folder, package)) = to_read.pop() {
        if let ControlFlow::Break(why) = go_on(files) {
            return Ok(ControlFlow::Break(why));
        }
        let mut children = children_of.query(params![folder])?;
        while let Some(row) = children.next()? {
            if let ControlFlow::Break(why) = go_on(files) {
                return Ok(ControlFlow::Break(why));
            }
            // `get_ref` borrows SQLite's own buffer, so no `String` is allocated per row.
            let name = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
            if row.get::<_, bool>(0)? {
                let id = row.get(4)?;
                let is_package = package.is_none() && has_package_suffix(name);
                if is_package && let Some(stats) = IndexStore::get_dir_stats_by_id(conn, id)? {
                    each(name, true, Some(stats.recursive_logical_size));
                    files += 1;
                    continue;
                }
                let package = package.clone().or_else(|| is_package.then(|| Rc::from(name)));
                to_read.push((id, package));
                continue;
            }
            each(
                package.as_deref().unwrap_or(name),
                package.is_some(),
                added_size(row.get(2)?, row.get(3)?),
            );
            files += 1;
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
    use crate::indexing::store::{DirStatsById, ROOT_ID, explain_query_plan};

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
            self.items(top)
                .into_iter()
                .map(|(name, _, size)| (name, size))
                .collect()
        }

        /// The same with whether the name is a package's.
        fn items(&self, top: i64) -> Vec<(String, bool, Option<u64>)> {
            let mut files = Vec::new();
            let end = files_below(
                &self.conn,
                top,
                |_| ControlFlow::<()>::Continue(()),
                |name, is_package, size| files.push((name.to_string(), is_package, size)),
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

    /// What's in a package at any depth goes under the outermost one's name, as Finder shows
    /// it, with every byte. A FILE named like one is itself, and a dotted plain folder is none.
    #[test]
    fn a_file_in_a_package_is_handed_over_under_the_packages_name() {
        let fx = Fixture::new();
        let top = fx.folder(ROOT_ID, "top");
        let app = fx.folder(top, "Editor.App");
        let contents = fx.folder(app, "Contents");
        let nested = fx.folder(contents, "Engine.framework");
        let library = fx.folder(top, "Photos Library.photoslibrary");
        let plain = fx.folder(top, "photos.2024");
        fx.file(contents, "icon.png", Some(1), Some(11));
        fx.file(contents, "same-icon.png", None, Some(11));
        fx.file(nested, "engine.js", Some(2), Some(12));
        fx.file(library, "Photos.sqlite", Some(4), Some(13));
        fx.file(plain, "a.jpg", Some(8), Some(14));
        fx.file(top, "tool.app", Some(16), Some(15));

        assert_eq!(
            fx.items(top),
            [
                ("Editor.App".to_string(), true, Some(0)),
                ("Editor.App".to_string(), true, Some(1)),
                ("Editor.App".to_string(), true, Some(2)),
                ("Photos Library.photoslibrary".to_string(), true, Some(4)),
                ("a.jpg".to_string(), false, Some(8)),
                ("tool.app".to_string(), false, Some(16)),
            ]
        );
    }

    /// Somebody asking about a package, or a folder in one, asks what's inside it.
    #[test]
    fn the_asked_folder_and_the_folders_above_it_are_no_package() {
        let fx = Fixture::new();
        let app = fx.folder(ROOT_ID, "Editor.app");
        let resources = fx.folder(app, "Resources");
        let nested = fx.folder(resources, "Sync.appex");
        fx.file(resources, "icon.png", Some(1), Some(11));
        fx.file(nested, "sync.js", Some(2), Some(12));

        let inside = [
            ("Sync.appex".to_string(), true, Some(2)),
            ("icon.png".to_string(), false, Some(1)),
        ];
        assert_eq!(fx.items(app), inside);
        assert_eq!(fx.items(resources), inside);
    }

    /// A package the index has a size for is one item, whatever it holds, so a folder of apps
    /// stays under a caller's cap. `Contents` proves the walk never went in.
    #[test]
    fn a_package_with_a_stored_size_is_one_item() {
        let fx = Fixture::new();
        let top = fx.folder(ROOT_ID, "top");
        let app = fx.folder(top, "Editor.app");
        let contents = fx.folder(app, "Contents");
        for n in 0..50 {
            fx.file(contents, &format!("{n}.js"), Some(1), None);
        }
        fx.file(top, "notes.md", Some(3), None);
        IndexStore::upsert_dir_stats_by_id(
            &fx.conn,
            &[DirStatsById {
                entry_id: app,
                recursive_logical_size: 50,
                recursive_physical_size: 50,
                recursive_file_count: 50,
                recursive_dir_count: 1,
                recursive_has_symlinks: false,
                min_subtree_epoch: 1,
            }],
        )
        .expect("stats");

        assert_eq!(
            fx.items(top),
            [
                ("Editor.app".to_string(), true, Some(50)),
                ("notes.md".to_string(), false, Some(3)),
            ]
        );
    }

    /// ❗ A package with no stored size is no way round the caller's cap: each file in it counts.
    #[test]
    fn every_file_in_an_unsized_package_counts_toward_the_callers_stop() {
        let fx = Fixture::new();
        let top = fx.folder(ROOT_ID, "top");
        let app = fx.folder(top, "Editor.app");
        for n in 0..50 {
            fx.file(app, &format!("{n}.js"), Some(1), None);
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
            |_, _, _| handed_over += 1,
        )
        .expect("read");
        assert_eq!(end, ControlFlow::Break("enough"));
        assert_eq!(handed_over, 10);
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
            |_, _, _| handed_over += 1,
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
                |_, _, _| panic!("no file here"),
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
            |_, _, _| {},
        )
        .expect("read");
        assert_eq!(end, ControlFlow::Break(()));
    }

    /// The query names its index.
    #[test]
    fn the_query_runs_off_its_index() {
        let fx = Fixture::new();
        let children = explain_query_plan(&fx.conn, CHILDREN_SQL);
        assert!(
            children.contains("USING INDEX idx_parent_name_folded (parent_id=?)"),
            "{children}"
        );
    }
}
