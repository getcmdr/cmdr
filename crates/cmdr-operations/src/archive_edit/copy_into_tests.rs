//! Non-interactive copy/move INTO a zip: the basic directory-tree copy, the
//! pre-resolved conflict policies (Rename, conditional overwrite, move-delete
//! gating), the data-safety handling of unrepresentable source entries
//! (symlinks / special files), and the remote-parent copy-into path.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use super::test_support::*;

#[tokio::test]
async fn copy_into_adds_a_local_directory_tree_and_skips_conflicts() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    // The archive already holds `payload/existing.txt`, so a Skip-policy copy of a
    // colliding file leaves it untouched while adding the new ones.
    let archive = tmp.path().join("a.zip");
    {
        let file = std::fs::File::create(&archive).expect("create zip");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("payload/existing.txt", SimpleFileOptions::default())
            .expect("start");
        writer.write_all(b"OLD").expect("write");
        writer.finish().expect("finish");
    }

    // A local source tree: payload/{existing.txt, fresh.txt, sub/deep.txt}.
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("payload/sub")).expect("mkdir src");
    std::fs::write(src_root.join("payload/existing.txt"), b"NEW").expect("w1");
    std::fs::write(src_root.join("payload/fresh.txt"), b"fresh").expect("w2");
    std::fs::write(src_root.join("payload/sub/deep.txt"), b"deep").expect("w3");

    // A local-FS source volume rooted at src_root (drives `local_path()`).
    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    // Destination is the archive ROOT, so the source dir `payload` lands as `payload/`.
    let dest = archive.clone();
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("payload")],
            dest,
            unique_lane_id(),
            ConflictResolution::Skip,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start copy-into");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The colliding file kept its OLD bytes (Skip), the new files were added.
    assert_eq!(
        read_entry(&archive, "payload/existing.txt").as_deref(),
        Some(b"OLD".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "payload/fresh.txt").as_deref(),
        Some(b"fresh".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "payload/sub/deep.txt").as_deref(),
        Some(b"deep".as_slice())
    );
}

// ---- Non-interactive policy coverage (Rename / conditional / move gating) --

/// Runs a non-interactive copy/move INTO `archive` of local dir `src_rel` under a
/// pre-resolved `policy`, landing at the archive root. Returns the collector.
pub(super) async fn run_policy_copy_into(
    engine: &TestOperations,
    archive: &Path,
    src_root: &Path,
    src_rel: &str,
    policy: ConflictResolution,
    is_move: bool,
) -> Arc<CollectorEventSink> {
    use cmdr_local::LocalPosixVolume;

    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join(src_rel)],
            archive.to_path_buf(),
            unique_lane_id(),
            policy,
            0,
            is_move,
            None,
            None,
        )
        .await
        .expect("start policy copy-into");
    events
}

#[tokio::test]
async fn rename_policy_picks_the_next_free_numbered_name() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    // Both `existing.txt` AND `existing (1).txt` are taken, so Rename must land on
    // `existing (2).txt` — pinning the extension placement AND the skip-taken loop.
    write_multi_zip(
        &archive,
        &[
            ("d/existing.txt", b"OLD"),
            ("d/existing (1).txt", b"OLD1"),
            ("d/.env", b"OLD_ENV"),
        ],
    );

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/existing.txt"), b"NEW").expect("w1");
    // A DOTFILE has no stem before its dot, so the whole name (incl. the leading
    // dot) is the stem and the ` (n)` suffix goes at the END: `.env (1)`, not
    // ` (1).env`. Pins the extension-placement guard.
    std::fs::write(src_root.join("d/.env"), b"ENV").expect("w2");

    let events = run_policy_copy_into(&engine, &archive, &src_root, "d", ConflictResolution::Rename, false).await;

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // Originals untouched; the incoming file lands under the next free name with
    // the extension kept BEFORE the ` (n)` suffix.
    assert_eq!(
        read_entry(&archive, "d/existing.txt").as_deref(),
        Some(b"OLD".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "d/existing (1).txt").as_deref(),
        Some(b"OLD1".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "d/existing (2).txt").as_deref(),
        Some(b"NEW".as_slice()),
        "Rename must pick the next free ` (n)` name and keep the extension in place"
    );
    assert_eq!(
        read_entry(&archive, "d/.env").as_deref(),
        Some(b"OLD_ENV".as_slice()),
        "the original dotfile is kept"
    );
    assert_eq!(
        read_entry(&archive, "d/.env (1)").as_deref(),
        Some(b"ENV".as_slice()),
        "a renamed dotfile keeps its whole name as the stem: `.env (1)`, not ` (1).env`"
    );
}

