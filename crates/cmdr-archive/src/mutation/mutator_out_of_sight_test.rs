//! An edit never leaves something in the zip and nowhere to be seen, and never
//! refuses what every reader would show. Of a file and a folder at one path the
//! first in the zip wins, so what's fine depends on the order.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::read::QuarantineReason;
use crate::test_fixtures::{FixtureFile, build_zip, dir, stored};
use crate::{ArchiveFormat, ArchiveIndex, LocalFileSource};

fn write_zip(folder: &Path, entries: &[FixtureFile]) -> PathBuf {
    let path = folder.join("a.zip");
    std::fs::write(&path, build_zip(entries)).expect("write the fixture zip");
    path
}

fn add(inner: &str) -> AddEntry {
    AddEntry {
        inner_path: inner.to_string(),
        source: AddSource::Bytes(b"new".to_vec()),
    }
}

/// Every entry's stored name and contents, in order.
fn entries(path: &Path) -> Vec<(String, String)> {
    let mut archive = ZipArchive::new(File::open(path).expect("open the zip")).expect("the zip parses");
    (0..archive.len())
        .map(|at| {
            let mut entry = archive.by_index(at).expect("an entry");
            let mut body = String::new();
            entry.read_to_string(&mut body).expect("read the entry");
            (entry.name().expect("a text name").into_owned(), body)
        })
        .collect()
}

fn names(path: &Path) -> Vec<String> {
    entries(path).into_iter().map(|(name, _)| name).collect()
}

/// The names the pane lists in `folder`.
fn listed(path: &Path, folder: &str) -> Vec<String> {
    let source = Arc::new(LocalFileSource::open(path).expect("open the zip"));
    let index = ArchiveIndex::parse(source, ArchiveFormat::Zip, None).expect("the zip browses");
    let nodes = index.list(folder).expect("a folder");
    nodes.into_iter().map(|node| node.name).collect()
}

/// Holds `changeset` to a refusal that leaves the zip of `before` byte-identical.
fn refusal(before: &[FixtureFile], changeset: &Changeset) -> MutationError {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), before);
    let bytes = std::fs::read(&path).expect("read the original");
    let refusal = apply(&path, changeset, &NoHooks).expect_err("the edit is refused");
    assert_eq!(std::fs::read(&path).expect("reread"), bytes, "{refusal:?}");
    refusal
}

/// The list shows the folder `dir`, since an entry in it comes first, and not the file of that
/// name. So everything works in the folder as in any other, and the file stays.
#[test]
fn a_folder_takes_every_edit_with_a_file_out_of_sight_at_its_path() {
    let adds = |inner: &str| Changeset {
        adds: vec![add(inner)],
        ..Default::default()
    };
    let new_folder = Changeset {
        mkdirs: vec!["dir/new".to_string()],
        ..Default::default()
    };
    let rename = Changeset {
        renames: vec![("dir/b.txt".to_string(), "dir/c.txt".to_string())],
        ..Default::default()
    };
    let overwrite = Changeset {
        replaced_files: vec!["dir/b.txt".to_string()],
        ..adds("dir/b.txt")
    };
    for (what, changeset, want) in [
        (
            "a new file",
            adds("dir/new.txt"),
            ["a.txt", "b.txt", "new.txt"].as_slice(),
        ),
        ("a new folder", new_folder, &["new", "a.txt", "b.txt"]),
        ("a rename", rename, &["a.txt", "c.txt"]),
        ("an Overwrite", overwrite, &["a.txt", "b.txt"]),
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = write_zip(
            tmp.path(),
            &[
                stored("dir/a.txt", "a"),
                stored("dir", "the file"),
                stored("dir/b.txt", "b"),
            ],
        );

        apply(&path, &changeset, &NoHooks).unwrap_or_else(|err| panic!("{what}: {err:?}"));

        assert_eq!(listed(&path, "dir"), want, "{what}");
        let kept = entries(&path);
        for (name, body) in [("dir/a.txt", "a"), ("dir", "the file")] {
            assert!(kept.contains(&(name.to_string(), body.to_string())), "{what}: {kept:?}");
        }
    }
}

/// An empty folder stored beneath a file is as out of sight after the rename as before.
#[test]
fn renaming_a_folder_takes_along_an_empty_folder_beneath_a_file_in_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), &[stored("dir/notes", "a file"), dir("dir/notes/sub/")]);
    let changeset = Changeset {
        renames: vec![("dir".to_string(), "new".to_string())],
        ..Default::default()
    };

    apply(&path, &changeset, &NoHooks).expect("the rename applies");

    assert_eq!(names(&path), ["new/notes", "new/notes/sub/"]);
    assert_eq!(listed(&path, "new"), ["notes"]);
}

/// Nobody could see an entry under such a name again, and a move would have removed its original.
#[test]
fn an_edit_never_writes_a_name_the_reader_refuses() {
    let too_deep = vec!["d"; 257].join("/");
    let adds = |inner: &str| Changeset {
        adds: vec![add(inner)],
        ..Default::default()
    };
    let new_folder = Changeset {
        mkdirs: vec![too_deep.clone()],
        ..Default::default()
    };
    let rename = Changeset {
        renames: vec![("a.txt".to_string(), r"..\a.txt".to_string())],
        ..Default::default()
    };
    for (what, changeset, want) in [
        ("a file that's too deep", adds(&too_deep), QuarantineReason::TooDeep),
        ("a folder that's too deep", new_folder, QuarantineReason::TooDeep),
        ("a macOS name", adds(r"..\notes.txt"), QuarantineReason::ParentTraversal),
        ("a rename", rename, QuarantineReason::ParentTraversal),
    ] {
        let refusal = refusal(&[stored("a.txt", "a")], &changeset);
        assert!(
            matches!(&refusal, MutationError::EntryNameRefused { reason, .. } if *reason == want),
            "{what}: {refusal:?}"
        );
    }
}

/// On a Mac a file can be called `dir\a.txt`, which reads as `a.txt` in `dir`: as the newer version
/// of the one that's there, it would take that one out of the list, and beneath a file it would
/// show nowhere itself.
#[test]
fn a_backslash_name_never_hides_another_file_or_itself() {
    let changeset = Changeset {
        adds: vec![add(r"dir\a.txt")],
        ..Default::default()
    };

    let refused = refusal(&[stored("dir/a.txt", "a")], &changeset);
    assert!(
        matches!(&refused, MutationError::DuplicateEntryName { name: Some(name) } if name == "dir/a.txt"),
        "{refused:?}"
    );
    let refused = refusal(&[stored("dir", "a file")], &changeset);
    assert!(
        matches!(&refused, MutationError::EntryUnderFile { entry, file } if entry == "dir/a.txt" && file == "dir"),
        "{refused:?}"
    );
}
