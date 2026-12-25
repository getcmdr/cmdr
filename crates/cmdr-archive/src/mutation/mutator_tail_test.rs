//! The lean append (`tail.rs`) through `apply`: an edit that only adds keeps
//! the original's bytes up to its central directory and writes only the tail,
//! and every other edit, or a layout it can't trust, takes the full rewrite.
//! Data-safety first: the original stays byte-identical on any failure or
//! cancel, and the result reads back through the `zip` crate, rc-zip (Cmdr's
//! reader), and `unzip -t`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::test_fixtures::{build_zip, deflated, dir, stored, zip64_stored};

fn write_zip(dir: &Path, bytes: &[u8]) -> PathBuf {
    let path = dir.join("a.zip");
    std::fs::write(&path, bytes).expect("write fixture zip");
    path
}

fn add_bytes(inner_path: &str, content: &[u8]) -> AddEntry {
    AddEntry {
        inner_path: inner_path.to_string(),
        source: AddSource::Bytes(content.to_vec()),
    }
}

fn adding(adds: Vec<AddEntry>) -> Changeset {
    Changeset {
        adds,
        ..Default::default()
    }
}

/// Every entry's name and bytes through the `zip` crate, in central-directory order.
fn read_back(path: &Path) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(File::open(path).expect("open result")).expect("result parses");
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).expect("read entry");
            let name = entry.name().expect("a decodable name").into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).expect("read entry bytes");
            (name, bytes)
        })
        .collect()
}

/// Every entry name Cmdr's own reader (rc-zip) shows.
fn reader_names(path: &Path) -> Vec<String> {
    let source = crate::read::LocalFileSource::open(path).expect("open for the reader");
    let mut names: Vec<String> = crate::read::zip_names(&source)
        .expect("the reader parses it")
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    names.sort();
    names
}

fn unzip_accepts(path: &Path) -> bool {
    match std::process::Command::new("unzip").arg("-t").arg(path).output() {
        Ok(output) => output.status.success(),
        Err(_) => true, // no `unzip` on this machine
    }
}

fn leftover_temps(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("list the folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".cmdr-tmp-"))
        .collect()
}

/// Records what the mutator reports: the lean append's [`TailRewrite`] and
/// every progress tick. Cancels once `cancel_after` ticks have passed.
#[derive(Default)]
struct Recording {
    rewrite: Mutex<Option<TailRewrite>>,
    progress: Mutex<Vec<MutationProgress>>,
    ticks: AtomicUsize,
    cancel_after: Option<usize>,
}

impl Recording {
    fn cancelling_after(ticks: usize) -> Self {
        Self {
            cancel_after: Some(ticks),
            ..Default::default()
        }
    }
    fn rewrite(&self) -> Option<TailRewrite> {
        *self.rewrite.lock().expect("lock")
    }
}

impl MutationHooks for Recording {
    fn is_cancelled(&self) -> bool {
        self.cancel_after
            .is_some_and(|after| self.ticks.load(Ordering::SeqCst) >= after)
    }
    fn on_progress(&self, progress: MutationProgress) {
        self.ticks.fetch_add(1, Ordering::SeqCst);
        self.progress.lock().expect("lock").push(progress);
    }
    fn on_landed(&self, rewrite: Option<TailRewrite>) {
        *self.rewrite.lock().expect("lock") = rewrite;
    }
}

fn original_fixture() -> Vec<u8> {
    build_zip(&[
        stored("keep.txt", b"keep me".to_vec()),
        deflated("docs/also.txt", b"also, and deflated, deflated, deflated".to_vec()),
        dir("docs/"),
    ])
}

#[test]
fn an_add_keeps_the_original_bytes_and_rewrites_only_the_tail() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let original = original_fixture();
    let path = write_zip(tmp.path(), &original);
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("docs/new.txt", b"fresh bytes")]), &hooks).expect("the add applies");

    let rewrite = hooks.rewrite().expect("an add takes the lean append");
    let end = ZipEnd::read(&mut File::open(&path).expect("open"))
        .expect("read")
        .expect("an end record");
    let after = std::fs::read(&path).expect("read the result");
    let kept = rewrite.kept_len as usize;
    let original_cd = &original[kept..kept + rewrite.original_cd_len as usize];
    let moved_to = rewrite.original_cd_moved_to as usize;
    assert_eq!(rewrite.original_len, original.len() as u64);
    assert_eq!(rewrite.new_len, after.len() as u64);
    assert_eq!(
        &after[..kept],
        &original[..kept],
        "every byte before the old directory is the original's"
    );
    assert_eq!(
        &after[moved_to..moved_to + original_cd.len()],
        original_cd,
        "the old directory's records are copied verbatim"
    );
    assert_eq!(
        end.cd_start, rewrite.original_cd_moved_to,
        "one directory, starting with the old records"
    );
    assert_eq!(end.entries, 4);
    assert_eq!(
        read_back(&path),
        vec![
            ("keep.txt".to_string(), b"keep me".to_vec()),
            (
                "docs/also.txt".to_string(),
                b"also, and deflated, deflated, deflated".to_vec()
            ),
            ("docs/".to_string(), Vec::new()),
            ("docs/new.txt".to_string(), b"fresh bytes".to_vec()),
        ],
        "the old entries first, in their order, then the new one"
    );
    assert_eq!(
        reader_names(&path),
        vec!["docs/", "docs/also.txt", "docs/new.txt", "keep.txt"]
    );
    assert!(unzip_accepts(&path), "unzip -t accepts the result");
    assert!(leftover_temps(tmp.path()).is_empty(), "no temp is left behind");
}