#[tokio::test]
async fn overwrite_smaller_overwrites_only_a_strictly_smaller_entry() {
    let engine = TestOperations::new();
    // Case A: the archive entry is LARGER than the source → skip (kept).
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive_a = tmp.path().join("a.zip");
    write_multi_zip(&archive_a, &[("d/f.txt", b"BIGDATA")]); // 7 bytes
    let src_a = tmp.path().join("srca");
    std::fs::create_dir_all(src_a.join("d")).expect("mkdir");
    std::fs::write(src_a.join("d/f.txt"), b"hi").expect("w"); // 2 bytes
    let events_a = run_policy_copy_into(
        &engine,
        &archive_a,
        &src_a,
        "d",
        ConflictResolution::OverwriteSmaller,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_a.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_a, "d/f.txt").as_deref(),
        Some(b"BIGDATA".as_slice()),
        "a larger destination must NOT be overwritten under OverwriteSmaller"
    );

    // Case B: the archive entry is SMALLER than the source → overwrite.
    let archive_b = tmp.path().join("b.zip");
    write_multi_zip(&archive_b, &[("d/f.txt", b"hi")]); // 2 bytes
    let src_b = tmp.path().join("srcb");
    std::fs::create_dir_all(src_b.join("d")).expect("mkdir");
    std::fs::write(src_b.join("d/f.txt"), b"BIGDATA").expect("w"); // 7 bytes
    let events_b = run_policy_copy_into(
        &engine,
        &archive_b,
        &src_b,
        "d",
        ConflictResolution::OverwriteSmaller,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_b.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_b, "d/f.txt").as_deref(),
        Some(b"BIGDATA".as_slice()),
        "a strictly smaller destination must be overwritten under OverwriteSmaller"
    );

    // Case C: EQUAL sizes → skip (the comparison is strict `<`, not `<=`).
    let archive_c = tmp.path().join("c.zip");
    write_multi_zip(&archive_c, &[("d/f.txt", b"AB")]); // 2 bytes
    let src_c = tmp.path().join("srcc");
    std::fs::create_dir_all(src_c.join("d")).expect("mkdir");
    std::fs::write(src_c.join("d/f.txt"), b"XY").expect("w"); // 2 bytes, equal
    let events_c = run_policy_copy_into(
        &engine,
        &archive_c,
        &src_c,
        "d",
        ConflictResolution::OverwriteSmaller,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_c.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_c, "d/f.txt").as_deref(),
        Some(b"AB".as_slice()),
        "an equal-size destination must NOT be overwritten (strict `<`, never `<=`)"
    );
}

