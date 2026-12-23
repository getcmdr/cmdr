//! An edit changes the entry the person sees and picked, however the zip spells
//! its path: `dir\a.txt` (older .NET and other Windows tools), `./dir/a.txt`,
//! `dir//a.txt`, or two spellings of one path side by side. Or it says that it
//! couldn't, and leaves the zip alone (#2379).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use super::*;
use crate::test_fixtures::{FixtureFile, build_zip, dir, patch_equal_len, stored};
use crate::{ArchiveFormat, ArchiveIndex, LocalFileSource};

/// Every way one path, `dir/a.txt`, is spelled in these zips.
const SPELLINGS: [&str; 6] = [
    "dir/a.txt",
    r"dir\a.txt",
    "./dir/a.txt",
    r".\dir\a.txt",
    "dir//a.txt",
    r"dir\\a.txt",
];

fn zip_of(folder: &Path, entries: &[FixtureFile]) -> PathBuf {
    let path = folder.join("windows.zip");
    std::fs::write(&path, build_zip(entries)).expect("write the fixture");
    path
}

/// Each entry's stored name bytes and contents, in directory order.
fn entries(path: &Path) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut archive = ZipArchive::new(File::open(path).expect("open the zip")).expect("the zip parses");
    (0..archive.len())
        .map(|at| {
            let mut entry = archive.by_index(at).expect("an entry");
            let mut body = Vec::new();
            entry.read_to_end(&mut body).expect("read the entry");
            (entry.name_raw().to_vec(), body)
        })
        .collect()
}

/// `expected` as [`entries`] answers it.
fn holding(expected: &[(&str, &str)]) -> Vec<(Vec<u8>, Vec<u8>)> {
    expected
        .iter()
        .map(|(name, body)| (name.as_bytes().to_vec(), body.as_bytes().to_vec()))
        .collect()
}

/// Every path the reader lists, folders with a trailing slash.
fn listed(path: &Path) -> Vec<String> {
    let source = Arc::new(LocalFileSource::open(path).expect("open the zip"));
    let index = ArchiveIndex::parse(source, ArchiveFormat::Zip, None).expect("the zip browses");
    let mut found = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for node in index.list(&folder).expect("a folder lists") {
            if node.is_dir {
                found.push(format!("{}/", node.path));
                folders.push(node.path);
            } else {
                found.push(node.path);
            }
        }
    }
    found.sort();
    found
}

/// ❗ Other tools read the results: `unzip -t`, and Python's `zipfile`, each
/// skipped where it isn't installed (a bare `python3` can be a store stub, so
/// it has to run something first). An empty zip isn't asked about: `unzip`
/// calls any of those a warning. One `python3` for all of `paths`, since each
/// start takes it 0.15 s on a Mac.
fn assert_other_readers_accept(paths: &[PathBuf]) {
    let paths: Vec<&PathBuf> = paths.iter().filter(|path| !entries(path).is_empty()).collect();
    if paths.is_empty() {
        return;
    }
    for path in &paths {
        if let Ok(output) = Command::new("unzip").arg("-t").arg(path).output() {
            assert!(output.status.success(), "unzip -t: {output:?}");
        }
    }
    let has_python = Command::new("python3")
        .args(["-I", "-c", "import zipfile"])
        .output()
        .is_ok_and(|output| output.status.success());
    if has_python {
        let check =
            "import sys, zipfile\nfor path in sys.argv[1:]: assert zipfile.ZipFile(path).testzip() is None, path";
        let output = Command::new("python3")
            .args(["-I", "-c", check])
            .args(paths)
            .output()
            .expect("run python3");
        assert!(output.status.success(), "zipfile: {output:?}");
    }
}

/// The zips a test's edits made, which other tools read all at once as it ends.
struct Results {
    folder: tempfile::TempDir,
    made: usize,
}

impl Results {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("tempdir"),
            made: 0,
        }
    }

    /// Applies `changeset` to the zip at `path`, and keeps a copy of the result.
    fn edit(&mut self, path: &Path, changeset: &Changeset) {
        apply(path, changeset, &NoHooks).expect("the edit applies");
        self.made += 1;
        let copy = self.folder.path().join(format!("{}.zip", self.made));
        std::fs::copy(path, copy).expect("keep the result");
    }

    fn assert_other_readers_accept(self) {
        let paths: Vec<PathBuf> = (1..=self.made)
            .map(|at| self.folder.path().join(format!("{at}.zip")))
            .collect();
        assert_other_readers_accept(&paths);
    }
}

