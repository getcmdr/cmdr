//! An edit keeps what the archive is beyond its visible entries: the archive
//! comment, the bytes before the zip data (a self-extractor stub), and a
//! symlink the archive was opened through. One it can't keep, the earlier of
//! two entries sharing a name, makes it refuse the edit untouched (#542).

use std::path::{Path, PathBuf};

use super::*;
use crate::test_fixtures::{build_zip, build_zipcrypto_zip, cloak_first_central_name, plain_entry, stored};

fn write_zip(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write the fixture zip");
    path
}

fn delete(path: &Path, inner: &str) -> Result<(), MutationError> {
    let changeset = Changeset {
        deletes: vec![inner.to_string()],
        ..Default::default()
    };
    apply(path, &changeset, &NoHooks)
}

fn entry_names(path: &Path) -> Vec<String> {
    let archive = ZipArchive::new(File::open(path).expect("open the zip")).expect("the zip parses");
    let mut names: Vec<String> = archive
        .file_names()
        .map(|name| name.expect("a name").into_owned())
        .collect();
    names.sort();
    names
}

fn leftover_temps(dir: &Path) -> Vec<String> {
    cmdr_fs::dir_read::read_dir(dir)
        .expect("list the dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".cmdr-tmp-"))
        .collect()
}

#[test]
fn an_edit_keeps_the_archive_comment() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
    for name in ["keep.txt", "drop.txt"] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .expect("start an entry");
        writer.write_all(b"bytes").expect("write an entry");
    }
    writer
        .set_raw_comment(Box::from(&b"Release 1.2, built 2026-10-20"[..]))
        .expect("set the comment");
    let path = write_zip(tmp.path(), "a.zip", &writer.finish().expect("finish").into_inner());

    delete(&path, "drop.txt").expect("the edit applies");

    let archive = ZipArchive::new(File::open(&path).expect("open the zip")).expect("the zip parses");
    assert_eq!(archive.comment(), b"Release 1.2, built 2026-10-20");
    assert_eq!(entry_names(&path), vec!["keep.txt"]);
}

/// The stub before the zip data is what makes a self-extractor run; the edit
/// writes it back first and the zip after it, with offsets that count it.
#[test]
fn an_edit_keeps_the_bytes_before_the_zip_data() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let stub = b"#!/bin/sh\necho 'a self-extractor stub'\nexit 0\n".repeat(3);
    let mut bytes = stub.clone();
    bytes.extend(build_zip(&[
        stored("keep.txt", "keep me"),
        stored("drop.txt", "drop me"),
    ]));
    let path = write_zip(tmp.path(), "sfx.zip", &bytes);

    delete(&path, "drop.txt").expect("the edit applies");

    let after = std::fs::read(&path).expect("read the result");
    assert!(after.starts_with(&stub), "the stub is still at the start");
    assert_eq!(entry_names(&path), vec!["keep.txt"]);
    let source = std::sync::Arc::new(crate::BytesSource::new(after));
    let index = crate::ArchiveIndex::parse(source, crate::ArchiveFormat::Zip, None).expect("the reader parses it");
    assert!(index.get("keep.txt").is_some(), "the reader still finds the kept entry");
    let unzip_ok = std::process::Command::new("unzip")
        .arg("-t")
        .arg(&path)
        .output()
        .map_or(true, |output| output.status.success());
    assert!(unzip_ok, "unzip -t accepts the result");
}

/// The `zip` crate folds a duplicate name into one entry, so a rewrite through
/// it can't keep the earlier copy. Refused before any temp exists.
#[test]
fn an_archive_with_a_duplicate_name_is_refused_untouched() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bytes = build_zipcrypto_zip(
        &[
            plain_entry("twin.txt", "earlier twin"),
            plain_entry("other.txt", "other"),
            plain_entry("twin.txt", "later twin"),
        ],
        "unused",
    );
    let path = write_zip(tmp.path(), "twins.zip", &bytes);

    let result = delete(&path, "other.txt");

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "twin.txt"),
        "got {result:?}"
    );
    assert_eq!(
        std::fs::read(&path).expect("read the original"),
        bytes,
        "the original is untouched"
    );
    assert!(leftover_temps(tmp.path()).is_empty(), "no temp is left behind");
}