#[tokio::test]
async fn overwrite_older_overwrites_only_a_strictly_older_entry() {
    use zip::DateTime;
    use zip::write::SimpleFileOptions;

    let engine = TestOperations::new();
    // Build a zip whose single entry carries a controlled modification date.
    fn write_zip_with_mtime(path: &Path, name: &str, content: &[u8], dt: DateTime) {
        let file = std::fs::File::create(path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file(name, SimpleFileOptions::default().last_modified_time(dt))
            .expect("start");
        writer.write_all(content).expect("write");
        writer.finish().expect("finish");
    }
    let old = DateTime::from_date_and_time(2020, 1, 1, 0, 0, 0).expect("2020 date");
    let new = DateTime::from_date_and_time(2024, 1, 1, 0, 0, 0).expect("2024 date");
    let src_2020 = std::time::UNIX_EPOCH + Duration::from_secs(1_577_836_800); // 2020-01-01Z
    let src_2024 = std::time::UNIX_EPOCH + Duration::from_secs(1_704_067_200); // 2024-01-01Z

    let tmp = tempfile::tempdir().expect("tempdir");

    // Case A: archive entry is NEWER (2024) than the source (2020) → skip.
    let archive_a = tmp.path().join("a.zip");
    write_zip_with_mtime(&archive_a, "d/f.txt", b"KEEP", new);
    let src_a = tmp.path().join("srca");
    std::fs::create_dir_all(src_a.join("d")).expect("mkdir");
    std::fs::write(src_a.join("d/f.txt"), b"INCOMING").expect("w");
    std::fs::set_times(src_a.join("d/f.txt"), std::fs::FileTimes::new().set_modified(src_2020)).expect("mtime");
    let events_a = run_policy_copy_into(
        &engine,
        &archive_a,
        &src_a,
        "d",
        ConflictResolution::OverwriteOlder,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_a.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_a, "d/f.txt").as_deref(),
        Some(b"KEEP".as_slice()),
        "a newer destination must NOT be overwritten under OverwriteOlder"
    );

    // Case B: archive entry is OLDER (2020) than the source (2024) → overwrite.
    let archive_b = tmp.path().join("b.zip");
    write_zip_with_mtime(&archive_b, "d/f.txt", b"KEEP", old);
    let src_b = tmp.path().join("srcb");
    std::fs::create_dir_all(src_b.join("d")).expect("mkdir");
    std::fs::write(src_b.join("d/f.txt"), b"INCOMING").expect("w");
    std::fs::set_times(src_b.join("d/f.txt"), std::fs::FileTimes::new().set_modified(src_2024)).expect("mtime");
    let events_b = run_policy_copy_into(
        &engine,
        &archive_b,
        &src_b,
        "d",
        ConflictResolution::OverwriteOlder,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_b.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_b, "d/f.txt").as_deref(),
        Some(b"INCOMING".as_slice()),
        "a strictly older destination must be overwritten under OverwriteOlder"
    );

    // Case C: EQUAL mtimes → skip (the comparison is strict `<`, not `<=`). Derive
    // the source mtime from the archive entry's ACTUAL parsed value so the two are
    // bit-for-bit equal regardless of DOS-datetime timezone conversion.
    use cmdr_archive::{ArchiveFormat, ArchiveIndex, LocalFileSource};
    let archive_c = tmp.path().join("c.zip");
    write_zip_with_mtime(&archive_c, "d/f.txt", b"KEEP", old);
    let parsed_mtime = {
        let src = LocalFileSource::open(&archive_c).expect("open archive");
        let index = ArchiveIndex::parse(Arc::new(src), ArchiveFormat::Zip, None).expect("parse index");
        index.get("d/f.txt").and_then(|n| n.modified).expect("entry mtime")
    };
    let src_c = tmp.path().join("srcc");
    std::fs::create_dir_all(src_c.join("d")).expect("mkdir");
    std::fs::write(src_c.join("d/f.txt"), b"INCOMING").expect("w");
    std::fs::set_times(
        src_c.join("d/f.txt"),
        std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(parsed_mtime as u64)),
    )
    .expect("mtime");
    let events_c = run_policy_copy_into(
        &engine,
        &archive_c,
        &src_c,
        "d",
        ConflictResolution::OverwriteOlder,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events_c.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive_c, "d/f.txt").as_deref(),
        Some(b"KEEP".as_slice()),
        "an equal-mtime destination must NOT be overwritten (strict `<`, never `<=`)"
    );
}

/// A zip stores its entries' times in 2 s steps, so an entry two seconds older
/// than the file it was packed from is still that file.
#[tokio::test]
async fn overwrite_older_counts_an_entry_two_seconds_older_as_equal() {
    use cmdr_archive::{ArchiveFormat, ArchiveIndex, LocalFileSource};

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

#[tokio::test]
async fn move_into_deletes_the_source_only_on_a_clean_transfer() {
    let engine = TestOperations::new();
    // Clean move (no collision) → the top-level source is deleted after commit.
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir");
    std::fs::write(src_root.join("d/a.txt"), b"aaa").expect("w");

    let events = run_policy_copy_into(&engine, &archive, &src_root, "d", ConflictResolution::Overwrite, true).await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(read_entry(&archive, "d/a.txt").as_deref(), Some(b"aaa".as_slice()));
    wait_until_async(
        Duration::from_secs(5),
        "the moved-out source directory to disappear",
        || !src_root.join("d").exists(),
    )
    .await;
}

/// #2224: on an OS-mounted share a link lists as the folder it points to. One that leads back
/// up is skipped like any link, so a move keeps the source.
#[tokio::test]
async fn move_into_takes_a_looping_share_once_and_keeps_the_source() {
    use crate::hidden_loop_tests::share;
    use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under};

    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let engine = TestOperations::new();
        let dir = share("hidden-loop-zip");
        let _hidden = hide_links_under(&dir, ids);
        let zips = TestDir::new("hidden-loop-zip-dest");
        let archive = zips.join("a.zip");
        write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

        let events = run_policy_copy_into(&engine, &archive, &dir, "album", ConflictResolution::Skip, true).await;
        wait_until_async(Duration::from_secs(5), "the write-complete event", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;

        for name in ["album/a.txt", "album/sub/b.txt", "album/link/other.txt"] {
            assert!(read_entry(&archive, name).is_some(), "{ids:?}: {name}");
        }
        assert_eq!(read_entry(&archive, "album/up/album/a.txt"), None, "{ids:?}");
        assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1, "{ids:?}");
        assert!(
            dir.join("album").join("a.txt").exists(),
            "a move with a skip keeps its source"
        );
    }
}