fn edit(path: &Path, changeset: &Changeset) {
    apply(path, changeset, &NoHooks).expect("the edit applies");
    assert_other_readers_accept(&[path.to_path_buf()]);
}

/// The edit is refused as `name` not being there, and the zip is byte-identical.
fn assert_not_found(path: &Path, changeset: &Changeset, name: &str) {
    let before = std::fs::read(path).expect("read the original");
    let result = apply(path, changeset, &NoHooks);
    assert!(
        matches!(&result, Err(MutationError::EntryNotFound { name: missing }) if missing == name),
        "expected {name} not found, got {result:?}"
    );
    assert_eq!(std::fs::read(path).expect("reread"), before, "the zip is untouched");
}

fn deleting(inner: &str) -> Changeset {
    Changeset {
        deletes: vec![inner.to_string()],
        ..Changeset::default()
    }
}

fn renaming(from: &str, to: &str) -> Changeset {
    Changeset {
        renames: vec![(from.to_string(), to.to_string())],
        ..Changeset::default()
    }
}

fn overwriting(inner: &str) -> Changeset {
    Changeset {
        replaced_files: vec![inner.to_string()],
        adds: vec![add(inner, "new")],
        ..Changeset::default()
    }
}

fn add(inner: &str, body: &str) -> AddEntry {
    AddEntry {
        inner_path: inner.to_string(),
        source: AddSource::Bytes(body.as_bytes().to_vec()),
    }
}

// ---- One spelling -------------------------------------------------------------

#[test]
fn a_file_deletes_by_its_listed_path_however_its_stored() {
    let mut results = Results::new();
    for spelling in SPELLINGS {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip_of(tmp.path(), &[stored(spelling, "gone"), stored(r"dir\keep.txt", "k")]);
        assert_eq!(listed(&path), ["dir/", "dir/a.txt", "dir/keep.txt"]);

        results.edit(&path, &deleting("dir/a.txt"));

        assert_eq!(entries(&path), holding(&[(r"dir\keep.txt", "k")]), "{spelling}");
    }
    results.assert_other_readers_accept();
}

#[test]
fn a_file_renames_by_its_listed_path_however_its_stored() {
    let mut results = Results::new();
    for spelling in SPELLINGS {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip_of(tmp.path(), &[stored(spelling, "a"), stored(r"dir\keep.txt", "k")]);

        results.edit(&path, &renaming("dir/a.txt", "dir/b.txt"));

        assert_eq!(listed(&path), ["dir/", "dir/b.txt", "dir/keep.txt"], "{spelling}");
        // The renamed name changes and nothing else of it does.
        let renamed = spelling.replace("a.txt", "b.txt");
        assert_eq!(
            entries(&path),
            holding(&[(&renamed, "a"), (r"dir\keep.txt", "k")]),
            "{spelling}"
        );
    }
    results.assert_other_readers_accept();
}

#[test]
fn an_overwrite_takes_the_old_file_out_however_its_stored() {
    let mut results = Results::new();
    for spelling in SPELLINGS {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip_of(tmp.path(), &[stored(spelling, "old"), stored(r"dir\keep.txt", "k")]);

        results.edit(&path, &overwriting("dir/a.txt"));

        assert_eq!(
            entries(&path),
            holding(&[(r"dir\keep.txt", "k"), ("dir/a.txt", "new")]),
            "{spelling}"
        );
    }
    results.assert_other_readers_accept();
}

