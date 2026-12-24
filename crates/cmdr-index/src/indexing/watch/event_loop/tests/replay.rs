//! The cold-start replay's own exits: whatever way it ends, it leaves the writer
//! committing.

use crate::indexing::paths::app_text::native_text;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;
use std::sync::Arc;

use super::*;
use crate::RescanReason;
use crate::indexing::hold::VolumeWork;
use crate::indexing::lifecycle::cover;
use crate::indexing::store::ROOT_ID;
use crate::indexing::watch::event_loop::ReplayChunks;
use crate::indexing::watch::event_loop::replay_cost::ReplayBudget;
use crate::indexing::writer::{IndexWriter, WriteMessage};

const SINCE: u64 = 4_000_000_000;

/// The incident (2026-11-03): a replay that ran over its budget returned before its
/// `CommitTransaction`, so the writer stayed inside its `BEGIN IMMEDIATE` for the
/// rest of the process. The fallback rescan and the live loop then wrote into a
/// transaction no reader could see: about 1,000 "root still not in DB after upsert"
/// warnings a minute, sizes and search frozen for days, and a stored replay position
/// that never advanced, so every launch replayed the same span and leaked again.
#[tokio::test(flavor = "multi_thread")]
async fn a_replay_that_falls_back_over_budget_leaves_the_writer_committing() {
    let volume_id = test_volume_id("replay-over-budget");
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("replay.db");
    IndexStore::open(&db_path).expect("open store");
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let (watcher, watched) = tokio::sync::mpsc::unbounded_channel();
    let (fallback_tx, fallback_rx) = tokio::sync::oneshot::channel();
    let work = VolumeWork::for_test(&volume_id);

    let replay = crate::indexing::host::runtime::spawn(run_replay_event_loop(
        watched,
        writer.clone(),
        crate::NoopEventSink::shared(),
        ReplayConfig {
            volume_id: test_volume_id(volume_id.as_str()),
            space: IndexPathSpace::root(),
            since_event_id: SINCE,
            estimated_total: None,
            heal_after_replay: false,
            work: work.clone(),
            ground: cover::Claim::take(&volume_id, vec!["/".to_string()], cover::Holder::Rewriting),
            // Nothing to spend: the first delivered event already costs more.
            budget: ReplayBudget::with_limit(0),
            pace: None,
            chunks: ReplayChunks::SHIPPING,
        },
        fallback_tx,
        None,
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
    ));
    let created = dir.path().join("created.txt");
    watcher
        .send(make_event(
            &native_text(&created),
            SINCE + 1,
            watcher::FsEventFlags {
                item_created: true,
                item_is_file: true,
                ..Default::default()
            },
        ))
        .expect("send");
    replay
        .await
        .expect("the replay task ends")
        .expect("an over-budget replay is an ordinary exit");
    assert_eq!(
        fallback_rx.await.expect("the replay asks for a fallback"),
        RescanReason::ReplayOverflow
    );

    // What the fallback rescan does next: write a row and flush.
    writer
        .send(WriteMessage::UpsertEntryV2 {
            parent_id: ROOT_ID,
            name: "written-after-the-fallback".into(),
            is_directory: true,
            is_symlink: false,
            logical_size: None,
            physical_size: None,
            modified_at: None,
            inode: None,
            nlink: None,
            tags: Vec::new(),
        })
        .expect("send upsert");
    writer.flush().await.expect("flush");

    let reader = IndexStore::open_read_connection(&db_path).expect("read connection");
    assert!(
        store::resolve_path(&reader, "/written-after-the-fallback")
            .expect("readable")
            .is_some(),
        "a row written after the fallback must be visible to readers, so no transaction is left open"
    );

    drop(watcher);
    writer.shutdown();
    drop(work);
}

/// Index two files on a folder-rooted volume, then hand a replay batch a removal for
/// one of them, with the volume renamed away first or the file really removed.
fn replay_a_removal(volume_id: &VolumeId, rename_the_root: bool) -> Vec<String> {
    use super::super::replay::flush_replay_batch;
    use crate::indexing::reconcile::reconciler::reconcile_subtree;

    let parent = tempfile::Builder::new()
        .prefix("cmdr_test_")
        .tempdir_in(std::env::current_dir().expect("cwd"))
        .expect("tempdir in cwd");
    let old_root = parent.path().join("Old");
    std::fs::create_dir(&old_root).expect("create the volume root");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(old_root.join(name), name).expect("write a file on the volume");
    }
    let db_dir = tempfile::tempdir().expect("temp dir");
    let db_path = db_dir.path().join("replay.db");
    IndexStore::open(&db_path).expect("open store");
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let conn = IndexStore::open_read_connection(&db_path).expect("read connection");
    let space = IndexPathSpace::mount_rooted(native_text(&old_root).into_owned());
    let work = VolumeWork::for_test(volume_id);
    reconcile_subtree(&old_root, &space, &conn, &writer, &work, None).expect("index the volume");
    writer.flush_blocking().expect("flush the first pass");

    if rename_the_root {
        std::fs::rename(&old_root, parent.path().join("New")).expect("rename the volume root");
    } else {
        std::fs::remove_file(old_root.join("one.txt")).expect("remove a file");
    }
    let path = native_text(&old_root.join("one.txt")).to_string();
    let event = make_event(
        &path,
        SINCE + 1,
        watcher::FsEventFlags {
            item_removed: true,
            item_is_file: true,
            ..Default::default()
        },
    );
    flush_replay_batch(
        &mut std::collections::HashMap::from([(path, event)]),
        &space,
        &conn,
        &writer,
        &work,
        &mut std::collections::HashSet::new(),
        &mut false,
        &mut std::collections::HashSet::new(),
        None,
    );
    writer.flush_blocking().expect("flush the batch");
    let mut names: Vec<String> = IndexStore::list_children_on(ROOT_ID, &conn)
        .expect("list the root")
        .into_iter()
        .map(|row| row.name)
        .collect();
    names.sort();
    writer.shutdown();
    names
}