#[tokio::test]
async fn move_into_with_a_skipped_collision_keeps_the_source() {
    let engine = TestOperations::new();
    // A move where a collision is Skipped must NOT delete the source (its bytes
    // didn't fully land) — the move invariant. Pins `is_move && !any_skipped`.
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/a.txt", b"OLD")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir");
    std::fs::write(src_root.join("d/a.txt"), b"NEW").expect("w1"); // collides → Skip
    std::fs::write(src_root.join("d/b.txt"), b"bbb").expect("w2"); // lands

    let events = run_policy_copy_into(&engine, &archive, &src_root, "d", ConflictResolution::Skip, true).await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The non-colliding file landed, the colliding one kept its OLD bytes, and the
    // source survives because something was skipped.
    assert_eq!(read_entry(&archive, "d/b.txt").as_deref(), Some(b"bbb".as_slice()));
    assert_eq!(read_entry(&archive, "d/a.txt").as_deref(), Some(b"OLD".as_slice()));
    assert!(
        src_root.join("d/a.txt").exists() && src_root.join("d/b.txt").exists(),
        "a partial (skipped) move must NOT delete the source"
    );
}

#[tokio::test]
async fn copy_into_preserves_an_empty_source_directory() {
    let engine = TestOperations::new();
    // An empty source subdir must materialize as an explicit archive dir entry —
    // pins the `!index.exists(&inner) && planned.insert(...)` mkdir guard.
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d/empty_sub")).expect("mkdir empty subdir");
    std::fs::write(src_root.join("d/f.txt"), b"f").expect("w");

    let events = run_policy_copy_into(&engine, &archive, &src_root, "d", ConflictResolution::Skip, false).await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The empty directory survives as an explicit `d/empty_sub/` entry.
    let file = std::fs::File::open(&archive).expect("open");
    let mut zip = ZipArchive::new(file).expect("zip");
    assert!(
        zip.by_name("d/empty_sub/").is_ok(),
        "an empty source directory must be preserved as an explicit archive entry"
    );
}

// ---- Data safety: unrepresentable source entries (symlinks, special files) --
//
// A zip changeset can only carry real files and directories. A symlink or a
// special file (fifo/socket/device) the builder can't represent must NOT be
// silently dropped on a MOVE: dropping it while still deleting the source loses
// the user's data. The all-or-nothing move policy applies — any unrepresentable
// entry marks the batch skipped, so the source is preserved (the move degrades
// to a copy) and the skip is surfaced on the terminal event.

#[cfg(unix)]
#[tokio::test]
async fn move_into_a_top_level_symlink_preserves_the_source_and_surfaces_the_skip() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    std::fs::write(src_root.join("target.txt"), b"real").expect("target");
    cmdr_fs::testing::symlink("target.txt", src_root.join("link")).expect("symlink");

    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.clone(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("link")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start move-into");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // DATA SAFETY: the source symlink survives (it can't be archived, so the move
    // deletes nothing), and it never entered the archive.
    assert!(
        std::fs::symlink_metadata(src_root.join("link")).is_ok(),
        "a moved symlink the archive can't represent must be preserved at the source"
    );
    assert!(
        read_entry(&archive, "link").is_none(),
        "the symlink must not enter the archive"
    );
    let complete = events.complete.lock_ignore_poison();
    assert!(
        complete[0].files_skipped >= 1,
        "the skipped symlink must be surfaced on the terminal event, got {}",
        complete[0].files_skipped
    );
}