/// Two adds in a row leave one directory and no dead bytes: the second cuts the
/// first's directory away like any other.
#[test]
fn successive_adds_leave_one_directory_and_no_dead_bytes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), &original_fixture());

    for name in ["one.txt", "two.txt", "three.txt"] {
        let hooks = Recording::default();
        apply(&path, &adding(vec![add_bytes(name, name.as_bytes())]), &hooks).expect("the add applies");
        assert!(hooks.rewrite().is_some(), "adding {name} is lean");
    }

    let after = std::fs::read(&path).expect("read the result");
    let end_records = after.windows(4).filter(|w| *w == b"PK\x05\x06").count();
    assert_eq!(end_records, 1, "one end record");
    let central_records = after.windows(4).filter(|w| *w == b"PK\x01\x02").count();
    assert_eq!(central_records, 6, "one central record per entry, no stale directory");
    let names: Vec<String> = read_back(&path).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        names,
        vec!["keep.txt", "docs/also.txt", "docs/", "one.txt", "two.txt", "three.txt"]
    );
    assert!(unzip_accepts(&path));
}

#[test]
fn a_new_folder_and_an_empty_file_take_the_lean_append() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), &original_fixture());
    let hooks = Recording::default();
    let changeset = Changeset {
        mkdirs: vec!["fresh".to_string()],
        adds: vec![add_bytes("fresh/empty.txt", b"")],
        ..Default::default()
    };

    apply(&path, &changeset, &hooks).expect("the edit applies");

    assert!(hooks.rewrite().is_some());
    let back = read_back(&path);
    assert!(back.contains(&("fresh/".to_string(), Vec::new())));
    assert!(back.contains(&("fresh/empty.txt".to_string(), Vec::new())));
    assert!(unzip_accepts(&path));
}

/// Its progress counts only what it writes: the kept entries cost nothing.
#[test]
fn a_lean_append_reports_only_the_new_entries() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), &original_fixture());
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("added.bin", &[b'z'; 100])]), &hooks).expect("the add applies");

    let progress = hooks.progress.lock().expect("lock");
    let last = progress.last().expect("a final tick");
    assert_eq!((last.entries_done, last.entries_total), (1, 1));
    assert_eq!((last.bytes_done, last.bytes_total), (100, 100));
    assert_eq!(last.entries_changed, 1);
}

#[test]
fn deletes_renames_and_overwrites_take_the_full_rewrite() {
    let edits = [
        Changeset {
            adds: vec![add_bytes("new.txt", b"new")],
            deletes: vec!["keep.txt".to_string()],
            ..Default::default()
        },
        Changeset {
            adds: vec![add_bytes("new.txt", b"new")],
            renames: vec![("keep.txt".to_string(), "kept.txt".to_string())],
            ..Default::default()
        },
        Changeset {
            adds: vec![add_bytes("keep.txt", b"replaced")],
            replaced_files: vec!["keep.txt".to_string()],
            ..Default::default()
        },
    ];
    for (which, changeset) in ["delete", "rename", "overwrite"].into_iter().zip(edits) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = write_zip(tmp.path(), &original_fixture());
        let hooks = Recording::default();
        apply(&path, &changeset, &hooks).expect("the edit applies");
        assert_eq!(
            hooks.rewrite(),
            None,
            "removing bytes ({which}) rewrites the whole archive"
        );
        assert!(unzip_accepts(&path));
    }
}

/// An add whose name the archive already holds isn't an append, and nobody asked
/// to replace what's there, so nothing is written.
#[test]
fn an_add_over_an_existing_name_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let original = original_fixture();
    let path = write_zip(tmp.path(), &original);
    let hooks = Recording::default();

    let result = apply(&path, &adding(vec![add_bytes("keep.txt", b"twin")]), &hooks);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "keep.txt"),
        "got {result:?}"
    );
    assert_eq!(hooks.rewrite(), None);
    assert_eq!(
        std::fs::read(&path).expect("read"),
        original,
        "the original is untouched"
    );
    assert!(leftover_temps(tmp.path()).is_empty());
}