/// The refusal stands on the `zip` crate's own count of central-directory
/// records, so it holds when the reader can't parse the archive and the planner
/// has no names of its own (it gets an empty list then). It can't name the twin.
#[test]
fn a_duplicate_name_is_refused_even_without_the_readers_names() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bytes = build_zipcrypto_zip(
        &[plain_entry("twin.txt", "earlier"), plain_entry("twin.txt", "later")],
        "unused",
    );
    let path = write_zip(tmp.path(), "twins.zip", &bytes);
    let src = ZipArchive::new(File::open(&path).expect("open the zip")).expect("the zip parses");

    let result = crate::mutation::plan::refuse_a_folded_duplicate(&src, &[]);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: None })),
        "got {result:?}"
    );
}

/// The rename replaces the file the link points at, so the edit lands where the
/// user's archive lives and the link stays a link.
#[cfg(unix)]
#[test]
fn an_edit_through_a_symlink_changes_the_target_and_keeps_the_link() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let real_dir = tmp.path().join("real");
    std::fs::create_dir(&real_dir).expect("make the target dir");
    let target = write_zip(
        &real_dir,
        "report.zip",
        &build_zip(&[stored("keep.txt", "keep me"), stored("drop.txt", "drop me")]),
    );
    let link = tmp.path().join("report.zip");
    cmdr_fs::testing::symlink(&target, &link).expect("make the link");

    delete(&link, "drop.txt").expect("the edit applies");

    let link_meta = std::fs::symlink_metadata(&link).expect("stat the link");
    assert!(link_meta.file_type().is_symlink(), "the link is still a link");
    assert_eq!(std::fs::read_link(&link).expect("read the link"), target);
    assert_eq!(entry_names(&target), vec!["keep.txt"], "the target holds the edit");
    assert!(leftover_temps(tmp.path()).is_empty() && leftover_temps(&real_dir).is_empty());
}

/// `a.txt`, `b.txt`, and `c.txt`, with `b.txt`'s central record pointed at
/// `a.txt`'s local header, as a malformed or hostile zip can: two names, one
/// offset. Both crates list all three.
fn shared_header_zip(dir: &Path) -> PathBuf {
    let mut bytes = build_zip(&[
        stored("a.txt", "alpha"),
        stored("b.txt", "bravo"),
        stored("c.txt", "charlie"),
    ]);
    let record = (0..bytes.len() - 51)
        .find(|&i| bytes[i..].starts_with(b"PK\x01\x02") && &bytes[i + 46..i + 51] == b"b.txt")
        .expect("b.txt's central record");
    bytes[record + 42..record + 46].copy_from_slice(&0u32.to_le_bytes());
    write_zip(dir, "shared.zip", &bytes)
}

/// Pairing the reader's names with the writer's entries by header offset alone
/// gave both entries the later name, so deleting one took its twin too, and
/// deleting the other took nothing.
#[test]
fn entries_sharing_a_local_header_each_delete_by_their_own_name() {
    for spare_hidden in [false, true] {
        for (target, left) in [("a.txt", ["b.txt", "c.txt"]), ("b.txt", ["a.txt", "c.txt"])] {
            let tmp = tempfile::tempdir().expect("tempdir");
            let path = shared_header_zip(tmp.path());
            let changeset = Changeset {
                deletes: vec![target.to_string()],
                deletes_spare_hidden: spare_hidden,
                ..Default::default()
            };

            apply(&path, &changeset, &NoHooks).expect("the edit applies");

            assert_eq!(
                entry_names(&path),
                left,
                "deleting {target} (spare hidden: {spare_hidden})"
            );
        }
    }
}

// ---- An entry under a file entry ----------------------------------------------

fn add(inner: &str) -> AddEntry {
    AddEntry {
        inner_path: inner.to_string(),
        source: AddSource::Bytes(b"new".to_vec()),
    }
}