/// DATA SAFETY: a POSIX server's `x\a.txt` and `y\a.txt` moved into a zip holding `a.txt`.
/// On Windows the pull's scratch split each into `a.txt`: under Overwrite it replaced the
/// zip's own `a.txt`, and both pulled onto one scratch file before the move deleted both
/// originals. On every host now: the zip's `a.txt` keeps its bytes, and each original either
/// landed as its own entry (macOS, Linux) or stays where it was (Windows, refused per item).
#[tokio::test]
async fn moving_a_backslash_name_into_a_zip_is_refused_and_keeps_both_files() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("a.txt", b"old")]);
    let (_id, source) = register_remote_source(&engine, &[("x\\a.txt", b"new"), ("y\\a.txt", b"other")]).await;
    let events = Arc::new(CollectorEventSink::new());

    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            Arc::clone(&source) as Arc<dyn Volume>,
            vec![PathBuf::from("/x\\a.txt"), PathBuf::from("/y\\a.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start move-into");
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    assert_eq!(read_entry(&archive, "a.txt").as_deref(), Some(&b"old"[..]));
    for (name, bytes) in [("x\\a.txt", &b"new"[..]), ("y\\a.txt", &b"other"[..])] {
        let landed = read_entry(&archive, name);
        let kept = source
            .exists(
                &cmdr_fs::app_path::AppPathBuf::parse(&format!("/{name}"), cmdr_fs::app_path::PathFlavor::Posix)
                    .expect("one name"),
            )
            .await;
        if cfg!(windows) {
            assert!(landed.is_none() && kept, "{name}: refused, and its original stays");
        } else {
            assert_eq!(landed.as_deref(), Some(bytes), "{name}: lands as its own entry");
        }
        assert!(landed.is_some() || kept, "{name}: never lost");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn move_into_a_dir_containing_a_symlink_preserves_the_whole_source_tree() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    // A dir with a real file AND a symlink inside. The walk yields the symlink but
    // the archive can't represent it — the whole move must degrade to a copy.
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    std::fs::write(src_root.join("d/real.txt"), b"real").expect("real");
    cmdr_fs::testing::symlink("real.txt", src_root.join("d/link")).expect("symlink");

    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.clone(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start move-into");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // DATA SAFETY: the source tree survives (a contained symlink can't be archived,
    // so the batch is all-or-nothing skipped and the source dir is NOT removed).
    assert!(
        std::fs::symlink_metadata(src_root.join("d/link")).is_ok(),
        "a symlink inside a moved dir must be preserved (the source dir is not deleted)"
    );
    assert!(
        src_root.join("d/real.txt").exists(),
        "the source dir survives intact when the move degrades to a copy"
    );
    // The real file still landed in the archive (copy semantics for what CAN be
    // represented); only the source deletion is suppressed.
    assert_eq!(
        read_entry(&archive, "d/real.txt").as_deref(),
        Some(b"real".as_slice()),
        "the representable file is still copied into the archive"
    );
    let complete = events.complete.lock_ignore_poison();
    assert!(
        complete[0].files_skipped >= 1,
        "the skipped symlink must be surfaced, got {}",
        complete[0].files_skipped
    );
}

#[cfg(unix)]
#[tokio::test]
async fn move_into_a_broken_symlink_preserves_the_source() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    // A dangling symlink (its target doesn't exist): `symlink_metadata` still
    // succeeds (it's an lstat), so it classifies as neither file nor dir.
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    cmdr_fs::testing::symlink("/nonexistent/target-xyz", src_root.join("broken")).expect("symlink");

    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.clone(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("broken")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start move-into");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        std::fs::symlink_metadata(src_root.join("broken")).is_ok(),
        "a broken symlink must be preserved at the source, never silently deleted"
    );
    let complete = events.complete.lock_ignore_poison();
    assert!(
        complete[0].files_skipped >= 1,
        "the skipped broken symlink must be surfaced, got {}",
        complete[0].files_skipped
    );
}

// ---- Remote-parent copy-into (plan against the pulled-local copy, not a local open) --
//
// A REMOTE archive (direct SMB / MTP parent) has NO real local path, so a route
// that opens the `.zip` with `LocalFileSource::open(archive_path)` fails (MTP) or
// hits the OS mount the design routes around (direct SMB). This pins that the
// non-interactive copy-into plans against the pulled-local working copy.

#[tokio::test]
async fn copy_into_a_remote_archive_lands_the_file_via_the_pulled_local_copy() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    // A local source file to copy INTO the remote archive.
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir src");
    std::fs::write(src_root.join("new.txt"), b"fresh").expect("w");
    let source_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "src",
        src_root.clone(),
        crate::host::testing::pane_order_host(),
    ));

    // The archive lives on a NON-local parent — `/device/bundle.zip` is not a real
    // local file, so planning MUST run against the pulled-local working copy.
    let archive_path = PathBuf::from("/device/bundle.zip");
    let (parent_id, parent) = register_remote_zip(&engine, &archive_path, &[("keep.txt", b"keep")]).await;

    let events = Arc::new(CollectorEventSink::new());
    let result = engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![src_root.join("new.txt")],
            archive_path.clone(), // dest is the archive root
            parent_id.clone(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await;
    assert!(
        result.is_ok(),
        "a non-interactive copy INTO a remote archive must start (plan against the pulled copy), got {result:?}"
    );

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The copied file landed in the re-read remote archive, next to the original.
    assert_eq!(
        read_remote_entry(parent.as_ref(), &archive_path, "keep.txt")
            .await
            .as_deref(),
        Some(b"keep".as_slice()),
        "the original entry survives the remote edit"
    );
    assert_eq!(
        read_remote_entry(parent.as_ref(), &archive_path, "new.txt")
            .await
            .as_deref(),
        Some(b"fresh".as_slice()),
        "the copied file must land in the remote archive"
    );
    assert_upload_reported_honestly(&events, parent.as_ref(), &archive_path).await;
}

