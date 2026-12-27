//! A file or folder whose name the index can't store as it is stays in the index through live
//! events, rescans, and storms (#2037). The index spells such a name with an escape the disk doesn't
//! know, so every read has to go by the name's own bytes: by the escape, a file that's there looks
//! deleted.
//!
//! On Linux that's a name that isn't UTF-8. APFS refuses those, so on macOS it's a name that holds
//! a character of the escapes' own range, which takes the same road (and `bulk_children`).

#![cfg(unix)] // NTFS names are UTF-16, so no byte string names a file there

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use cmdr_fs::volume::root_volume_id;

use super::*;
use crate::indexing::paths::app_text::native_text;

#[cfg(not(target_os = "macos"))]
mod names {
    pub const FILE: &[u8] = b"caf\xe9.txt";
    pub const FILE_ROW: &str = "caf\u{10FEE9}.txt";
    pub const FOLDER: &[u8] = b"d\xe9p\xf4t";
    pub const FOLDER_ROW: &str = "d\u{10FEE9}p\u{10FEF4}t";
}
#[cfg(target_os = "macos")]
mod names {
    pub const FILE: &[u8] = "caf\u{10FEE9}.txt".as_bytes();
    pub const FILE_ROW: &str = "caf\u{10FEF4}\u{10FE8F}\u{10FEBB}\u{10FEA9}.txt";
    pub const FOLDER: &[u8] = "d\u{10FEE9}t".as_bytes();
    pub const FOLDER_ROW: &str = "d\u{10FEF4}\u{10FE8F}\u{10FEBB}\u{10FEA9}t";
}
use names::{FILE, FILE_ROW, FOLDER, FOLDER_ROW};

/// A folder on disk with a row in an otherwise empty index.
struct Indexed {
    writer: IndexWriter,
    conn: Connection,
    folder: tempfile::TempDir,
    _db: tempfile::TempDir,
}

impl Indexed {
    fn new() -> Self {
        let (writer, db, conn) = setup_test_writer();
        let folder = non_excluded_tempdir();
        ensure_path_in_db(
            &db.path().join("test-reconciler.db"),
            &native_text(folder.path()),
            &writer,
        );
        Self {
            writer,
            conn,
            folder,
            _db: db,
        }
    }

    fn path(&self, name: &[u8]) -> PathBuf {
        self.folder.path().join(OsStr::from_bytes(name))
    }

    /// The names under `folder`'s row.
    fn rows_in(&self, folder: &Path) -> Vec<String> {
        self.writer.flush_blocking().unwrap();
        let id = store::resolve_path(&self.conn, &native_text(folder))
            .unwrap()
            .expect("the folder has a row");
        let rows = IndexStore::list_children_on(id, &self.conn).unwrap();
        rows.into_iter().map(|row| row.name).collect()
    }

    /// One live event about `path`, and the rescan anchor it asked for.
    fn hears(&self, path: &Path, flags: FsEventFlags) -> Option<PathBuf> {
        let mut anchor = None;
        let event = make_event(&native_text(path), 1, flags);
        let space = IndexPathSpace::root();
        process_fs_event(&event, &space, &self.conn, &self.writer, None, &mut anchor);
        anchor
    }

    fn walk(&self, root: &Path) -> ReconcileSummary {
        let work = VolumeWork::for_test(&root_volume_id());
        let summary = reconcile_subtree(root, &IndexPathSpace::root(), &self.conn, &self.writer, &work, None);
        // An event looks its row up, so it has to be there.
        self.writer.flush_blocking().unwrap();
        summary.expect("the walk")
    }
}

#[test]
fn a_created_file_gets_its_row() {
    let index = Indexed::new();
    std::fs::write(index.path(FILE), "x").unwrap();

    index.hears(&index.path(FILE), created_file_flags());

    assert_eq!(index.rows_in(index.folder.path()), [FILE_ROW]);
}

/// The CI failure's second half: the verifier had just added the row, and the file's own event
/// took it away again.
#[test]
fn an_event_about_a_file_that_is_there_never_deletes_its_row() {
    for flags in [created_file_flags(), modified_file_flags(), removed_file_flags()] {
        let index = Indexed::new();
        std::fs::write(index.path(FILE), "x").unwrap();
        index.walk(index.folder.path());

        index.hears(&index.path(FILE), flags.clone());

        assert_eq!(index.rows_in(index.folder.path()), [FILE_ROW], "{flags:?}");
    }
}

#[test]
fn a_file_that_is_gone_still_loses_its_row() {
    let index = Indexed::new();
    std::fs::write(index.path(FILE), "x").unwrap();
    index.walk(index.folder.path());
    std::fs::remove_file(index.path(FILE)).unwrap();

    index.hears(&index.path(FILE), removed_file_flags());

    assert!(index.rows_in(index.folder.path()).is_empty());
}

#[test]
fn a_rescan_finds_the_names_and_goes_into_the_folders() {
    let index = Indexed::new();
    let folder = index.path(FOLDER);
    std::fs::create_dir_all(folder.join(OsStr::from_bytes(FOLDER))).unwrap();
    std::fs::write(folder.join(OsStr::from_bytes(FILE)), "x").unwrap();
    std::fs::write(folder.join(OsStr::from_bytes(FOLDER)).join("deep.txt"), "x").unwrap();

    // The second walk meets the folders as rows it knows, the first as new ones.
    for _ in 0..2 {
        assert_eq!(index.walk(index.folder.path()).unreadable_dirs, 0);
        assert_eq!(index.rows_in(index.folder.path()), [FOLDER_ROW]);
        let mut inside = index.rows_in(&folder);
        inside.sort();
        assert_eq!(inside, [FILE_ROW, FOLDER_ROW]);
        assert_eq!(index.rows_in(&folder.join(OsStr::from_bytes(FOLDER))), ["deep.txt"]);
    }
}

/// An anchor is walked, so it has to be the path the disk opens.
#[test]
fn a_new_folder_asks_for_a_walk_of_itself() {
    let index = Indexed::new();
    let folder = index.path(FOLDER);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("inside.txt"), "x").unwrap();

    // Its own event, and one about what's in a folder the index has never heard of.
    let by_parent = index.hears(&folder.join("inside.txt"), created_file_flags());
    let by_itself = index.hears(&folder, created_dir_flags());

    assert_eq!(by_parent.as_deref(), Some(folder.as_path()));
    assert_eq!(by_itself.as_deref(), Some(folder.as_path()));
}

#[test]
fn a_lost_events_signal_queues_the_folder_the_disk_opens() {
    let index = Indexed::new();
    let folder = index.path(FOLDER);
    let mut signal = make_event(&native_text(&folder), 5, FsEventFlags::default());
    signal.flags.must_scan_sub_dirs = true;
    signal.flags.item_is_dir = true;

    // Live, and set aside while a scan ran.
    let mut live = EventReconciler::new();
    live.switch_to_live();
    live.set_rescan_active_for_test(true);
    live.process_live_event(&signal, &index.conn, &index.writer, &mut HashSet::new());
    let mut replayed = EventReconciler::new();
    replayed.set_rescan_active_for_test(true);
    replayed.buffer_event(signal);
    replayed.replay(0, &index.conn, &index.writer, &mut |_| {}).unwrap();
    replayed.switch_to_live();
    replayed.kick_pending_rescans(&index.writer);

    assert_eq!(live.pending_rescans_snapshot(), [folder.as_path()]);
    assert_eq!(replayed.pending_rescans_snapshot(), [folder.as_path()]);
}