#[test]
fn a_cancel_midway_leaves_the_original_and_no_temp() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let original = original_fixture();
    let path = write_zip(tmp.path(), &original);
    // The first tick is the totals; cancel lands inside the multi-chunk add.
    let hooks = Recording::cancelling_after(3);
    let big = vec![b'x'; ADD_CHUNK_BYTES * 4];

    let result = apply(&path, &adding(vec![add_bytes("big.bin", &big)]), &hooks);

    assert!(matches!(result, Err(MutationError::Cancelled)), "got {result:?}");
    assert_eq!(
        std::fs::read(&path).expect("read"),
        original,
        "the original is untouched"
    );
    assert!(leftover_temps(tmp.path()).is_empty(), "the temp is gone");
    assert_eq!(hooks.rewrite(), None);
}

#[test]
fn a_source_that_cant_be_read_leaves_the_original_and_no_temp() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let original = original_fixture();
    let path = write_zip(tmp.path(), &original);
    let changeset = adding(vec![AddEntry {
        inner_path: "gone.txt".to_string(),
        source: AddSource::LocalPath(tmp.path().join("not-there.txt")),
    }]);

    let result = apply(&path, &changeset, &NoHooks);

    assert!(
        matches!(result, Err(MutationError::ReadSource { .. })),
        "got {result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("read"), original);
    assert!(leftover_temps(tmp.path()).is_empty());
}

/// The comment rides the new end record, byte for byte.
#[test]
fn the_archive_comment_survives_a_lean_append() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
    writer
        .set_raw_comment(Box::from(&b"Release 1.2 \xff raw"[..]))
        .expect("comment");
    writer.start_file("a.txt", SimpleFileOptions::default()).expect("entry");
    writer.write_all(b"a").expect("bytes");
    let path = write_zip(tmp.path(), &writer.finish().expect("finish").into_inner());
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("b.txt", b"b")]), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    let archive = ZipArchive::new(File::open(&path).expect("open")).expect("parses");
    assert_eq!(archive.comment(), b"Release 1.2 \xff raw");
    assert!(unzip_accepts(&path));
}

/// Bytes after the end record leave no way to know what a cut would lose, and a
/// stub whose offsets don't count it can't take records that do. Both take the
/// full rewrite, which normalizes the layout, so the next add is lean again.
#[test]
fn a_layout_the_append_cant_trust_takes_the_full_rewrite() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut stubbed = b"#!/bin/sh\nexit 0\n".to_vec();
    stubbed.extend(original_fixture());
    let mut trailing = original_fixture();
    trailing.extend_from_slice(b"trailing bytes");
    for bytes in [stubbed, trailing] {
        let path = write_zip(tmp.path(), &bytes);
        let hooks = Recording::default();
        apply(&path, &adding(vec![add_bytes("one.txt", b"1")]), &hooks).expect("the add applies");
        assert_eq!(hooks.rewrite(), None, "the odd layout rewrites in full");
        assert!(unzip_accepts(&path));

        let again = Recording::default();
        apply(&path, &adding(vec![add_bytes("two.txt", b"2")]), &again).expect("the next add applies");
        assert!(again.rewrite().is_some(), "the rewritten layout appends lean");
        assert!(unzip_accepts(&path));
        assert_eq!(read_back(&path).len(), 5);
    }
}

/// Entries written with data descriptors (bit 3, sizes after the data, the
/// shape a streaming zipper writes) stay in place byte for byte.
#[test]
fn entries_with_data_descriptors_stay_readable() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut writer = ZipWriter::new_stream(Vec::new());
    for (name, bytes) in [
        ("streamed.txt", &b"streamed and deflated, streamed"[..]),
        ("two.bin", &[7u8; 5000][..]),
    ] {
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .expect("entry");
        writer.write_all(bytes).expect("bytes");
    }
    let original = writer.finish().expect("finish").into_inner();
    let path = write_zip(tmp.path(), &original);
    let has_descriptors = ZipArchive::new(File::open(&path).expect("open"))
        .expect("parses")
        .by_index_raw(0)
        .expect("entry")
        .flags()
        .is_using_data_descriptor();
    assert!(has_descriptors, "the fixture carries data descriptors");
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("added.txt", b"added")]), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    let back = read_back(&path);
    assert_eq!(
        back[0],
        ("streamed.txt".to_string(), b"streamed and deflated, streamed".to_vec())
    );
    assert_eq!(back[1], ("two.bin".to_string(), vec![7u8; 5000]));
    assert_eq!(back[2], ("added.txt".to_string(), b"added".to_vec()));
    assert!(unzip_accepts(&path));
}