/// A blanket policy never replaces one KIND of entry with another, in a zip as
/// on a filesystem: a source FILE landing on an archive DIRECTORY of the same
/// name is refused and counted as skipped, so the directory and everything under
/// it survive.
///
/// The hole was `conflicts.rs`'s `ConflictMode::Policy(c) => Ok(*c)`, which took
/// `is_file_to_folder` and ignored it, and the conditional variants asked their
/// size/mtime question of a directory node that has neither.
#[tokio::test]
async fn a_blanket_overwrite_never_replaces_an_archive_directory_with_a_file() {
    let engine = TestOperations::new();
    for policy in [
        ConflictResolution::Overwrite,
        ConflictResolution::OverwriteSmaller,
        ConflictResolution::OverwriteOlder,
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        // `d/notes` is a DIRECTORY in the archive, holding one file.
        write_multi_zip(&archive, &[("d/notes/precious.txt", b"precious user data")]);

        // The source has a FILE at the same inner path, bigger and newer than
        // anything a directory node could report.
        let src_root = tmp.path().join("src");
        std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
        std::fs::write(src_root.join("d/notes"), vec![b'x'; 10_000]).expect("write source file");

        let events = run_policy_copy_into(&engine, &archive, &src_root, "d", policy, false).await;
        wait_until_async(Duration::from_secs(5), "the write-complete event", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;

        assert_eq!(
            read_entry(&archive, "d/notes/precious.txt").as_deref(),
            Some(b"precious user data".as_slice()),
            "{policy:?} must not delete the archive directory it compared against a file"
        );
        assert_eq!(
            read_entry(&archive, "d/notes"),
            None,
            "{policy:?} must not land the incoming file over the directory's name"
        );
    }
}

#[tokio::test]
async fn a_named_copy_into_zip_uses_the_requested_leaf_and_preserves_existing_entries() {
    let engine = TestOperations::new();
    use cmdr_local::LocalPosixVolume;
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("target.zip");
    {
        let mut zip = ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("folder/renamed.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"old bytes").unwrap();
        zip.finish().unwrap();
    }
    std::fs::write(tmp.path().join("original.txt"), b"new bytes").unwrap();
    for policy in [ConflictResolution::Skip, ConflictResolution::Overwrite] {
        let source: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "src",
            tmp.path().to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        engine
            .route_archive_copy_into_with_provenance(
                events.clone(),
                source,
                vec![crate::testing::app_path_of(Path::new("original.txt"))],
                crate::testing::app_path_of(&archive.join("folder")),
                unique_lane_id(),
                policy,
                0,
                false,
                None,
                None,
                super::super::journal::ArchiveProvenance::edit(cmdr_operation_log::types::Initiator::User),
                crate::types::TransferLeaves::single("renamed.txt"),
                false,
            )
            .await
            .unwrap();
        wait_until_async(Duration::from_secs(5), "named ZIP copy completion", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;
        let expected = if policy == ConflictResolution::Skip {
            b"old bytes"
        } else {
            b"new bytes"
        };
        assert_eq!(
            read_entry(&archive, "folder/renamed.txt").as_deref(),
            Some(expected.as_slice())
        );
        assert_eq!(read_entry(&archive, "folder/original.txt"), None);
        assert_eq!(std::fs::read(tmp.path().join("original.txt")).unwrap(), b"new bytes");
    }
}

#[tokio::test]
async fn a_named_move_into_zip_deletes_only_the_source_that_landed() {
    let engine = TestOperations::new();
    use cmdr_local::LocalPosixVolume;
    for policy in [ConflictResolution::Skip, ConflictResolution::Overwrite] {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("target.zip");
        {
            let mut zip = ZipWriter::new(std::fs::File::create(&archive).unwrap());
            zip.start_file("renamed.txt", SimpleFileOptions::default()).unwrap();
            zip.write_all(b"old bytes").unwrap();
            zip.finish().unwrap();
        }
        let original = tmp.path().join("original.txt");
        std::fs::write(&original, b"new bytes").unwrap();
        let source: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "src",
            tmp.path().to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        engine
            .route_archive_copy_into_with_provenance(
                events.clone(),
                source,
                vec![crate::testing::app_path_of(&original)],
                crate::testing::app_path_of(&archive),
                unique_lane_id(),
                policy,
                0,
                true,
                None,
                None,
                super::super::journal::ArchiveProvenance::edit(cmdr_operation_log::types::Initiator::User),
                crate::types::TransferLeaves::single("renamed.txt"),
                false,
            )
            .await
            .unwrap();
        wait_until_async(Duration::from_secs(5), "named ZIP move completion", || {
            !events.complete.lock_ignore_poison().is_empty()
        })
        .await;
        let skipped = policy == ConflictResolution::Skip;
        let expected = if skipped { b"old bytes" } else { b"new bytes" };
        assert_eq!(
            read_entry(&archive, "renamed.txt").as_deref(),
            Some(expected.as_slice())
        );
        assert_eq!(read_entry(&archive, "original.txt"), None);
        assert_eq!(original.exists(), skipped);
    }
}

/// The history says what a zip edit is from its first moment, not only once it ends (#2263).
#[tokio::test]
async fn a_running_copy_into_a_zip_is_journaled_as_an_edit() {
    use cmdr_operation_log::store::{open_read_connection, read_operation};
    use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, Initiator};

    let log = TestOperationLog::new("a_running_copy_into_a_zip_is_journaled_as_an_edit");
    let engine = TestOperations::journaling_into(&log);
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("target.zip");
    write_simple_zip(&archive, "old.txt", b"old");
    std::fs::write(tmp.path().join("new.txt"), b"new bytes").expect("write source");
    let source: Arc<dyn Volume> = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "src",
        tmp.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = PhaseGateSink::new(WriteOperationPhase::Copying);
    let start = engine
        .route_archive_copy_into_with_provenance(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source,
            vec![crate::testing::app_path_of(&tmp.path().join("new.txt"))],
            crate::testing::app_path_of(&archive),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
            super::super::journal::ArchiveProvenance::edit(Initiator::User),
            crate::types::TransferLeaves::default(),
            false,
        )
        .await
        .expect("start the copy");
    wait_until_async(Duration::from_secs(5), "the edit to be under way", || events.entered()).await;

    log.writer().flush_blocking().expect("flush the journal");
    let conn = open_read_connection(log.db()).expect("read conn");
    let running = read_operation(&conn, &start.operation_id).expect("read").expect("row");
    events.release();

    assert_eq!(
        (running.execution_status, running.archive_subkind),
        (ExecutionStatus::Running, Some(ArchiveSubkind::Edit))
    );
}

// ---- AppleDouble sidecars (macOS) -------------------------------------------

/// A copy INTO a zip carries a tagged file's and a tagged folder's xattrs as
/// `__MACOSX` sidecars, the shape Finder's Compress writes, and adds none for a
/// plain file. A source named `__MACOSX` can't land as an item (the folder is
/// where sidecars live, hidden from every listing), so it's skipped and counted.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn copy_into_carries_tags_as_sidecars_and_skips_a_macosx_source() {
    use cmdr_fs::testing::metadata_fixture::TAGS_XATTR;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_simple_zip(&archive, "keep.txt", b"k");
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("tagged-dir")).expect("mkdir");
    std::fs::write(src_root.join("tagged-dir/tagged.txt"), b"t").expect("write");
    std::fs::write(src_root.join("tagged-dir/plain.txt"), b"p").expect("write");
    for tagged in ["tagged-dir", "tagged-dir/tagged.txt"] {
        xattr::set(src_root.join(tagged), TAGS_XATTR, b"bplist00 tags").expect("tag");
    }
    std::fs::create_dir_all(src_root.join("__MACOSX")).expect("mkdir");
    std::fs::write(src_root.join("__MACOSX/._x"), b"x").expect("write");

    let events = run_policy_copy_into(
        &engine,
        &archive,
        &src_root,
        "tagged-dir",
        ConflictResolution::Skip,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        read_entry(&archive, "__MACOSX/._tagged-dir").is_some(),
        "the folder's sidecar"
    );
    assert!(
        read_entry(&archive, "__MACOSX/tagged-dir/._tagged.txt").is_some(),
        "the file's sidecar"
    );
    assert!(
        read_entry(&archive, "__MACOSX/tagged-dir/._plain.txt").is_none(),
        "a plain file has none"
    );

    let events = run_policy_copy_into(
        &engine,
        &archive,
        &src_root,
        "__MACOSX",
        ConflictResolution::Skip,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        read_entry(&archive, "__MACOSX/._x").is_none(),
        "nothing lands in the sidecar folder"
    );
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1);
}