/// `dir` as a folder entry of its own, and as one only its files imply.
#[test]
fn a_folder_deletes_and_renames_however_its_stored() {
    let mut results = Results::new();
    let zip = |folder: &Path, own_entry: Option<&str>| {
        let mut all: Vec<FixtureFile> = own_entry.map(dir).into_iter().collect();
        all.extend([
            stored(r"dir\a.txt", "a"),
            stored(r"dir\sub\b.txt", "b"),
            stored(r"directory\d.txt", "d"),
        ]);
        zip_of(folder, &all)
    };
    for own_entry in [None, Some("dir/"), Some("./dir/"), Some(r"dir\")] {
        for move_out in [false, true] {
            let tmp = tempfile::tempdir().expect("tempdir");
            let path = zip(tmp.path(), own_entry);
            results.edit(
                &path,
                &Changeset {
                    deletes_spare_hidden: move_out,
                    ..deleting("dir")
                },
            );
            assert_eq!(
                entries(&path),
                holding(&[(r"directory\d.txt", "d")]),
                "{own_entry:?}, a move out: {move_out}"
            );
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip(tmp.path(), own_entry);
        results.edit(&path, &renaming("dir", "new"));
        assert_eq!(
            listed(&path),
            [
                "directory/",
                "directory/d.txt",
                "new/",
                "new/a.txt",
                "new/sub/",
                "new/sub/b.txt"
            ],
            "{own_entry:?}"
        );
    }
    results.assert_other_readers_accept();
}

#[test]
fn a_folder_deeper_in_renames_only_its_own_part_of_the_name() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[
            stored(r"a\b\c.txt", "1"),
            stored("a/b/d.txt", "2"),
            stored(r".\a\\b/e.txt", "3"),
            stored(r"a\bb\f.txt", "4"),
        ],
    );

    edit(&path, &renaming("a/b", "a/new"));

    assert_eq!(
        entries(&path),
        holding(&[
            (r"a\new\c.txt", "1"),
            ("a/new/d.txt", "2"),
            (r".\a\\new/e.txt", "3"),
            (r"a\bb\f.txt", "4"),
        ])
    );
}

// ---- Two spellings of one path ------------------------------------------------

/// Every ordered pair of two spellings: the later one is what the list shows,
/// so it's the one that goes, and ❗ never the one nobody saw.
fn each_pair(check: impl Fn(&mut Results, &str, &str, &Path)) {
    let mut results = Results::new();
    for hidden in SPELLINGS {
        for shown in SPELLINGS.into_iter().filter(|shown| *shown != hidden) {
            let tmp = tempfile::tempdir().expect("tempdir");
            let path = zip_of(tmp.path(), &[stored(hidden, "hidden"), stored(shown, "shown")]);
            check(&mut results, hidden, shown, &path);
        }
    }
    results.assert_other_readers_accept();
}

#[test]
fn of_two_spellings_a_delete_takes_the_one_the_list_shows() {
    each_pair(|results, hidden, _, path| {
        results.edit(path, &deleting("dir/a.txt"));
        assert_eq!(entries(path), holding(&[(hidden, "hidden")]));
    });
}

#[test]
fn of_two_spellings_a_rename_takes_the_one_the_list_shows() {
    each_pair(|results, hidden, shown, path| {
        results.edit(path, &renaming("dir/a.txt", "dir/b.txt"));
        let renamed = shown.replace("a.txt", "b.txt");
        assert_eq!(entries(path), holding(&[(hidden, "hidden"), (&renamed, "shown")]));
        assert_eq!(listed(path), ["dir/", "dir/a.txt", "dir/b.txt"]);
    });
}

/// The new file lands behind the one the list hid, so it's the one that shows.
/// Its name is the plain one, unless the hidden one has it: two entries can't
/// share a stored name, so it then takes the replaced one's.
#[test]
fn of_two_spellings_an_overwrite_takes_the_one_the_list_shows() {
    each_pair(|results, hidden, shown, path| {
        results.edit(path, &overwriting("dir/a.txt"));
        let new = if hidden == "dir/a.txt" { shown } else { "dir/a.txt" };
        assert_eq!(entries(path), holding(&[(hidden, "hidden"), (new, "new")]));
        assert_eq!(listed(path), ["dir/", "dir/a.txt"]);
    });
}

#[test]
fn a_folder_takes_both_spellings_of_what_it_holds() {
    each_pair(|results, hidden, shown, path| {
        results.edit(path, &renaming("dir", "new"));
        let (hidden, shown) = (hidden.replace("dir", "new"), shown.replace("dir", "new"));
        assert_eq!(entries(path), holding(&[(&hidden, "hidden"), (&shown, "shown")]));
        results.edit(path, &deleting("new"));
        assert_eq!(entries(path), []);
    });
}

