//! The 7z producer: what it writes reads back through Cmdr's own reader, with
//! and without a password, with and without an encrypted header.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use cmdr_archive::{ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource};
use cmdr_fs::rt::Runtime;

use sevenz_rust2::ArchiveReader;

use super::super::left_out::LeftOut;
use super::*;
use crate::types::ArchivePassword;

const PASSWORD: &str = "test-password-12345678";

fn entry(name: &str, bytes: &[u8], is_directory: bool) -> FreshZipEntry {
    FreshZipEntry {
        name: name.into(),
        source: FreshZipSource::Bytes(bytes.to_vec()),
        size: bytes.len() as u64,
        is_directory,
        modified: None,
        unix_mode: None,
        growth: Default::default(),
    }
}

fn tree() -> Vec<FreshZipEntry> {
    vec![
        entry("project/", b"", true),
        entry("project/readme.txt", b"top secret notes", false),
        entry("project/empty.txt", b"", false),
        entry("project/sub/", b"", true),
        entry("project/sub/deep.txt", b"nested secret", false),
    ]
}

fn write(entries: Vec<FreshZipEntry>, options: &SevenZOptions<'_>) -> Result<Vec<u8>, FreshZipError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("out.7z");
    let written = produce_7z(entries, options, &out, &FreshZipCancellation::new(None), None)?;
    let bytes = std::fs::read(&out).expect("read 7z");
    assert_eq!(written, bytes.len() as u64, "the reported size is the file's");
    Ok(bytes)
}

fn plain() -> SevenZOptions<'static> {
    SevenZOptions {
        level: None,
        password: None,
        encrypt_filenames: false,
    }
}

fn parse(bytes: &[u8], password: Option<&str>) -> Result<(ArchiveIndex, Arc<dyn ArchiveByteSource>), ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::SevenZ, password)?;
    Ok((index, source))
}

async fn read(
    index: &ArchiveIndex,
    source: &Arc<dyn ArchiveByteSource>,
    path: &str,
    password: Option<&str>,
) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, Arc::clone(source), password, &Runtime::current())?;
    let mut data = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        data.extend(chunk?);
    }
    Ok(data)
}

