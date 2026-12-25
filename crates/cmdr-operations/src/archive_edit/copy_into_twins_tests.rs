//! A copy or move INTO a zip off a share that lists two files under one name (#2283).
#![cfg(unix)] // `run_policy_copy_into`'s source volume is POSIX-only.

use super::copy_into_tests::run_policy_copy_into;
use super::test_support::*;

/// #2283: two files under one listed name, or one no lookup finds. The rest goes in, the other
/// stays out by name, and a move keeps its source.
#[tokio::test]
async fn into_a_zip_goes_the_twin_that_opens_and_the_other_is_named() {
    use cmdr_fs::testing::{PlayedTwin, TestDir};
    const ROW: &str = "cafe\u{301}.txt";

    for (is_move, reachable) in [(false, true), (true, true), (false, false), (true, false)] {
        let engine = TestOperations::new();
        let dir = TestDir::new("deep-twins-into-zip");
        let old = dir.join("letters").join("old");
        std::fs::create_dir_all(&old).expect("folders");
        std::fs::write(old.join("plain.txt"), b"plain").expect("a file");
        std::fs::write(old.join("the-other-one"), b"decomposed").expect("the other one");
        if reachable {
            std::fs::write(old.join(ROW), b"composed").expect("the one that opens");
        }
        let _played = PlayedTwin::of(&old, "the-other-one", ROW);
        let archive = dir.join("a.zip");
        write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

        let policy = ConflictResolution::Rename;
        let events = run_policy_copy_into(&engine, &archive, &dir, "letters", policy, is_move).await;
        wait_until_async(Duration::from_secs(60), "the write-complete event", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;

        let packed = read_entry(&archive, &format!("letters/old/{ROW}"));
        assert_eq!(packed.as_deref(), reachable.then_some(b"composed".as_slice()));
        assert_eq!(read_entry(&archive, "letters/old/cafe\u{301} (1).txt"), None, "once");
        assert!(read_entry(&archive, "letters/old/plain.txt").is_some());
        assert!(old.join("plain.txt").exists() && old.join("the-other-one").exists());
        let complete = events.complete.lock_ignore_poison()[0].clone();
        let said = complete.out_of_reach.expect("it says what stayed out");
        let items = said.unreached.expect("of this kind");
        assert_eq!((items.item_count, items.named[0].name.as_str()), (1, ROW));
        assert_eq!((said.skipped_files, complete.files_skipped), (1, 1));
        assert_eq!(said.folders_kept, u32::from(is_move));
    }
}