/// Every reader drops an entry whose parent is a file, so an edit that would
/// write one is refused before any temp exists, whichever side it writes.
#[test]
fn an_edit_that_would_put_an_entry_under_a_file_is_refused_untouched() {
    let cases: [(&[&str], Changeset, &str, &str); 3] = [
        (
            &["notes", "keep.txt"],
            Changeset {
                adds: vec![add("notes/a.txt")],
                ..Default::default()
            },
            "notes/a.txt",
            "notes",
        ),
        (
            &["notes"],
            Changeset {
                mkdirs: vec!["notes/sub".to_string()],
                ..Default::default()
            },
            "notes/sub",
            "notes",
        ),
        (
            &["d/x.txt"],
            Changeset {
                adds: vec![add("d")],
                ..Default::default()
            },
            "d/x.txt",
            "d",
        ),
    ];
    for (names, changeset, want_entry, want_file) in cases {
        let tmp = tempfile::tempdir().expect("tempdir");
        let entries: Vec<_> = names.iter().map(|name| stored(*name, "bytes")).collect();
        let bytes = build_zip(&entries);
        let path = write_zip(tmp.path(), "a.zip", &bytes);

        let result = apply(&path, &changeset, &NoHooks);

        assert!(
            matches!(&result, Err(MutationError::EntryUnderFile { entry, file }) if entry == want_entry && file == want_file),
            "{names:?}: got {result:?}"
        );
        assert_eq!(std::fs::read(&path).expect("read the original"), bytes, "{names:?}");
        assert!(
            leftover_temps(tmp.path()).is_empty(),
            "{names:?}: no temp is left behind"
        );
    }
}

/// The refusal is about what the edit WRITES: a zip that already holds an entry
/// under a file stays editable, and replacing a file with a folder of its name
/// (the file deleted in the same edit) is fine.
#[test]
fn an_edit_that_writes_no_entry_under_a_file_applies() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(
        tmp.path(),
        "malformed.zip",
        &build_zip(&[stored("notes", "file"), stored("notes/hidden.txt", "hidden")]),
    );
    let changeset = Changeset {
        adds: vec![add("other.txt")],
        ..Default::default()
    };
    apply(&path, &changeset, &NoHooks).expect("an unrelated add applies");

    let path = write_zip(tmp.path(), "replace.zip", &build_zip(&[stored("notes", "file")]));
    let changeset = Changeset {
        deletes: vec!["notes".to_string()],
        mkdirs: vec!["notes".to_string()],
        adds: vec![add("notes/a.txt")],
        ..Default::default()
    };
    apply(&path, &changeset, &NoHooks).expect("a file replaced by a folder applies");
    assert_eq!(entry_names(&path), ["notes/", "notes/a.txt"]);
}

/// Zip cloaking (GHSA-m665-v7pm-7grj): a kept entry's local header names
/// something other than its central-directory record. The rewrite writes a fresh
/// local header from the central name, so the edited zip no longer carries the
/// disagreement for a local-header reader (`zip`'s streaming extractor) to act on.
#[test]
fn an_edit_writes_a_cloaked_entrys_local_header_under_its_listed_name() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut bytes = build_zip(&[stored("cron_worker.sh", "payload"), stored("other.txt", "o")]);
    cloak_first_central_name(&mut bytes, b"doc_report.pdf");
    let path = write_zip(tmp.path(), "cloaked.zip", &bytes);
    let mut before = ZipArchive::new(File::open(&path).expect("open the zip")).expect("the zip parses");
    assert!(before.validate_header_consistency().is_err(), "the fixture is cloaked");

    delete(&path, "other.txt").expect("the delete applies");

    assert_eq!(entry_names(&path), ["doc_report.pdf"]);
    let mut after = ZipArchive::new(File::open(&path).expect("open the zip")).expect("the zip parses");
    after
        .validate_header_consistency()
        .expect("local and central headers agree after the edit");
    let written = std::fs::read(&path).expect("read the result");
    assert!(!written.windows(14).any(|w| w == b"cron_worker.sh"));
}

// ---- A replaced file keeps what's hidden under it (#591) ------------------------

/// `notes` is a FILE with entries stored under it, which every reader hides
/// (a hand-made or damaged zip), plus each one's sidecar.
fn a_file_hiding_entries(dir: &Path) -> PathBuf {
    write_zip(
        dir,
        "hiding.zip",
        &build_zip(&[
            stored("notes", "the file"),
            stored("notes/hidden.txt", "hidden"),
            stored("__MACOSX/._notes", "the file's xattrs"),
            stored("__MACOSX/notes/._hidden.txt", "hidden's xattrs"),
            stored("keep.txt", "k"),
        ]),
    )
}

/// ❗ A folder replacing the file takes the file and its own sidecar, ❌ never
/// the entries under it: they surface in the folder, with their sidecars.
#[test]
fn a_folder_replacing_a_file_keeps_the_entries_hidden_under_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = a_file_hiding_entries(tmp.path());
    let changeset = Changeset {
        replaced_files: vec!["notes".to_string()],
        mkdirs: vec!["notes".to_string()],
        adds: vec![add("notes/a.txt")],
        ..Default::default()
    };

    apply(&path, &changeset, &NoHooks).expect("the edit applies");

    assert_eq!(
        entry_names(&path),
        [
            "__MACOSX/notes/._hidden.txt",
            "keep.txt",
            "notes/",
            "notes/a.txt",
            "notes/hidden.txt",
        ]
    );
}