fn names(index: &ArchiveIndex, dir: &str) -> Vec<(String, bool)> {
    let mut names: Vec<_> = index
        .list(dir)
        .unwrap_or_default()
        .into_iter()
        .map(|node| (node.name, node.is_dir))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_plain_7z_reads_back_as_the_planned_tree() {
    let bytes = write(tree(), &plain()).expect("produce");
    let (index, source) = parse(&bytes, None).expect("parse");

    assert_eq!(names(&index, ""), vec![("project".into(), true)]);
    assert_eq!(
        names(&index, "project"),
        vec![
            ("empty.txt".into(), false),
            ("readme.txt".into(), false),
            ("sub".into(), true)
        ]
    );
    assert!(!index.has_encrypted_entries());
    assert_eq!(
        read(&index, &source, "project/readme.txt", None).await.expect("read"),
        b"top secret notes"
    );
    assert_eq!(
        read(&index, &source, "project/empty.txt", None).await.expect("read"),
        b""
    );
    assert_eq!(
        read(&index, &source, "project/sub/deep.txt", None).await.expect("read"),
        b"nested secret"
    );
}

#[tokio::test]
async fn a_password_encrypts_the_contents_and_leaves_names_listable() {
    let password = ArchivePassword::new(PASSWORD.into()).expect("non-empty");
    let options = SevenZOptions {
        level: None,
        password: Some(&password),
        encrypt_filenames: false,
    };
    let bytes = write(tree(), &options).expect("produce");
    let (index, source) = parse(&bytes, None).expect("names list without the password");

    assert!(index.has_encrypted_entries());
    assert_eq!(
        read(&index, &source, "project/readme.txt", Some(PASSWORD))
            .await
            .expect("decrypts"),
        b"top secret notes"
    );
    let wrong = read(&index, &source, "project/readme.txt", Some("wrong-password")).await;
    assert!(matches!(wrong, Err(ArchiveError::WrongPassword)), "got {wrong:?}");
    assert!(matches!(
        read(&index, &source, "project/readme.txt", None).await,
        Err(ArchiveError::Encrypted)
    ));
}

#[tokio::test]
async fn encrypted_filenames_need_the_password_even_to_list() {
    let password = ArchivePassword::new(PASSWORD.into()).expect("non-empty");
    let options = SevenZOptions {
        level: None,
        password: Some(&password),
        encrypt_filenames: true,
    };
    let bytes = write(tree(), &options).expect("produce");

    assert!(matches!(parse(&bytes, None), Err(ArchiveError::Encrypted)));
    assert!(matches!(
        parse(&bytes, Some("wrong-password")),
        Err(ArchiveError::WrongPassword)
    ));
    let (index, source) = parse(&bytes, Some(PASSWORD)).expect("lists with the password");
    assert_eq!(
        read(&index, &source, "project/sub/deep.txt", Some(PASSWORD))
            .await
            .expect("decrypts"),
        b"nested secret"
    );
}

#[test]
fn encrypting_filenames_without_a_password_leaves_the_header_plain() {
    let options = SevenZOptions {
        level: None,
        password: None,
        encrypt_filenames: true,
    };
    let bytes = write(tree(), &options).expect("produce");
    assert!(parse(&bytes, None).is_ok());
}

/// `[AES, LZMA2]`: compressed first, then encrypted, so a compressible payload shrinks.
#[test]
fn an_encrypted_7z_is_still_compressed() {
    let payload = b"the quick brown fox jumps over the lazy dog\n".repeat(4_000);
    let password = ArchivePassword::new(PASSWORD.into()).expect("non-empty");
    let options = SevenZOptions {
        level: Some(6),
        password: Some(&password),
        encrypt_filenames: true,
    };
    let bytes = write(vec![entry("data.txt", &payload, false)], &options).expect("produce");
    assert!(
        (bytes.len() as u64) < payload.len() as u64 / 10,
        "stored size {} vs payload size {}: AES must wrap the compressed bytes",
        bytes.len(),
        payload.len()
    );
}

#[test]
fn a_tree_of_only_folders_and_empty_files_is_a_valid_7z() {
    let entries = vec![entry("empty/", b"", true), entry("empty/nothing.txt", b"", false)];
    let bytes = write(entries, &plain()).expect("produce");
    let (index, _) = parse(&bytes, None).expect("parse");
    assert_eq!(names(&index, "empty"), vec![("nothing.txt".into(), false)]);
}

#[test]
fn modes_and_dates_survive() {
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let entries = vec![FreshZipEntry {
        modified: Some(modified),
        unix_mode: Some(0o750),
        ..entry("tool.sh", b"#!/bin/sh\n", false)
    }];
    let bytes = write(entries, &plain()).expect("produce");
    let (index, _) = parse(&bytes, None).expect("parse");
    let node = index.get("tool.sh").expect("entry");
    assert_eq!(node.mode, Some(0o750));
    assert_eq!(node.modified, Some(1_700_000_000));
}

#[test]
fn a_source_shorter_than_planned_stops_with_the_count() {
    let mut short = entry("data.bin", b"abc", false);
    short.size = 10;
    let result = write(vec![entry("a.txt", b"one", false), short], &plain());
    assert!(
        matches!(
            result,
            Err(FreshZipError::CountMismatch { ref entry, expected: 10, actual: 3 }) if entry == "data.bin"
        ),
        "got {result:?}"
    );
}

#[test]
fn a_cancelled_run_stops_typed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cancellation = FreshZipCancellation::new(None);
    cancellation.request();
    let result = produce_7z(tree(), &plain(), &dir.path().join("out.7z"), &cancellation, None);
    assert!(matches!(result, Err(FreshZipError::Cancelled)), "got {result:?}");
}

