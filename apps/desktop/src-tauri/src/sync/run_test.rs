//! End to end on real volumes: walk, classify, plan, review, start, and the write
//! engine's run, then the files as they landed.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::Volume as _;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_sync::model::{PlanAction, SyncMode};

use super::error::SyncError;
use super::session::{StartConsent, SyncSessions};
use super::test_support::{Disk, generation, opened, options, store};
use super::wire::SyncStartedAnswer;
use crate::ignore_poison::IgnorePoison;
use crate::settings::{NoTrashTarget, SyncSettings};
use crate::test_support::wait_until_async;

pub(super) async fn run(
    sessions: &SyncSessions,
    id: &str,
    settings: SyncSettings,
) -> (Result<SyncStartedAnswer, SyncError>, Arc<CollectorEventSink>) {
    // The review step, as the frontend shows it with these settings first: a start
    // holds the run to the review the person saw.
    sessions.review(id, settings).await.expect("a review");
    let events = Arc::new(CollectorEventSink::new());
    let started = sessions
        .start(
            id,
            settings,
            crate::operations_host::app_engine(),
            Arc::clone(&events) as Arc<dyn cmdr_operations::OperationEventSink>,
            100,
            StartConsent::default(),
        )
        .await;
    if started.is_ok() {
        wait_until_async(Duration::from_secs(20), "the run to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }
    (started, events)
}

/// left: /L/{docs/a.txt newer, docs/new.txt, photos/{p1,p2}}; right: /R/{docs/a.txt older, stale.txt, old/{x}}
async fn mirror_pair(tag: &str) -> (Disk, Disk) {
    let (left, right) = (Disk::new(&format!("{tag}-left")), Disk::new(&format!("{tag}-right")));
    left.file("/L/docs/a.txt", b"fresh", 2_000).await;
    left.file("/L/docs/new.txt", b"new", 100).await;
    left.file("/L/photos/p1", b"one", 100).await;
    left.file("/L/photos/p2", b"two", 100).await;
    left.file("/L/keep.txt", b"k", 100).await;
    right.file("/R/docs/a.txt", b"stale", 1_000).await;
    right.file("/R/keep.txt", b"k", 100).await;
    right.file("/R/stale.txt", b"s", 100).await;
    right.file("/R/old/x", b"x", 100).await;
    (left, right)
}

/// Lets the mirror past the 50 % limit: four of eight right entries go.
pub(super) fn roomy() -> SyncSettings {
    SyncSettings {
        max_removal_percent: 100,
        ..SyncSettings::default()
    }
}

#[tokio::test]
async fn a_mirror_makes_the_right_a_copy_of_the_left() {
    let (left, right) = mirror_pair("mirror").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");

    let (started, events) = run(&sessions, &id, roomy()).await;
    let started = started.expect("the run starts");
    assert_eq!(started.changed_since_comparison, 0);
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );

    assert_eq!(right.read("/R/docs/a.txt").await.as_deref(), Some(&b"fresh"[..]));
    assert_eq!(right.read("/R/docs/new.txt").await.as_deref(), Some(&b"new"[..]));
    assert_eq!(right.read("/R/photos/p2").await.as_deref(), Some(&b"two"[..]));
    assert!(!right.has("/R/stale.txt").await);
    assert!(!right.has("/R/old").await);
    assert_eq!(
        left.read("/L/docs/a.txt").await.as_deref(),
        Some(&b"fresh"[..]),
        "the left is untouched"
    );
}

#[tokio::test]
async fn kept_deletes_move_into_the_dated_folder() {
    let (left, right) = mirror_pair("aside").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    let keep = SyncSettings {
        no_trash_target: NoTrashTarget::KeepInDatedFolder,
        ..roomy()
    };
    let (started, _) = run(&sessions, &id, keep).await;
    started.expect("the run starts");

    assert!(!right.has("/R/stale.txt").await);
    let deleted = right
        .volume
        .list_directory_with_cancel(&super::test_support::app("/R/.cmdr-sync/deleted"), None, None)
        .await
        .expect("the set-aside folder");
    assert_eq!(deleted.len(), 1, "one dated folder per run");
    let dated = deleted[0].name.wire();
    assert_eq!(
        right
            .read(&format!("/R/.cmdr-sync/deleted/{dated}/stale.txt"))
            .await
            .as_deref(),
        Some(&b"s"[..])
    );
    assert!(right.has(&format!("/R/.cmdr-sync/deleted/{dated}/old/x")).await);
}

#[tokio::test]
async fn a_skipped_row_stays_as_it_was() {
    let (left, right) = mirror_pair("skip").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    let stale = sessions
        .rows(&id, 0, 50)
        .expect("rows")
        .rows
        .into_iter()
        .find(|r| r.name == "stale.txt")
        .expect("a row")
        .item_id;
    sessions
        .set_action(&id, generation(&sessions, &id), stale, Some(PlanAction::Skip))
        .expect("a skip");
    let (started, _) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert!(right.has("/R/stale.txt").await, "the person kept it");
    assert!(!right.has("/R/old").await);
}

#[tokio::test]
async fn a_target_edited_after_the_comparison_is_skipped_not_overwritten() {
    let (left, right) = mirror_pair("target-edit").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    right
        .volume
        .replace_file_from_outside(&super::test_support::app("/R/docs/a.txt"), b"edited!".to_vec(), 3_000);

    let (started, _) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert_eq!(right.read("/R/docs/a.txt").await.as_deref(), Some(&b"edited!"[..]));
    assert_eq!(
        right.read("/R/docs/new.txt").await.as_deref(),
        Some(&b"new"[..]),
        "the rest ran"
    );
}

#[tokio::test]
async fn a_plan_with_nothing_to_do_doesn_t_start() {
    let (left, right) = (Disk::new("same-left"), Disk::new("same-right"));
    left.file("/L/a", b"a", 1).await;
    right.file("/R/a", b"a", 1).await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    let (started, _) = run(&sessions, &id, roomy()).await;
    assert!(matches!(started, Err(SyncError::NothingToDo)));
}

#[tokio::test]
async fn a_local_source_changed_since_the_comparison_is_left_out() {
    let dir = crate::test_support::TestDir::new("sync-run-local");
    std::fs::create_dir_all(dir.join("L")).expect("a folder");
    std::fs::write(dir.join("L/a.txt"), b"reviewed").expect("a file");
    std::fs::write(dir.join("L/b.txt"), b"b").expect("a file");
    let local_id = format!("sync-test-local-{}", uuid::Uuid::new_v4());
    let local = cmdr_local::LocalVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
    crate::volume_registry::get_volume_manager().register(&test_volume_id(&local_id), Arc::new(local));
    let right = Disk::new("local-right");
    right.dir("/R").await;

    let sessions = store();
    let left_root = crate::test_support::native_app_path(dir.join("L"));
    let left_at = cmdr_sync::presets::SyncLocation {
        volume_id: test_volume_id(&local_id.clone()),
        path: left_root.wire().into_owned(),
    };
    let (id, ready) = opened(&sessions, left_at, right.at("/R"), SyncMode::UpdateRight, options()).await;
    ready.expect("ready");
    std::fs::write(dir.join("L/a.txt"), b"edited since").expect("an edit");

    let (started, _) = run(&sessions, &id, roomy()).await;
    let started = started.expect("the run starts");
    assert_eq!(started.changed_since_comparison, 1);
    assert_eq!(right.read("/R/b.txt").await.as_deref(), Some(&b"b"[..]));
    assert!(!right.has("/R/a.txt").await, "a source nobody reviewed isn't copied");
    crate::volume_registry::get_volume_manager().unregister(&local_id);
}

/// The row at `name` (the first one with that name).
fn row(sessions: &SyncSessions, id: &str, name: &str) -> u32 {
    sessions
        .rows(id, 0, 100)
        .expect("rows")
        .rows
        .into_iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no row named {name}"))
        .item_id
}

#[tokio::test]
async fn a_mirror_keeps_a_folder_holding_hidden_entries_the_comparison_left_out() {
    let (left, right) = (Disk::new("hidden-left"), Disk::new("hidden-right"));
    left.file("/L/keep.txt", b"k", 100).await;
    right.file("/R/keep.txt", b"k", 100).await;
    right.file("/R/proj/.env", b"SECRET=1", 100).await;
    right.file("/R/proj/.git/HEAD", b"ref", 100).await;
    right.file("/R/mixed/seen.txt", b"seen", 100).await;
    right.file("/R/mixed/.env", b"KEEP=1", 100).await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");

    let (started, events) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert!(events.errors.lock_ignore_poison().is_empty());

    assert_eq!(right.read("/R/proj/.env").await.as_deref(), Some(&b"SECRET=1"[..]));
    assert_eq!(right.read("/R/proj/.git/HEAD").await.as_deref(), Some(&b"ref"[..]));
    assert!(!right.has("/R/mixed/seen.txt").await, "the reviewed file goes");
    assert_eq!(
        right.read("/R/mixed/.env").await.as_deref(),
        Some(&b"KEEP=1"[..]),
        "what nobody saw stays, and keeps its folder"
    );
}

/// left: /L/d/{a, b} (a folder); right: /R/d (a file).
async fn folder_over_file(tag: &str) -> (Disk, Disk) {
    let (left, right) = (Disk::new(&format!("{tag}-left")), Disk::new(&format!("{tag}-right")));
    left.file("/L/d/a", b"a", 100).await;
    left.file("/L/d/b", b"b", 100).await;
    right.file("/R/d", b"the old file", 100).await;
    (left, right)
}

#[tokio::test]
async fn a_folder_replacing_a_file_lands_its_rows_after_the_file_goes() {
    let (left, right) = folder_over_file("unit").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    // A kept child makes the folder copy row by row.
    sessions
        .set_action(
            &id,
            generation(&sessions, &id),
            row(&sessions, &id, "b"),
            Some(PlanAction::Skip),
        )
        .expect("a skip");

    let (started, events) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(right.read("/R/d/a").await.as_deref(), Some(&b"a"[..]));
    assert!(!right.has("/R/d/b").await);
}

#[tokio::test]
async fn deleting_the_file_side_of_a_conflict_still_lands_the_copies_beneath_it() {
    let (left, right) = folder_over_file("file-side").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    sessions
        .set_action(
            &id,
            generation(&sessions, &id),
            row(&sessions, &id, "d"),
            Some(PlanAction::DeleteRight),
        )
        .expect("a delete of the right file");

    let (started, events) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(right.read("/R/d/a").await.as_deref(), Some(&b"a"[..]));
    assert_eq!(right.read("/R/d/b").await.as_deref(), Some(&b"b"[..]));
}

#[tokio::test]
async fn a_replaced_file_changed_since_the_review_holds_its_copies_back() {
    let (left, right) = folder_over_file("held").await;
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        left.at("/L"),
        right.at("/R"),
        SyncMode::MirrorRight,
        options(),
    )
    .await;
    ready.expect("ready");
    sessions
        .set_action(
            &id,
            generation(&sessions, &id),
            row(&sessions, &id, "b"),
            Some(PlanAction::Skip),
        )
        .expect("a skip");
    sessions.review(&id, roomy()).await.expect("the review");
    right
        .volume
        .replace_file_from_outside(&super::test_support::app("/R/d"), b"edited since".to_vec(), 3_000);

    let (started, events) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(right.read("/R/d").await.as_deref(), Some(&b"edited since"[..]));
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete[0].files_skipped, 2, "the file and the copy that waited on it");
}