/// Entries carrying ZIP64 extras keep them: their records are copied, not
/// rewritten.
#[test]
fn entries_with_zip64_extras_keep_them() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(
        tmp.path(),
        &build_zip(&[
            zip64_stored("big-shaped.txt", b"zip64 shaped".to_vec()),
            stored("plain.txt", b"plain".to_vec()),
        ]),
    );
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("added.txt", b"added")]), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    let back = read_back(&path);
    assert_eq!(back[0], ("big-shaped.txt".to_string(), b"zip64 shaped".to_vec()));
    assert_eq!(back.len(), 3);
    assert!(unzip_accepts(&path));
}

/// Crossing 65,535 entries needs ZIP64 end records, which the classic one then
/// points to; a reader that misses them sees a truncated count.
#[test]
fn crossing_the_classic_entry_count_writes_zip64_end_records() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for i in 0..65_534u32 {
        writer.start_file(format!("{i}"), options).expect("entry");
    }
    let path = write_zip(tmp.path(), &writer.finish().expect("finish").into_inner());
    let before = ZipEnd::read(&mut File::open(&path).expect("open"))
        .expect("read")
        .expect("an end");
    assert!(!before.zip64, "the fixture fits the classic record");
    let hooks = Recording::default();

    let adds = vec![add_bytes("new-1", b"1"), add_bytes("new-2", b"2")];
    apply(&path, &adding(adds), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    let end = ZipEnd::read(&mut File::open(&path).expect("open"))
        .expect("read")
        .expect("an end");
    assert!(end.zip64, "65,536 entries need ZIP64 end records");
    assert_eq!(end.entries, 65_536);
    let mut archive = ZipArchive::new(File::open(&path).expect("open")).expect("parses");
    assert_eq!(archive.len(), 65_536);
    let mut last = String::new();
    archive
        .by_name("new-2")
        .expect("the last add")
        .read_to_string(&mut last)
        .expect("read");
    assert_eq!(last, "2");
    assert!(unzip_accepts(&path));

    // And the next add reads those records back and keeps them.
    let again = Recording::default();
    apply(&path, &adding(vec![add_bytes("new-3", b"3")]), &again).expect("the next add applies");
    assert!(again.rewrite().is_some());
    assert_eq!(
        ZipArchive::new(File::open(&path).expect("open")).expect("parses").len(),
        65_537
    );
}

/// A read-only archive is edited like any other, and keeps its mode.
#[cfg(unix)]
#[test]
fn a_read_only_archive_takes_the_lean_append_and_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = write_zip(tmp.path(), &original_fixture());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).expect("chmod");
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("new.txt", b"new")]), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode, 0o444);
    assert_eq!(read_back(&path).len(), 4);
}

/// An empty archive (an end record and nothing else) takes its first entries lean.
#[test]
fn an_empty_archive_takes_its_first_entry() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let empty = ZipWriter::new(io::Cursor::new(Vec::new()))
        .finish()
        .expect("finish")
        .into_inner();
    let path = write_zip(tmp.path(), &empty);
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("first.txt", b"first")]), &hooks).expect("the add applies");

    let rewrite = hooks.rewrite().expect("lean");
    assert_eq!((rewrite.kept_len, rewrite.original_cd_len), (0, 0));
    assert_eq!(read_back(&path), vec![("first.txt".to_string(), b"first".to_vec())]);
    assert!(unzip_accepts(&path));
}

/// An archive Info-ZIP made (its extra fields, folder entries, and data
/// descriptors when it zips from a pipe) appends lean and still tests clean in
/// Info-ZIP's own `unzip`. Skipped where `zip` isn't installed.
#[test]
fn an_info_zip_archive_takes_the_lean_append() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let tree = tmp.path().join("proj");
    std::fs::create_dir_all(tree.join("src")).expect("mkdir");
    std::fs::write(tree.join("src/main.txt"), "main, main, main, main").expect("write");
    std::fs::write(tree.join("readme.txt"), "readme").expect("write");
    let zipped = std::process::Command::new("zip")
        .current_dir(tmp.path())
        .args(["-r", "-q", "a.zip", "proj"])
        .status();
    if !zipped.is_ok_and(|status| status.success()) {
        return; // no `zip` on this machine
    }
    let path = tmp.path().join("a.zip");
    let hooks = Recording::default();

    apply(&path, &adding(vec![add_bytes("proj/added.txt", b"added")]), &hooks).expect("the add applies");

    assert!(hooks.rewrite().is_some());
    assert!(unzip_accepts(&path));
    let names: Vec<String> = read_back(&path).into_iter().map(|(name, _)| name).collect();
    assert!(names.contains(&"proj/src/main.txt".to_string()));
    assert_eq!(names.last().map(String::as_str), Some("proj/added.txt"));
}