/// A move out takes only what the list showed, which is all it extracted.
#[test]
fn a_folder_moved_out_leaves_the_spelling_the_list_hid() {
    each_pair(|results, hidden, _, path| {
        results.edit(
            path,
            &Changeset {
                deletes_spare_hidden: true,
                ..deleting("dir")
            },
        );
        assert_eq!(entries(path), holding(&[(hidden, "hidden")]));
    });
}

/// A folder can't take a file's place while another file sits hidden at its
/// path: that one would show, and the folder's items would vanish.
#[test]
fn a_folder_replacing_one_of_two_spellings_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[stored(r"dir\notes", "hidden"), stored("dir/notes", "shown")],
    );
    let before = std::fs::read(&path).expect("read the original");
    let changeset = Changeset {
        replaced_files: vec!["dir/notes".to_string()],
        mkdirs: vec!["dir/notes".to_string()],
        ..Changeset::default()
    };

    let result = apply(&path, &changeset, &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "dir/notes"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), before);
}

/// The archive-root `mimetype` goes in first, so a file hidden at its path would
/// come later and show in its place.
#[test]
fn a_mimetype_replacing_one_of_two_spellings_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[stored("./mimetype", "hidden"), stored("mimetype", "shown")],
    );

    let result = apply(&path, &overwriting("mimetype"), &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "mimetype"),
        "got {result:?}"
    );
}

/// Only a move to another folder writes new separators, so only there can two
/// spellings come down to one name. Neither is dropped.
#[test]
fn a_rename_that_would_merge_two_spellings_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[stored("a/b/c.txt", "hidden"), stored(r"a\b/c.txt", "shown")],
    );
    let before = std::fs::read(&path).expect("read the original");

    let result = apply(&path, &renaming("a/b", "x/y"), &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "x/y/c.txt"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), before);
}

// ---- What the list hides beneath a folder -------------------------------------

/// `dir\..\x` never lists (it climbs), and a delete of its folder still takes
/// it; a move out, which never extracted it, leaves it.
#[test]
fn a_folder_delete_takes_what_climbs_out_of_it_and_a_move_out_leaves_it() {
    let mut results = Results::new();
    for (move_out, left) in [(false, vec![]), (true, vec![(r"dir\..\x", "climbs")])] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip_of(tmp.path(), &[stored(r"dir\a.txt", "a"), stored(r"dir\..\x", "climbs")]);
        results.edit(
            &path,
            &Changeset {
                deletes_spare_hidden: move_out,
                ..deleting("dir")
            },
        );
        assert_eq!(entries(&path), holding(&left), "a move out: {move_out}");
    }
    results.assert_other_readers_accept();
}

/// A file with an entry stored under it, spelled with `\`: a folder replacing
/// the file shows that entry, and an incoming file of its name replaces it.
#[test]
fn an_entry_that_shows_once_its_file_is_replaced_can_be_replaced_too() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[stored(r"dir\notes", "file"), stored(r"dir\notes\a.txt", "old")],
    );
    let changeset = Changeset {
        replaced_files: vec!["dir/notes".to_string(), "dir/notes/a.txt".to_string()],
        adds: vec![add("dir/notes/a.txt", "new")],
        ..Changeset::default()
    };

    edit(&path, &changeset);

    assert_eq!(entries(&path), holding(&[("dir/notes/a.txt", "new")]));
}

/// An add beneath a kept `\`-spelled file would never show, so it's refused.
#[test]
fn an_item_added_under_a_backslash_file_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(tmp.path(), &[stored(r"dir\notes", "file")]);
    let changeset = Changeset {
        adds: vec![add("dir/notes/a.txt", "new")],
        ..Changeset::default()
    };

    let result = apply(&path, &changeset, &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::EntryUnderFile { file, .. }) if file == "dir/notes"),
        "got {result:?}"
    );
}

// ---- Sidecars -----------------------------------------------------------------