/// The app's own tree over the zip at `path`.
fn index_of(path: &Path) -> crate::read::ArchiveIndex {
    let source = crate::read::LocalFileSource::open(path).expect("open the zip");
    crate::read::ArchiveIndex::parse(std::sync::Arc::new(source), crate::read::ArchiveFormat::Zip, None)
        .expect("the zip parses")
}

/// A file replacing the file keeps them too, exactly as hidden as they were:
/// the edit makes nothing newly unseen, so the backstop lets it through.
/// ❗ And the new file shows: it takes the old one's place, ❌ never behind what
/// it hides, where the folder those imply would win and the new file be lost.
#[test]
fn a_file_replacing_a_file_keeps_the_entries_hidden_under_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = a_file_hiding_entries(tmp.path());
    let changeset = Changeset {
        replaced_files: vec!["notes".to_string()],
        adds: vec![add("notes")],
        ..Default::default()
    };

    apply(&path, &changeset, &NoHooks).expect("the edit applies");

    assert_eq!(
        entry_names(&path),
        ["__MACOSX/notes/._hidden.txt", "keep.txt", "notes", "notes/hidden.txt"]
    );
    assert_eq!(index_of(&path).is_directory("notes"), Some(false), "the new file shows");
}

/// A file stored between a folder's items is hidden: the folder came first. With
/// the items ahead of it gone, it would show in the folder's place and hide the
/// rest, which nobody picked, so the edit is refused. With all of them picked,
/// nothing is lost sight of.
#[test]
fn an_edit_that_would_let_a_hidden_file_hide_a_folder_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(
        tmp.path(),
        "between.zip",
        &build_zip(&[
            stored("dir/a.txt", "a"),
            stored("dir", "a file"),
            stored(r"dir\b.txt", "b"),
        ]),
    );
    let before = std::fs::read(&path).expect("read the original");
    assert!(index_of(&path).exists("dir/b.txt"));

    let result = delete(&path, "dir/a.txt");
    assert!(
        matches!(&result, Err(MutationError::EntryUnderFile { entry, file }) if entry == "dir/b.txt" && file == "dir"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), before);

    let changeset = Changeset {
        deletes: vec!["dir/a.txt".to_string(), "dir/b.txt".to_string()],
        ..Default::default()
    };
    apply(&path, &changeset, &NoHooks).expect("the edit applies");
    assert_eq!(entry_names(&path), ["dir"]);
}

/// The backstop still refuses what the edit itself would hide: a new entry
/// under the file that replaces one.
#[test]
fn a_replaced_file_still_refuses_a_new_entry_under_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = a_file_hiding_entries(tmp.path());
    let before = std::fs::read(&path).expect("read the original");
    let changeset = Changeset {
        replaced_files: vec!["notes".to_string()],
        adds: vec![add("notes"), add("notes/b.txt")],
        ..Default::default()
    };

    let result = apply(&path, &changeset, &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::EntryUnderFile { entry, file }) if entry == "notes/b.txt" && file == "notes"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), before);
}

/// ❗ An F8 of the FILE takes that entry and its own sidecar alone, ❌ never
/// what it hid: nobody could see those, so nobody asked for them gone. They
/// show as a folder of that name afterwards. A move out (`deletes_spare_hidden`)
/// keeps them the same way, sidecars included.
#[test]
fn deleting_a_file_keeps_the_entries_hidden_under_it() {
    for spare_hidden in [false, true] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = a_file_hiding_entries(tmp.path());
        let changeset = Changeset {
            deletes: vec!["notes".to_string()],
            deletes_spare_hidden: spare_hidden,
            ..Default::default()
        };

        apply(&path, &changeset, &NoHooks).expect("the edit applies");

        assert_eq!(
            entry_names(&path),
            ["__MACOSX/notes/._hidden.txt", "keep.txt", "notes/hidden.txt"],
            "spare hidden: {spare_hidden}"
        );
        let index = index_of(&path);
        assert_eq!(index.is_directory("notes"), Some(true), "what it hid shows as a folder");
        assert!(index.exists("notes/hidden.txt"));
    }
}

