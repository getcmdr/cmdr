//! The size walk: which facts come off a folder's bulk listing, and what happens to a folder
//! that won't list that way. The scripted listers stand in for Windows' on every OS; the real
//! one is held to the ordinary walk below, and in `platform/windows_tests.rs`.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use super::platform::{SizedEntry, SizedListing};
use super::*;
use crate::file_identity::{FileId, SeenNodes, SizedNode};
use crate::testing::TestDir;

/// A size no fixture file has, so a total says where each size came from.
const LISTED_LEN: u64 = 1_000;

thread_local! {
    /// The folders the scripted listers were asked for, by name.
    static ASKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn note(folder: &Path) -> String {
    let name = folder
        .file_name()
        .expect("a named folder")
        .to_string_lossy()
        .into_owned();
    ASKED.with_borrow_mut(|asked| asked.push(name.clone()));
    name
}

/// `folder` listed in bulk: its real entries and ids, every file sized [`LISTED_LEN`].
fn listed(folder: &Path) -> SizedListing {
    let entries = read_dir(folder)
        .expect("lists")
        .map(|entry| {
            let entry = entry.expect("reads");
            let id = FileId::at(&entry.path(), crate::file_identity::Follow::NotLinks);
            SizedEntry {
                name: entry.file_name(),
                kind: entry.file_type().expect("a kind").0,
                node: SizedNode::listed(LISTED_LEN, id),
            }
        })
        .collect();
    SizedListing::Listed(entries)
}

/// tree/
///   a.txt          (1 byte)
///   one/
///     b.txt        (2 bytes)
///     two/
///       c.txt      (3 bytes)
fn tree() -> TestDir {
    let dir = TestDir::new("dir_walk_sizes");
    let two = dir.join("tree").join("one").join("two");
    fs::create_dir_all(&two).expect("mkdir");
    fs::write(dir.join("tree").join("a.txt"), b"1").expect("write");
    fs::write(dir.join("tree").join("one").join("b.txt"), b"22").expect("write");
    fs::write(two.join("c.txt"), b"333").expect("write");
    dir
}

/// Each file's name and size, sorted.
fn sizes(walk: impl Iterator<Item = Result<WalkEntry, WalkError>>) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = walk
        .map(|entry| entry.expect("readable"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, entry.sized().expect("sized").len())
        })
        .collect();
    out.sort();
    out
}

/// Every file's bytes, and the bytes counting each node once.
fn totals(walk: impl Iterator<Item = Result<WalkEntry, WalkError>>) -> (u64, u64) {
    let mut seen = SeenNodes::default();
    let (mut all, mut once) = (0, 0);
    for entry in walk {
        let entry = entry.expect("readable");
        if entry.file_type().is_file() {
            let sized = entry.sized().expect("sized");
            all += sized.len();
            if entry.is_first_sighting(&sized, &mut seen) {
                once += sized.len();
            }
        }
    }
    (all, once)
}

/// Every entry with what it is, in the walk's order.
fn shape(walk: impl Iterator<Item = Result<WalkEntry, WalkError>>) -> Vec<(PathBuf, usize, FileType, bool)> {
    walk.map(|entry| entry.expect("readable"))
        .map(|entry| {
            let (depth, kind, link) = (entry.depth(), entry.file_type(), entry.path_is_symlink());
            (entry.into_path(), depth, kind, link)
        })
        .collect()
}

#[test]
fn a_files_size_comes_off_its_folders_bulk_listing() {
    let dir = tree();
    let got = sizes(walk(dir.join("tree")).listing_sizes_with(listed));
    let want = ["a.txt", "b.txt", "c.txt"].map(|name| (name.to_owned(), LISTED_LEN));
    assert_eq!(got, want);
}

#[test]
fn a_bulk_listed_walk_yields_what_an_ordinary_one_does() {
    let dir = tree();
    let root = dir.join("tree");
    let order = |mut entries: Vec<(PathBuf, usize, FileType, bool)>| {
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    };
    let ordinary = order(shape(walk(&root)));
    assert_eq!(order(shape(walk(&root).listing_sizes_with(listed))), ordinary);
    assert_eq!(order(shape(walk_sizes(&root))), ordinary, "this OS's own size walk");
}

/// One folder that won't list in bulk is read the ordinary way, whole, and the others keep
/// their bulk listings.
#[test]
fn a_folder_that_wont_list_in_bulk_is_read_one_file_at_a_time() {
    fn failing_on_one(folder: &Path) -> SizedListing {
        if note(folder) == "one" {
            SizedListing::Failed
        } else {
            listed(folder)
        }
    }
    let dir = tree();
    let got = sizes(walk(dir.join("tree")).listing_sizes_with(failing_on_one));
    assert_eq!(
        got,
        [
            ("a.txt".into(), LISTED_LEN),
            ("b.txt".into(), 2),
            ("c.txt".into(), LISTED_LEN)
        ]
    );
    assert_eq!(ASKED.take(), ["tree", "one", "two"]);
}