#[test]
fn progress_counts_every_entry_and_every_source_byte() {
    let ticks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&ticks);
    let observer: FreshZipProgressObserver = Arc::new(move |tick| {
        seen.lock().expect("ticks lock").push(tick);
        false
    });
    let dir = tempfile::tempdir().expect("tempdir");
    produce_7z(
        tree(),
        &plain(),
        &dir.path().join("out.7z"),
        &FreshZipCancellation::new(None),
        Some(observer),
    )
    .expect("produce");
    let last = *ticks.lock().expect("ticks lock").last().expect("ticks");
    assert_eq!(last.entries_done, 5);
    assert_eq!(
        last.source_bytes_done,
        (b"top secret notes".len() + b"nested secret".len()) as u64
    );
}

#[test]
fn an_observer_asking_to_stop_cancels_the_run() {
    let observer: FreshZipProgressObserver = Arc::new(|_| true);
    let dir = tempfile::tempdir().expect("tempdir");
    let result = produce_7z(
        tree(),
        &plain(),
        &dir.path().join("out.7z"),
        &FreshZipCancellation::new(None),
        Some(observer),
    );
    assert!(matches!(result, Err(FreshZipError::Cancelled)), "got {result:?}");
}

/// A plan of `files` files of assorted sizes and names under a few folders, with a folder and
/// an empty file every so often, and a mode on what a local disk would give one.
fn plan_of_many(files: usize, with_modes: bool) -> super::super::fresh_plan::FreshPlan {
    use super::super::fresh_plan::{FreshPlan, PlannedSource};
    let entries = (0..files)
        .map(|index| {
            let is_directory = index % 50 == 0;
            // Mostly plain names of an ordinary length, some whose UTF-8 is longer than their UTF-16.
            let mut name = format!(
                "some-folder/nested-package/{}/{index:08}",
                "deep-folder/".repeat(index % 9)
            );
            if index % 7 == 0 {
                name.push_str("-写真-été");
            }
            if is_directory {
                name.push('/');
            }
            let size = if is_directory || index % 11 == 0 {
                0
            } else {
                index % 300
            };
            PlannedEntry {
                name,
                original: crate::testing::app_path_buf("/source"),
                look: None,
                node: None,
                source: PlannedSource::Bytes(vec![b'x'; size]),
                size: size as u64,
                is_directory,
                modified: None,
                unix_mode: with_modes.then_some(0o644),
            }
        })
        .collect();
    FreshPlan {
        source_volume: Arc::new(cmdr_fs::volume::InMemoryVolume::new("source")),
        entries,
        source_bytes: 0,
        left_out: LeftOut::default(),
        sidecars: true,
        grown: Default::default(),
    }
}

/// Compress refuses a 7z whose header the reader would, so the estimate has to be the reader's
/// own number: over it and Compress refuses a 7z Cmdr could open, well under and the refusal comes
/// only after packing. Held to what the real writer writes and the real parser charges: a limit
/// just under the estimate is refused, and one 2 KiB over it (what doesn't grow with the
/// entries) reads.
#[test]
fn the_header_estimate_is_what_the_reader_charges_and_never_more() {
    for with_modes in [true, false] {
        let plan = plan_of_many(1_000, with_modes);
        let estimate = header_bytes(&plan.entries);
        let bytes = write(plan.bridged().0, &plain()).expect("produce");
        let reads = |limit_kib| {
            let source = Cursor::new(&bytes);
            ArchiveReader::new_with_memory_limit(source, Password::empty(), limit_kib).is_ok()
        };

        assert!(
            !reads((estimate - 1) / 1024),
            "modes {with_modes}: {estimate} B is over what the reader charges"
        );
        assert!(
            reads(estimate.div_ceil(1024) + 2),
            "modes {with_modes}: {estimate} B is under what the reader charges"
        );
    }
}