/// A folder holding a file each way the pane can't show one, beside what it does show: beneath a
/// file (`dir/notes`, with its own sidecar), at a folder's path (`dir/sub`), and in the hidden
/// `__MACOSX` folder.
fn a_folder_holding_left_out_files(dir: &Path) -> PathBuf {
    write_zip(
        dir,
        "folder.zip",
        &build_zip(&[
            stored("dir/notes", "the file"),
            stored("__MACOSX/dir/._notes", "the file's xattrs"),
            stored("dir/notes/hidden.txt", "left out"),
            stored("__MACOSX/dir/notes/._hidden.txt", "hidden's xattrs"),
            stored("dir/sub/shown.txt", "shown"),
            stored("dir/sub", "left out"),
            stored("__MACOSX/dir/real.txt", "left out"),
            stored("keep.txt", "k"),
        ]),
    )
}

/// The left-out files of [`a_folder_holding_left_out_files`], under their own names.
const LEFT_OUT: [&str; 4] = [
    "__MACOSX/dir/notes/._hidden.txt",
    "__MACOSX/dir/real.txt",
    "dir/notes/hidden.txt",
    "dir/sub",
];

/// ❗ The pane says that the archive holds files it doesn't list, so an F8 of a folder, a move out
/// of it, or a rename of it, leaves each of them where it is, ❌ never takes one along unseen. What
/// the pane did show in that folder goes.
#[test]
fn an_edit_of_a_folder_leaves_every_file_the_pane_didnt_show() {
    let delete = |spare_hidden| Changeset {
        deletes: vec!["dir".to_string()],
        deletes_spare_hidden: spare_hidden,
        ..Default::default()
    };
    let rename = Changeset {
        renames: vec![("dir".to_string(), "new".to_string())],
        ..Default::default()
    };
    let renamed = ["__MACOSX/new/._notes", "new/notes", "new/sub/shown.txt"];
    for (what, changeset, landed) in [
        ("an F8", delete(false), &[][..]),
        ("a move out", delete(true), &[][..]),
        ("a rename", rename, &renamed[..]),
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = a_folder_holding_left_out_files(tmp.path());

        apply(&path, &changeset, &NoHooks).unwrap_or_else(|err| panic!("{what}: {err:?}"));

        let mut want: Vec<&str> = LEFT_OUT.iter().chain(landed).copied().chain(["keep.txt"]).collect();
        want.sort_unstable();
        assert_eq!(entry_names(&path), want, "{what}");
    }
}

/// A file replacing such a folder would hide what stays, or meet it at its own name, so the edit is
/// refused with its reason and the archive stays as it was.
#[test]
fn a_file_never_replaces_a_folder_over_the_files_the_pane_didnt_show() {
    let replaced_by_a_file = |name: &str| Changeset {
        deletes: vec![name.to_string()],
        adds: vec![add(name)],
        ..Default::default()
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = a_folder_holding_left_out_files(tmp.path());
    let before = std::fs::read(&path).expect("read the original");

    let result = apply(&path, &replaced_by_a_file("dir"), &NoHooks);
    assert!(
        matches!(&result, Err(MutationError::EntryUnderFile { file, .. }) if file == "dir"),
        "got {result:?}"
    );
    let result = apply(&path, &replaced_by_a_file("dir/sub"), &NoHooks);
    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "dir/sub"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), before);
    assert!(leftover_temps(tmp.path()).is_empty());
}

/// A folder that replaces a file shows what the file hid (`dir/sub/x`), and a new file replacing
/// the `dir/sub` in there would sit behind it in the zip: the folder wins, and the file somebody
/// moved in would show nowhere.
#[test]
fn a_file_never_replaces_a_folder_that_shows_once_the_file_above_it_is_replaced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bytes = build_zip(&[stored("dir", "a file"), stored("dir/sub/x", "left out")]);
    let path = write_zip(tmp.path(), "nested.zip", &bytes);
    let changeset = Changeset {
        replaced_files: vec!["dir".to_string()],
        mkdirs: vec!["dir".to_string()],
        deletes: vec!["dir/sub".to_string()],
        adds: vec![add("dir/sub")],
        ..Default::default()
    };

    let result = apply(&path, &changeset, &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::EntryUnderFile { file, .. }) if file == "dir/sub"),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), bytes);
}