/// A filesystem that doesn't know the question is asked once, not once per folder.
#[test]
fn a_filesystem_with_no_bulk_listing_is_asked_once() {
    fn not_offered(folder: &Path) -> SizedListing {
        note(folder);
        SizedListing::NotOffered
    }
    let dir = tree();
    let got = sizes(walk(dir.join("tree")).listing_sizes_with(not_offered));
    assert_eq!(got, [("a.txt".into(), 1), ("b.txt".into(), 2), ("c.txt".into(), 3)]);
    assert_eq!(ASKED.take(), ["tree"]);
}

/// A folder nothing can list is one error at its own depth, as the ordinary listing words it,
/// never a second one for the bulk attempt.
#[test]
fn a_missing_folder_is_one_error_whichever_way_it_was_asked() {
    let dir = TestDir::new("dir_walk_sizes_missing");
    let gone = dir.join("gone");
    fs::create_dir(&gone).expect("mkdir");
    let mut it = walk(&gone).listing_sizes_with(|_| SizedListing::Failed);
    it.next().expect("the root").expect("readable");
    fs::remove_dir(&gone).expect("rmdir");
    let err = it.next().expect("one item").expect_err("nothing there");
    assert_eq!((err.depth(), err.io_error().kind()), (0, io::ErrorKind::NotFound));
    assert!(it.next().is_none());
}

/// Two names of one file, in two folders, count its bytes once, whichever way each folder was
/// read; `total` keeps counting every name.
#[test]
fn a_hard_linked_file_counts_once_across_folders() {
    fn failing_on_one(folder: &Path) -> SizedListing {
        if note(folder) == "one" {
            SizedListing::Failed
        } else {
            listed(folder)
        }
    }
    let dir = tree();
    let root = dir.join("tree");
    let original = root.join("a.txt");
    fs::hard_link(&original, root.join("one").join("a-again.txt")).expect("hard link");
    fs::hard_link(&original, root.join("one").join("two").join("a-too.txt")).expect("hard link");

    // Three real files of 1, 2, and 3 bytes, one of them under three names.
    assert_eq!(totals(walk_sizes(&root)), (8, 6));
    assert_eq!(
        totals(walk(&root).listing_sizes_with(listed)),
        (5 * LISTED_LEN, 3 * LISTED_LEN)
    );
    let mixed = totals(walk(&root).listing_sizes_with(failing_on_one));
    // `one` is read file by file: `a-again.txt` (1 byte) and `b.txt` (2).
    assert_eq!(mixed.0, 3 * LISTED_LEN + 3);
    // `a.txt` counts at whichever name the walk met first; `b.txt` and `c.txt` always do.
    let rest = LISTED_LEN + 2;
    assert!([rest + LISTED_LEN, rest + 1].contains(&mixed.1), "{mixed:?}");
}

/// A test that hides a file's identity sees what a filesystem without ids gives, on this read
/// too: every name counts.
#[test]
fn a_hidden_identity_hides_from_a_bulk_listing_too() {
    let dir = TestDir::new("dir_walk_sizes_hidden");
    let original = dir.join("a.txt");
    fs::write(&original, b"four").expect("write");
    fs::hard_link(&original, dir.join("b.txt")).expect("hard link");
    let _hidden = crate::file_identity::hide_identity_of(&[&original]);
    assert_eq!(totals(walk_sizes(&dir)), (8, 8));
    assert_eq!(
        totals(walk(&dir).listing_sizes_with(listed)),
        (2 * LISTED_LEN, 2 * LISTED_LEN)
    );
}

/// #2225: Windows can hold `new` and `new.` side by side, but Win32 drops the dot off a plain
/// path, so the walk of their parent read `new` for both. Each folder's own files, at their own
/// sizes, under the plain paths callers compare; the same everywhere else, where a dot is a letter.
#[test]
fn folders_whose_names_differ_by_a_last_dot_or_space_are_each_walked() {
    let dir = TestDir::new("dir_walk_dotted");
    // Windows makes such a name only through the verbatim path, which `canonicalize` answers.
    let exact = fs::canonicalize(&dir).expect("the exact form");
    let folders = ["new", "new.", "new "];
    for (size, folder) in folders.iter().enumerate() {
        fs::create_dir_all(exact.join(folder).join("sub.")).expect("mkdir");
        fs::write(exact.join(folder).join("same.txt"), vec![0u8; size + 1]).expect("write");
        fs::write(exact.join(folder).join("sub.").join(format!("{size}.txt")), b"4444").expect("write");
    }

    for start in [walk::<&Path>, walk_sizes::<&Path>] {
        let mut found: Vec<(PathBuf, u64, u64)> = start(&dir)
            .map(|entry| entry.expect("readable"))
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                let len = entry.metadata().expect("reads").len();
                (entry.path().to_path_buf(), entry.sized().expect("sized").len(), len)
            })
            .collect();
        found.sort();
        let mut want: Vec<(PathBuf, u64, u64)> = Vec::new();
        for (size, folder) in folders.iter().enumerate() {
            let len = size as u64 + 1;
            want.push((dir.join(folder).join("same.txt"), len, len));
            want.push((dir.join(folder).join("sub.").join(format!("{size}.txt")), 4, 4));
        }
        want.sort();
        assert_eq!(found, want);
    }
    for folder in folders {
        remove_dir_all(exact.join(folder)).expect("clean up");
    }
}