/// A copy into a DOCUMENT container (#1736: they're editable) lands like a copy into
/// any zip, and an Overwrite of an EPUB's `mimetype` puts the new one back FIRST and
/// stored, where every EPUB reader looks for it.
#[tokio::test]
async fn copy_into_an_epub_overwrites_its_mimetype_in_first_place() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("book.epub");
    {
        let file = std::fs::File::create(&archive).expect("create epub");
        let mut writer = ZipWriter::new(file);
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file("mimetype", stored).expect("start");
        writer.write_all(b"application/epub+zip").expect("write");
        writer
            .start_file("OEBPS/ch1.xhtml", SimpleFileOptions::default())
            .expect("start");
        writer.write_all(b"<html/>").expect("write");
        writer.finish().expect("finish");
    }
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir");
    std::fs::write(src_root.join("mimetype"), b"application/epub+zip").expect("write");

    let events = run_policy_copy_into(
        &engine,
        &archive,
        &src_root,
        "mimetype",
        ConflictResolution::Overwrite,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "the edit landed");

    let mut epub = ZipArchive::new(std::fs::File::open(&archive).expect("open")).expect("parses");
    assert_eq!(epub.len(), 2);
    let first = epub.by_index(0).expect("entry 0");
    assert_eq!(first.name().expect("a name"), "mimetype");
    assert_eq!(first.compression(), zip::CompressionMethod::Stored);
    drop(first);
    assert_eq!(
        read_entry(&archive, "mimetype").as_deref(),
        Some(b"application/epub+zip".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "OEBPS/ch1.xhtml").as_deref(),
        Some(b"<html/>".as_slice())
    );
}