fn with_sidecars() -> Vec<FixtureFile> {
    vec![
        stored(r"dir\a.txt", "a"),
        stored(r"dir\b.txt", "b"),
        stored(r"__MACOSX\._dir", "dir's"),
        stored(r"__MACOSX\dir\._a.txt", "a's"),
        stored(r"__MACOSX\dir\._b.txt", "b's"),
    ]
}

#[test]
fn a_backslash_sidecar_goes_and_moves_with_its_item() {
    let mut results = Results::new();
    let cases: [(Changeset, Vec<(&str, &str)>); 5] = [
        (
            deleting("dir/a.txt"),
            vec![
                (r"dir\b.txt", "b"),
                (r"__MACOSX\._dir", "dir's"),
                (r"__MACOSX\dir\._b.txt", "b's"),
            ],
        ),
        (deleting("dir"), vec![]),
        (
            renaming("dir/a.txt", "dir/c.txt"),
            vec![
                (r"dir\c.txt", "a"),
                (r"dir\b.txt", "b"),
                (r"__MACOSX\._dir", "dir's"),
                (r"__MACOSX\dir\._c.txt", "a's"),
                (r"__MACOSX\dir\._b.txt", "b's"),
            ],
        ),
        (
            renaming("dir", "new"),
            vec![
                (r"new\a.txt", "a"),
                (r"new\b.txt", "b"),
                (r"__MACOSX\._new", "dir's"),
                (r"__MACOSX\new\._a.txt", "a's"),
                (r"__MACOSX\new\._b.txt", "b's"),
            ],
        ),
        // The new file carries nothing, so the old one's would be a lie.
        (
            overwriting("dir/a.txt"),
            vec![
                (r"dir\b.txt", "b"),
                (r"__MACOSX\._dir", "dir's"),
                (r"__MACOSX\dir\._b.txt", "b's"),
                ("dir/a.txt", "new"),
            ],
        ),
    ];
    for (changeset, left) in cases {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = zip_of(tmp.path(), &with_sidecars());
        results.edit(&path, &changeset);
        assert_eq!(entries(&path), holding(&left));
    }
    results.assert_other_readers_accept();
}

/// Two spellings of one file, each with its sidecar: the one that goes takes
/// the sidecar it wore, and the one that shows afterwards keeps its own.
#[test]
fn of_two_spellings_only_the_sidecar_of_the_one_picked_goes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let both = [
        stored("dir/a.txt", "hidden"),
        stored("__MACOSX/dir/._a.txt", "the hidden one's"),
        stored(r"dir\a.txt", "shown"),
        stored(r"__MACOSX\dir\._a.txt", "the shown one's"),
    ];
    let path = zip_of(tmp.path(), &both);
    edit(&path, &deleting("dir/a.txt"));
    assert_eq!(
        entries(&path),
        holding(&[("dir/a.txt", "hidden"), ("__MACOSX/dir/._a.txt", "the hidden one's")])
    );

    let path = zip_of(tmp.path(), &both);
    edit(&path, &renaming("dir/a.txt", "dir/b.txt"));
    assert_eq!(
        entries(&path),
        holding(&[
            ("dir/a.txt", "hidden"),
            ("__MACOSX/dir/._a.txt", "the hidden one's"),
            (r"dir\b.txt", "shown"),
            (r"__MACOSX\dir\._b.txt", "the shown one's"),
        ])
    );
}

/// A file's own two sidecars leave with it, so none is left without its item.
#[test]
fn both_spellings_of_a_lone_files_sidecar_go_with_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[
            stored(r"dir\a.txt", "a"),
            stored("__MACOSX/dir/._a.txt", "1"),
            stored(r"__MACOSX\dir\._a.txt", "2"),
        ],
    );
    edit(&path, &deleting("dir/a.txt"));
    assert_eq!(entries(&path), []);
}

/// A sidecar whose item is gone (another tool deleted that one alone) isn't the
/// attributes of whatever is renamed to its name, and the renamed item's own can
/// take the name.
#[test]
fn a_rename_clears_the_sidecars_left_behind_at_its_new_name() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(
        tmp.path(),
        &[
            stored("a.txt", "a"),
            stored("__MACOSX/._a.txt", "a's"),
            stored("__MACOSX/._b.txt", "of a file long gone"),
            stored("dir/c.txt", "c"),
            stored(r"__MACOSX\new\._c.txt", "of a folder long gone"),
        ],
    );

    edit(&path, &renaming("a.txt", "b.txt"));
    edit(&path, &renaming("dir", "new"));

    assert_eq!(
        entries(&path),
        holding(&[("b.txt", "a"), ("__MACOSX/._b.txt", "a's"), ("new/c.txt", "c")])
    );
}

