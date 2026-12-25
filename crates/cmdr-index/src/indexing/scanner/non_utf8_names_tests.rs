//! What the drive index stores for a file whose name isn't UTF-8, on
//! Linux (APFS and HFS+ refuse such a name, so macOS can't make one).

#![cfg(target_os = "linux")] // Only Linux makes a non-UTF-8 name (APFS refuses it, NTFS names are UTF-16)

use std::fs;
use std::os::unix::ffi::OsStrExt;

use cmdr_fs::testing::test_volume_id;

use super::test_fixtures::setup_writer;
use super::*;
use crate::indexing::store::{IndexStore, ROOT_ID};

/// Scans a fresh tree holding `files` (raw name bytes, contents) and returns the
/// rows the index holds under its root, as `(name, logical size)`, sorted.
fn indexed_rows_after_scanning(files: &[(&[u8], &[u8])]) -> Vec<(String, Option<u64>)> {
    // The system temp folder, ❌ not `scan_test_tempdir` (the working folder): in the macOS-hosted
    // Docker lane the checkout is shared from APFS, which can't hold a non-UTF-8 name, so a raw
    // name written there lands respelled. A mount-rooted space keeps the boot disk's `/tmp`
    // exclusion off this walk.
    let scan_root = tempfile::tempdir().expect("a scratch folder");
    for (name, contents) in files {
        fs::write(scan_root.path().join(std::ffi::OsStr::from_bytes(name)), contents).expect("a fixture file");
    }
    let (writer, db_path, _db_dir) = setup_writer();
    let config = ScanConfig {
        root: scan_root.path().to_path_buf(),
        batch_size: 100,
        num_threads: 1,
        space: IndexPathSpace::mount_rooted(scan_root.path().to_string_lossy()),
    };
    let (_handle, join_handle) =
        scan_volume(config, &writer, VolumeWork::for_test(&test_volume_id("scanner-test"))).unwrap();
    join_handle.join().expect("scan thread panicked").expect("the scan");
    writer.flush_blocking().unwrap();
    writer.shutdown();
    let store = IndexStore::open(&db_path).unwrap();
    let mut rows: Vec<_> = store
        .list_children(ROOT_ID)
        .unwrap()
        .into_iter()
        .map(|row| (row.name, row.logical_size))
        .collect();
    rows.sort();
    rows
}

/// ❗ Flipped by the lossless-name change (#1236): the index names a non-UTF-8 file by its
/// escaped spelling (the text a pane sends), so two names that differ only in their invalid
/// bytes, and a UTF-8 sibling literally named `caf\u{FFFD}.txt`, are three rows, each its own
/// file's (they used to collapse into ONE lossy row, two files silently dropped).
#[test]
fn the_index_stores_non_utf8_names_by_their_own_spellings() {
    assert_eq!(
        indexed_rows_after_scanning(&[(b"caf\xe9.txt", b"1")]),
        vec![("caf\u{10FEE9}.txt".to_string(), Some(1))],
        "one non-UTF-8 file"
    );
    let rows = indexed_rows_after_scanning(&[
        (b"caf\xe9.txt", b"1"),
        (b"caf\xe8.txt", b"22"),
        ("caf\u{FFFD}.txt".as_bytes(), b"333"),
    ]);
    assert_eq!(
        rows,
        vec![
            ("caf\u{FFFD}.txt".to_string(), Some(3)),
            ("caf\u{10FEE8}.txt".to_string(), Some(2)),
            ("caf\u{10FEE9}.txt".to_string(), Some(1)),
        ],
        "three files, three rows"
    );
}
