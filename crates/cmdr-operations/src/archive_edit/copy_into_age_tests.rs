//! Copy INTO a zip under "Overwrite older": how much older an entry must be.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume` (windows-port plan, tasks 35 and 36).

use cmdr_archive::{ArchiveFormat, ArchiveIndex, LocalFileSource};

use super::copy_into_tests::run_policy_copy_into;
use super::test_support::*;

/// A zip stores its entries' times in 2 s steps, so an entry two seconds older
/// than the file it was packed from is still that file.
#[tokio::test]
async fn overwrite_older_counts_an_entry_two_seconds_older_as_equal() {
    let engine = TestOperations::new();
    for (seconds_ahead, expected) in [(2, b"KEEP".as_slice()), (3, b"INCOMING".as_slice())] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(&archive, &[("d/f.txt", b"KEEP")]);
        let entry_modified = {
            let src = LocalFileSource::open(&archive).expect("open archive");
            let index = ArchiveIndex::parse(Arc::new(src), ArchiveFormat::Zip, None).expect("parse index");
            index.get("d/f.txt").and_then(|n| n.modified).expect("entry mtime")
        };
        let src_root = tmp.path().join("src");
        std::fs::create_dir_all(src_root.join("d")).expect("mkdir");
        std::fs::write(src_root.join("d/f.txt"), b"INCOMING").expect("w");
        let modified = std::time::UNIX_EPOCH + Duration::from_secs(entry_modified as u64 + seconds_ahead);
        std::fs::set_times(
            src_root.join("d/f.txt"),
            std::fs::FileTimes::new().set_modified(modified),
        )
        .expect("mtime");

        let events = run_policy_copy_into(
            &engine,
            &archive,
            &src_root,
            "d",
            ConflictResolution::OverwriteOlder,
            false,
        )
        .await;
        wait_until_async(Duration::from_secs(5), "the write-complete event", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;
        assert_eq!(
            read_entry(&archive, "d/f.txt").as_deref(),
            Some(expected),
            "the source is {seconds_ahead} s newer"
        );
    }
}