/// A tagged source copied into a DOCUMENT container brings no `__MACOSX` sidecar:
/// the host marks the edit a document's (`is_document_container`), and a sidecar
/// folder would be a stray part to Word, an EPUB reader, or the JVM.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn copy_into_a_document_carries_no_sidecars() {
    use cmdr_fs::testing::metadata_fixture::TAGS_XATTR;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("report.docx");
    write_simple_zip(&archive, "[Content_Types].xml", b"<Types/>");
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(src_root.join("tagged-dir")).expect("mkdir");
    std::fs::write(src_root.join("tagged-dir/tagged.txt"), b"t").expect("write");
    for tagged in ["tagged-dir", "tagged-dir/tagged.txt"] {
        xattr::set(src_root.join(tagged), TAGS_XATTR, b"bplist00 tags").expect("tag");
    }

    let events = run_policy_copy_into(
        &engine,
        &archive,
        &src_root,
        "tagged-dir",
        ConflictResolution::Skip,
        false,
    )
    .await;
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        read_entry(&archive, "tagged-dir/tagged.txt").as_deref(),
        Some(b"t".as_slice())
    );
    let archive = ZipArchive::new(std::fs::File::open(&archive).expect("open")).expect("parses");
    assert!(
        archive
            .file_names()
            .all(|name| !name.expect("a name").starts_with("__MACOSX")),
        "no sidecar in a document"
    );
}