/// Names a refusal rule could mistake for a bad one: every picked folder goes whole, and is renamed
/// whole.
#[test]
fn a_folder_with_an_odd_but_valid_name_goes_and_renames_whole() {
    let deepest = vec!["d"; 255].join("/");
    for folder in [
        "..foo",
        "a..b",
        "...",
        " ",
        ".hidden",
        "tail.",
        "d",
        "-",
        "é💾",
        "__MACOSX2",
    ] {
        let file = match folder {
            "d" => format!("{deepest}/f.txt"),
            _ => format!("{folder}/..f..txt"),
        };
        let entries = [
            crate::test_fixtures::dir(format!("{folder}/").as_str()),
            stored(file.as_str(), "shown"),
            stored("keep.txt", "k"),
        ];
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = write_zip(tmp.path(), "odd.zip", &build_zip(&entries));
        delete(&path, folder).unwrap_or_else(|err| panic!("delete {folder:?}: {err:?}"));
        assert_eq!(entry_names(&path), ["keep.txt"], "{folder:?}");

        let path = write_zip(tmp.path(), "odd2.zip", &build_zip(&entries));
        let rename = Changeset {
            renames: vec![(folder.to_string(), "new".to_string())],
            ..Default::default()
        };
        apply(&path, &rename, &NoHooks).unwrap_or_else(|err| panic!("rename {folder:?}: {err:?}"));
        let moved = file.replacen(folder, "new", 1);
        let mut want = ["keep.txt".to_string(), "new/".to_string(), moved];
        want.sort_unstable();
        assert_eq!(entry_names(&path), want, "{folder:?}");
    }
}

// ---- Entries with a name the reader refuses (#2240) -----------------------------

/// A zip with a file whose name the reader refuses for each reason a zip can hold, all but the
/// nameless one spelled under `dir`, a folder a person sees.
fn a_zip_with_refused_names(dir: &Path) -> (PathBuf, Vec<String>) {
    // One component past the reader's 256.
    let too_deep = format!("dir/{}", vec!["d"; 256].join("/"));
    assert!(matches!(
        crate::read::sanitize_entry_name(&too_deep),
        crate::read::SanitizedName::Quarantined(_)
    ));
    let refused = vec![String::new(), "dir/../up.txt".to_string(), too_deep];
    let mut entries = vec![stored("dir/a.txt", "shown"), stored("keep.txt", "k")];
    entries.extend(refused.iter().map(|name| stored(name.as_str(), "left out")));
    (write_zip(dir, "refused.zip", &build_zip(&entries)), refused)
}

/// ❗ Every edit keeps every entry the reader refused, under its own name: the pane says there are
/// such files, but nobody saw which folder they claim to be in, so nobody asked for them gone.
#[test]
fn every_edit_keeps_the_entries_whose_names_the_reader_refuses() {
    let changesets = [
        (
            "an F8 of the folder their names start with",
            Changeset {
                deletes: vec!["dir".to_string()],
                ..Default::default()
            },
        ),
        (
            "a move out of it",
            Changeset {
                deletes: vec!["dir".to_string()],
                deletes_spare_hidden: true,
                ..Default::default()
            },
        ),
        (
            "a rename of it",
            Changeset {
                renames: vec![("dir".to_string(), "renamed".to_string())],
                ..Default::default()
            },
        ),
        (
            "a file replacing it",
            Changeset {
                deletes: vec!["dir".to_string()],
                adds: vec![add("dir")],
                ..Default::default()
            },
        ),
        (
            "a rewrite that has nothing to do with them",
            Changeset {
                deletes: vec!["keep.txt".to_string()],
                ..Default::default()
            },
        ),
        (
            "an add",
            Changeset {
                adds: vec![add("new.txt")],
                ..Default::default()
            },
        ),
    ];
    for (what, changeset) in changesets {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (path, refused) = a_zip_with_refused_names(tmp.path());

        apply(&path, &changeset, &NoHooks).unwrap_or_else(|err| panic!("{what}: {err:?}"));

        let mut archive = ZipArchive::new(File::open(&path).expect("open")).expect("the result parses");
        for name in &refused {
            let mut entry = archive
                .by_name(name)
                .unwrap_or_else(|err| panic!("{what} lost {name:?}: {err}"));
            let mut content = String::new();
            entry.read_to_string(&mut content).expect("read the entry");
            assert_eq!(content, "left out", "{what}: {name:?}");
        }
    }
}
