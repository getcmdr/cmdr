//! A tag rename on the real disk: the reach, the other tags kept, a merge, the skips, and the
//! undo putting back every file's exact bytes. macOS: Finder's xattr name has no `user.`
//! prefix, which Linux requires.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::{FINDER_TAGS_XATTR, TagRename, decode, encode};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::{TagRenameConfig, TagRenameReach};
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

fn seed(path: &Path, tags: &[TagRef]) {
    std::fs::write(path, b"x").expect("a file");
    xattr::set(path, FINDER_TAGS_XATTR, &encode(tags).unwrap()).expect("a tag");
}

fn tags_on(path: &Path) -> Vec<TagRef> {
    xattr::get(path, FINDER_TAGS_XATTR)
        .expect("readable")
        .map(|bytes| decode(&bytes))
        .unwrap_or_default()
}

struct Local {
    engine: TestOperations,
    log: TestOperationLog,
    tmp: TestDir,
}

impl Local {
    fn new(name: &str) -> Self {
        let log = TestOperationLog::opened(name);
        let engine = TestOperations::journaling_into(&log);
        engine
            .volumes()
            .register("root", crate::host::testing::scratch_disk_root());
        Self {
            engine,
            log,
            tmp: TestDir::new(name),
        }
    }

    async fn run(&self, rename: TagRename, reach: TagRenameReach) -> (OperationId, Arc<CollectorEventSink>) {
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .start_tag_rename(
                Arc::clone(&events) as _,
                "root".to_string(),
                TagRenameConfig {
                    rename,
                    reach,
                    progress_interval_ms: 0,
                },
                Initiator::User,
            )
            .await
            .expect("the rename starts");
        wait_until_async(std::time::Duration::from_secs(10), "the rename to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert!(events.errors.lock_ignore_poison().is_empty(), "{:?}", events.errors);
        (OperationId::from_wire(&started.operation_id), events)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_and_everything_inside_renames_and_the_undo_puts_every_byte_back() {
    let local = Local::new("tag_rename_tree");
    let tree = local.tmp.join("tree");
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    let a = tree.join("a.txt");
    let b = tree.join("sub/b.txt");
    let untouched = tree.join("sub/c.txt");
    let bad = tree.join("bad.txt");
    seed(&a, &[tag("Red", 6), tag("Projct Alpha", 0)]);
    seed(&b, &[tag("projct alpha", 3)]);
    seed(&untouched, &[tag("Blue", 4)]);
    std::fs::write(&bad, b"x").unwrap();
    xattr::set(&bad, FINDER_TAGS_XATTR, b"garbage").unwrap();
    let before: Vec<_> = [&a, &b, &untouched]
        .iter()
        .map(|p| xattr::get(p, FINDER_TAGS_XATTR).unwrap())
        .collect();

    let rename = TagRename::new("Projct Alpha", "Project Alpha", None).unwrap();
    let (id, events) = local
        .run(rename, TagRenameReach::FolderAndInside(app_path_of(&tree)))
        .await;

    assert_eq!(
        tags_on(&a),
        vec![tag("Red", 6), tag("Project Alpha", 0)],
        "place and other tags kept"
    );
    assert_eq!(
        tags_on(&b),
        vec![tag("Project Alpha", 3)],
        "each file keeps its own color"
    );
    assert_eq!(tags_on(&untouched), vec![tag("Blue", 4)]);
    assert_eq!(
        xattr::get(&bad, FINDER_TAGS_XATTR).unwrap().as_deref(),
        Some(&b"garbage"[..]),
        "an undecodable value is never written"
    );
    let counts: Vec<_> = events
        .complete
        .lock_ignore_poison()
        .iter()
        .map(|done| (done.files_processed, done.files_skipped))
        .collect();
    assert_eq!(
        counts,
        vec![(3, 1)],
        "the undecodable one is a counted skip: it may carry the tag"
    );

    local.log.writer().flush_blocking().expect("the journal flushes");
    let conn = open_read_connection(local.log.db()).expect("read conn");
    let row = read_operation(&conn, id.as_str()).expect("read").expect("a row");
    assert_eq!((row.item_count, row.items_done), (2, 2), "the ones that carried it");
    let undo = local
        .engine
        .undo_operations(&[id], Initiator::User, Arc::new(CollectorEventSink::new()) as _)
        .await;
    assert_eq!((undo.restored, undo.skipped), (2, 0), "{undo:?}");
    let after: Vec<_> = [&a, &b, &untouched]
        .iter()
        .map(|p| xattr::get(p, FINDER_TAGS_XATTR).unwrap())
        .collect();
    assert_eq!(after, before, "exact bytes back");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn this_folder_leaves_what_is_inside_its_folders_alone() {
    let local = Local::new("tag_rename_folder");
    let folder = local.tmp.join("folder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let top = folder.join("top.txt");
    let inside = folder.join("sub/inside.txt");
    seed(&top, &[tag("Work", 0)]);
    seed(&inside, &[tag("Work", 0)]);

    let rename = TagRename::new("work", "Job", None).unwrap();
    local.run(rename, TagRenameReach::Folder(app_path_of(&folder))).await;

    assert_eq!(tags_on(&top), vec![tag("Job", 0)]);
    assert_eq!(
        tags_on(&inside),
        vec![tag("Work", 0)],
        "outside the reach keeps the old name"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_count_says_how_many_carry_each_name_and_writes_nothing() {
    let local = Local::new("tag_rename_count");
    let tree = local.tmp.join("tree");
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    seed(&tree.join("a.txt"), &[tag("Projct Alpha", 0)]);
    seed(
        &tree.join("sub/b.txt"),
        &[tag("projct alpha", 0), tag("Project Alpha", 5)],
    );
    seed(&tree.join("sub/c.txt"), &[tag("project alpha", 5)]);
    let before = xattr::get(tree.join("a.txt"), FINDER_TAGS_XATTR).unwrap();
    let rename = TagRename::new("Projct Alpha", "Project Alpha", Some(0)).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();

    let count = local
        .engine
        .tag_rename_count(
            "root",
            &rename,
            &TagRenameReach::FolderAndInside(app_path_of(&tree)),
            &cancel,
        )
        .await
        .expect("counted");
    assert_eq!((count.carrying, count.carrying_target), (2, 2));
    assert_eq!(count.target_color, Some(5), "the target's color as the files carry it");
    assert_eq!(xattr::get(tree.join("a.txt"), FINDER_TAGS_XATTR).unwrap(), before);

    cancel.cancel();
    let stopped = local
        .engine
        .tag_rename_count(
            "root",
            &rename,
            &TagRenameReach::FolderAndInside(app_path_of(&tree)),
            &cancel,
        )
        .await;
    assert_eq!(stopped, None, "a cancelled count answers nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_gives_the_targets_color_and_never_doubles_the_name() {
    let local = Local::new("tag_rename_merge");
    let only_old = local.tmp.join("only-old.txt");
    let both = local.tmp.join("both.txt");
    let gone = local.tmp.join("no-tag.txt");
    seed(&only_old, &[tag("Projct Alpha", 4)]);
    seed(&both, &[tag("Projct Alpha", 4), tag("Project Alpha", 2)]);
    seed(&gone, &[tag("Red", 6)]);

    let rename = TagRename::new("Projct Alpha", "Project Alpha", Some(0)).unwrap();
    let items = vec![app_path_of(&only_old), app_path_of(&both), app_path_of(&gone)];
    let (_, events) = local.run(rename, TagRenameReach::Items(items)).await;

    assert_eq!(tags_on(&only_old), vec![tag("Project Alpha", 0)]);
    assert_eq!(tags_on(&both), vec![tag("Project Alpha", 2)]);
    assert_eq!(
        tags_on(&gone),
        vec![tag("Red", 6)],
        "a hit without the tag is left alone"
    );
    assert_eq!(events.complete.lock_ignore_poison()[0].files_processed, 2);
}