/// A share and a server spell a rare-character name each their own way (#1244), and a mirror
/// between them, either way round, lands it once and then has nothing left to do: the second
/// comparison pairs the two spellings, ❌ never one to copy and one to delete.
#[tokio::test]
async fn a_mirror_across_alphabets_settles_after_one_run_in_both_directions() {
    use cmdr_fs::app_path::{AppNameBuf, Namer};
    use cmdr_fs::volume::{BackendKind, InMemoryVolume};
    use cmdr_sync::model::{CompareBy, CompareOptions};
    let disk = |tag: &str, kind| {
        let volume = InMemoryVolume::new(tag)
            .with_held_folders_only()
            .with_backend_kind(kind)
            .with_own_alphabet_only();
        Disk::of(tag, volume)
    };
    for from in [BackendKind::Smb, BackendKind::Sftp] {
        let to = match from.namer() {
            Namer::Units => BackendKind::Sftp,
            Namer::Bytes => BackendKind::Smb,
        };
        let (source, target) = (disk("from", from), disk("to", to));
        let at = |names: &[&str], kind: BackendKind| {
            names.iter().fold("/S".to_string(), |path, text| {
                let name = AppNameBuf::from_native_text(text, kind.namer()).expect("a plain name");
                format!("{path}/{}", name.wire())
            })
        };
        let (folder, new_folder) = ("held\u{10FEFF}", "new\u{10E800}");
        let kept: [(&[&str], &[u8]); 3] = [
            (&[folder, "same\u{10FE80}.txt"], b"same"),
            (&[folder, "newer\u{10EFFF}.txt"], b"the source's"),
            (&[new_folder, new_folder, "a\u{10FEC3}\u{10FEA9}.txt"], b"new"),
        ];
        for (names, bytes) in kept {
            source.file(&at(names, from), bytes, 100).await;
        }
        target.file(&at(kept[0].0, to), kept[0].1, 100).await;
        target.file(&at(kept[1].0, to), b"older", 100).await;
        let stale = at(&[folder, "stale\u{10FEFF}.txt"], to);
        target.file(&stale, b"s", 100).await;
        let by_size = CompareOptions {
            by: CompareBy::SizeOnly,
            ..options()
        };
        let sessions = store();

        for run_number in [1, 2] {
            let what = format!("off {from:?}, run {run_number}");
            let (left, right) = (source.at("/S"), target.at("/S"));
            let (id, ready) = opened(&sessions, left, right, SyncMode::MirrorRight, by_size.clone()).await;
            ready.expect("ready");
            let (started, events) = run(&sessions, &id, roomy()).await;
            assert!(events.errors.lock_ignore_poison().is_empty(), "{what}");
            if run_number == 1 {
                started.expect("the run starts");
            } else {
                assert!(matches!(started, Err(SyncError::NothingToDo)), "{what}: {started:?}");
            }
            for (names, bytes) in kept {
                assert_eq!(source.read(&at(names, from)).await.as_deref(), Some(bytes), "{what}");
                assert_eq!(target.read(&at(names, to)).await.as_deref(), Some(bytes), "{what}");
            }
            assert!(!target.has(&stale).await, "{what}");
            let held = super::test_support::app(&at(&[folder], to));
            let listed = target.volume.list_directory(&held, None).await.expect("lists");
            assert_eq!(listed.len(), 2, "{what}");
        }
    }
}