/// The replay's half of the same gate as the live loop's (#553): a volume renamed away
/// from its root keeps its rows, and a real removal still deletes one.
#[test]
fn a_replay_batch_deletes_only_on_a_volume_still_at_its_root() {
    assert_eq!(
        replay_a_removal(&test_volume_id("replay-renamed-root"), true),
        vec!["one.txt".to_string(), "two.txt".to_string()],
        "nothing stat'd at the old root says anything about the files"
    );
    assert_eq!(
        replay_a_removal(&test_volume_id("replay-still-rooted"), false),
        vec!["two.txt".to_string()],
        "a real removal is still a delete"
    );
}

/// A replay runs while a walk of the volume's last life still holds the ground: it walks
/// nothing, so it doesn't wait. What changed meanwhile arrives, and the old walk, whose
/// writer closed with its life, can't write beside it or take anything away.
#[tokio::test(flavor = "multi_thread")]
async fn a_replay_under_an_old_walk_catches_up_on_its_own() {
    use crate::indexing::reconcile::reconciler::reconcile_subtree;

    let volume_id = test_volume_id("replay-under-an-old-walk");
    let tree = tempfile::Builder::new()
        .prefix("cmdr_test_")
        .tempdir_in(std::env::current_dir().expect("cwd"))
        .expect("tempdir in cwd");
    std::fs::write(tree.path().join("kept.txt"), "x").expect("file");
    std::fs::write(tree.path().join("doomed.txt"), "x").expect("file");
    let db_dir = tempfile::tempdir().expect("temp dir");
    let db_path = db_dir.path().join("replay.db");
    IndexStore::open(&db_path).expect("open store");
    let root = native_text(tree.path()).into_owned();
    let space = IndexPathSpace::mount_rooted(root.clone());

    // The last life: it indexed the volume, its walk still holds the ground, and the stop
    // closed its writer.
    let old_writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let conn = IndexStore::open_read_connection(&db_path).expect("read connection");
    let work = VolumeWork::for_test(&volume_id);
    reconcile_subtree(tree.path(), &space, &conn, &old_writer, &work, None).expect("index the volume");
    let old_walk = cover::Claim::take(&volume_id, vec![root.clone()], cover::Holder::a_background_walk());
    old_writer.shutdown();

    std::fs::remove_file(tree.path().join("doomed.txt")).expect("delete");
    std::fs::write(tree.path().join("new.txt"), "x").expect("file");

    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let ground = cover::Claim::take(&volume_id, vec![root.clone()], cover::Holder::Rewriting);
    assert!(
        ground.mine().is_empty(),
        "precondition: the old walk still holds the ground"
    );
    let (watcher, watched) = tokio::sync::mpsc::unbounded_channel();
    let (fallback_tx, _fallback_rx) = tokio::sync::oneshot::channel();
    let replay = crate::indexing::host::runtime::spawn(run_replay_event_loop(
        watched,
        writer.clone(),
        crate::NoopEventSink::shared(),
        ReplayConfig {
            volume_id: test_volume_id(volume_id.as_str()),
            space,
            since_event_id: SINCE,
            estimated_total: None,
            heal_after_replay: false,
            work: work.clone(),
            ground,
            budget: ReplayBudget::with_limit(1_000),
            pace: None,
            chunks: ReplayChunks::SHIPPING,
        },
        fallback_tx,
        None,
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
    ));
    let event = |name: &str, id: u64, flags| make_event(&native_text(&tree.path().join(name)), id, flags);
    let file = watcher::FsEventFlags {
        item_is_file: true,
        ..Default::default()
    };
    for event in [
        event(
            "doomed.txt",
            SINCE + 1,
            watcher::FsEventFlags {
                item_removed: true,
                ..file.clone()
            },
        ),
        event(
            "new.txt",
            SINCE + 2,
            watcher::FsEventFlags {
                item_created: true,
                ..file
            },
        ),
        make_event(
            &root,
            SINCE + 3,
            watcher::FsEventFlags {
                history_done: true,
                ..Default::default()
            },
        ),
    ] {
        watcher.send(event).expect("send");
    }

    let names = || {
        let conn = IndexStore::open_read_connection(&db_path).expect("read connection");
        let mut names: Vec<String> = IndexStore::list_children_on(ROOT_ID, &conn)
            .expect("list the root")
            .into_iter()
            .map(|row| row.name)
            .collect();
        names.sort();
        names
    };
    let caught_up = vec!["kept.txt".to_string(), "new.txt".to_string()];
    cmdr_fs::testing::wait_until_async(Duration::from_secs(6), "the replay to catch up", || {
        names() == caught_up
    })
    .await;

    assert!(
        old_writer.send(WriteMessage::TruncateData).is_err(),
        "the old walk has no writer to write with"
    );
    drop(old_walk);
    writer.flush().await.expect("flush");
    assert_eq!(names(), caught_up, "and its ending takes nothing away");

    drop(watcher);
    let _ = replay.await;
    writer.shutdown();
}