// ---- Odd encodings ------------------------------------------------------------

/// `表示` in Shift-JIS holds a `0x5C` byte (`\`) inside `表`, which is no
/// separator, while the `\` behind it is one.
const SHIFT_JIS: &[u8] = b"\x95\x5c\x8e\xa6\\\x8e\xca\x90\x5e.txt";
const SHIFT_JIS_PLACEHOLDER: &[u8] = b"abcd\\efgh.txt";

fn shift_jis_zip(folder: &Path) -> PathBuf {
    let mut bytes = build_zip(&[
        stored(std::str::from_utf8(SHIFT_JIS_PLACEHOLDER).expect("ASCII"), "photo"),
        stored(r"dir\a.txt", "a"),
    ]);
    patch_equal_len(&mut bytes, SHIFT_JIS_PLACEHOLDER, SHIFT_JIS);
    let path = folder.join("windows.zip");
    std::fs::write(&path, bytes).expect("write the fixture");
    path
}

#[test]
fn a_shift_jis_backslash_path_edits_and_stays_as_stored() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = shift_jis_zip(tmp.path());
    assert_eq!(listed(&path), ["dir/", "dir/a.txt", "表示/", "表示/写真.txt"]);

    edit(&path, &deleting("dir/a.txt"));
    assert_eq!(entries(&path), [(SHIFT_JIS.to_vec(), b"photo".to_vec())]);

    let path = shift_jis_zip(tmp.path());
    edit(&path, &renaming("表示/写真.txt", "表示/海.txt"));
    assert_eq!(listed(&path), ["dir/", "dir/a.txt", "表示/", "表示/海.txt"]);

    let path = shift_jis_zip(tmp.path());
    edit(&path, &deleting("表示"));
    assert_eq!(entries(&path), holding(&[(r"dir\a.txt", "a")]));

    let path = shift_jis_zip(tmp.path());
    edit(&path, &overwriting("表示/写真.txt"));
    assert_eq!(
        entries(&path),
        holding(&[(r"dir\a.txt", "a"), ("表示/写真.txt", "new")])
    );
}

// ---- Nothing there ------------------------------------------------------------

#[test]
fn an_edit_that_finds_nothing_says_so_and_changes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(tmp.path(), &with_sidecars());
    for missing in ["dir/missing.txt", "nowhere", "dir/a.txt/inside", "di", ""] {
        assert_not_found(&path, &deleting(missing), missing);
        assert_not_found(&path, &renaming(missing, "b.txt"), missing);
        assert_not_found(&path, &overwriting(missing), missing);
        assert_not_found(
            &path,
            &Changeset {
                deletes_spare_hidden: true,
                ..deleting(missing)
            },
            missing,
        );
    }
    // A folder isn't the file an Overwrite was answered for.
    assert_not_found(&path, &overwriting("dir"), "dir");
}

/// One item of several that isn't there stops the whole edit: the zip isn't
/// what the person was looking at.
#[test]
fn an_edit_that_finds_only_some_of_its_items_changes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(tmp.path(), &with_sidecars());
    let changeset = Changeset {
        deletes: vec!["dir/a.txt".to_string(), "dir/missing.txt".to_string()],
        ..Changeset::default()
    };
    assert_not_found(&path, &changeset, "dir/missing.txt");
}

/// What a file hides was never listed, so a delete naming it finds nothing,
/// even next to a delete of that file.
#[test]
fn a_hidden_entry_cant_be_picked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = zip_of(tmp.path(), &[stored("notes", "file"), stored(r"notes\a.txt", "hidden")]);
    let changeset = Changeset {
        deletes: vec!["notes".to_string(), "notes/a.txt".to_string()],
        ..Changeset::default()
    };
    assert_not_found(&path, &changeset, "notes/a.txt");
}
