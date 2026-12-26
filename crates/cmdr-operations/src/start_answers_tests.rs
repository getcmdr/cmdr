//! An operation started with its answers (`types::StartAnswers`, an agent's)
//! end to end: no question reaches the sink, every skip is named with its
//! reason on `write-settled`, and a protected entry inside a copied folder stays
//! out. Each cell runs the public start an agent's tool calls, on the local
//! engine (two folders on this disk) and on the volume engine (two in-memory
//! volumes), and the same start without answers is the control: a person's
//! operation behaves exactly as before.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{Initiator, SkipReason};

use crate::event_sinks::CollectorEventSink;
use crate::host::{Grounds, OperationEventSink, ProtectedEntries};
use crate::testing::TestOperations;
use crate::types::{
    ClashAnswer, ConflictResolution, DestinationEntry, KnownSize, SkipCause, SkippedItems, StartAnswers,
    VolumeCopyConfig,
};

const WAIT: Duration = Duration::from_secs(10);

/// Protects any entry named `.ssh` or `secret.key`, wherever it sits.
struct ProtectsCredentials;

impl ProtectedEntries for ProtectsCredentials {
    fn sits_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds {
            private: path
                .file_name()
                .is_some_and(|name| matches!(&*name.wire(), ".ssh" | "secret.key")),
            ..Grounds::NONE
        }
    }
    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }
}

fn engine() -> TestOperations {
    let engine = TestOperations::with(|builder| builder.protected_entries(Arc::new(ProtectsCredentials)));
    engine.register_local_root();
    engine
}

fn answered(on_clash: ClashAnswer) -> VolumeCopyConfig {
    VolumeCopyConfig {
        // What a person's dialog would send: overridden by the answers.
        conflict_resolution: ConflictResolution::Stop,
        answers: Some(StartAnswers {
            on_clash,
            ..StartAnswers::skipping_clashes()
        }),
        ..VolumeCopyConfig::default()
    }
}

/// A person's config that skips clashes, so the control never parks.
fn unanswered() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    }
}

async fn settled(collector: &CollectorEventSink) -> Option<SkippedItems> {
    wait_until_async(WAIT, "the operation to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        collector.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        collector.errors.lock_ignore_poison()
    );
    collector.settled.lock_ignore_poison()[0].skipped.clone()
}

fn reasons(skipped: &SkippedItems) -> Vec<(String, SkipCause)> {
    skipped
        .items
        .iter()
        .map(|item| (item.path.clone(), item.reason))
        .collect()
}

// ============================================================================
// The local engine: two folders on this disk
// ============================================================================

/// `src/proj/` holds `a.txt`, `b.txt`, `.ssh/id`, and `notes/secret.key`;
/// `dest/proj/` already holds an `a.txt` of its own.
fn local_fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    let (src, dest) = (tempfile::tempdir().expect("src"), tempfile::tempdir().expect("dest"));
    let proj = src.path().join("proj");
    std::fs::create_dir_all(proj.join(".ssh")).expect("a credentials folder");
    std::fs::create_dir_all(proj.join("notes")).expect("a notes folder");
    std::fs::write(proj.join("a.txt"), b"mine").expect("a.txt");
    std::fs::write(proj.join("b.txt"), b"mine").expect("b.txt");
    std::fs::write(proj.join(".ssh/id"), b"private").expect("a key");
    std::fs::write(proj.join("notes/secret.key"), b"private").expect("a secret");
    std::fs::create_dir_all(dest.path().join("proj")).expect("dest proj");
    std::fs::write(dest.path().join("proj/a.txt"), b"theirs!").expect("their a.txt");
    (src, dest)
}

async fn local_copy(
    engine: &TestOperations,
    src: &Path,
    dest: &Path,
    config: VolumeCopyConfig,
) -> Arc<CollectorEventSink> {
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            "root".into(),
            vec![crate::testing::app_path_of(&src.join("proj"))],
            "root".into(),
            crate::testing::app_path_of(dest).into_string(),
            config,
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the copy starts");
    collector
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_copy_with_answers_asks_nobody_and_names_each_skip() {
    let engine = engine();
    let (src, dest) = local_fixture();

    let collector = local_copy(&engine, src.path(), dest.path(), answered(ClashAnswer::Skip)).await;
    let skipped = settled(&collector).await.expect("a copy carries its skip list");

    assert!(collector.conflicts.lock_ignore_poison().is_empty(), "nobody was asked");
    let proj = dest.path().join("proj");
    assert_eq!(
        std::fs::read(proj.join("a.txt")).expect("theirs"),
        b"theirs!",
        "theirs stays"
    );
    assert!(proj.join("b.txt").exists(), "the rest landed");
    assert!(!proj.join(".ssh").exists(), "❌ a protected folder never lands");
    assert!(!proj.join("notes/secret.key").exists(), "❌ nor a protected file");
    assert!(proj.join("notes").exists(), "its folder still does");
    let names = reasons(&skipped);
    let src_proj = src.path().join("proj");
    assert!(names.contains(&(
        crate::wire_paths::engine_text(&src_proj.join("a.txt")),
        SkipCause::Conflict {
            destination: DestinationEntry::File,
            destination_size: Some(KnownSize::Exact { bytes: 7 }),
        }
    )));
    assert!(names.contains(&(
        crate::wire_paths::engine_text(&src_proj.join(".ssh")),
        SkipCause::Protected
    )));
    assert!(names.contains(&(
        crate::wire_paths::engine_text(&src_proj.join("notes/secret.key")),
        SkipCause::Protected
    )));
    assert_eq!(skipped.total, 3, "{names:?}");
    let complete = collector.complete.lock_ignore_poison()[0].clone();
    let said: Vec<_> = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(said, [(SkipReason::Protected, 2)], "❌ never as already there");
    assert_eq!(complete.files_skipped, 3, "the clash and the two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_copy_that_keeps_both_lands_beside_the_clash_and_skips_nothing_but_the_protected() {
    let engine = engine();
    let (src, dest) = local_fixture();

    let collector = local_copy(&engine, src.path(), dest.path(), answered(ClashAnswer::KeepBoth)).await;
    let skipped = settled(&collector).await.expect("a copy carries its skip list");

    assert!(collector.conflicts.lock_ignore_poison().is_empty());
    let proj = dest.path().join("proj");
    assert_eq!(std::fs::read(proj.join("a.txt")).expect("theirs"), b"theirs!");
    assert_eq!(std::fs::read(proj.join("a (1).txt")).expect("mine beside it"), b"mine");
    assert!(
        reasons(&skipped)
            .iter()
            .all(|(_, reason)| *reason == SkipCause::Protected)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_local_copy_still_copies_what_an_agent_would_leave_out() {
    let engine = engine();
    let (src, dest) = local_fixture();

    let collector = local_copy(&engine, src.path(), dest.path(), unanswered()).await;
    settled(&collector).await;

    assert!(
        dest.path().join("proj/.ssh/id").exists(),
        "a person's copy is theirs to make"
    );
    assert!(dest.path().join("proj/notes/secret.key").exists());
}

// ============================================================================
// The volume engine: two in-memory volumes
// ============================================================================

fn path(text: &str) -> AppPathBuf {
    crate::testing::app_path_buf(text)
}

/// `mem` and `other`, each with the local fixture's shape under `/src` and
/// `/dest`.
async fn volume_fixture(engine: &TestOperations) -> (Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let (mem, other) = (
        Arc::new(InMemoryVolume::new("Mem")),
        Arc::new(InMemoryVolume::new("Other")),
    );
    for volume in [&mem, &other] {
        for folder in [
            "/src",
            "/src/proj",
            "/src/proj/.ssh",
            "/src/proj/notes",
            "/dest",
            "/dest/proj",
        ] {
            volume.create_directory(&path(folder)).await.expect("a folder");
        }
        for (file, bytes) in [
            ("/src/proj/a.txt", b"mine".as_slice()),
            ("/src/proj/b.txt", b"mine"),
            ("/src/proj/.ssh/id", b"private"),
            ("/src/proj/notes/secret.key", b"private"),
            ("/dest/proj/a.txt", b"theirs!"),
        ] {
            volume.create_file(&path(file), bytes).await.expect("a file");
        }
    }
    engine.volumes().register("mem", Arc::clone(&mem) as Arc<dyn Volume>);
    engine
        .volumes()
        .register("other", Arc::clone(&other) as Arc<dyn Volume>);
    (mem, other)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_copy_with_answers_asks_nobody_and_names_each_skip() {
    let engine = engine();
    let (_, other) = volume_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());

    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/dest".into(),
            answered(ClashAnswer::Skip),
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the copy starts");
    let skipped = settled(&collector).await.expect("a copy carries its skip list");

    assert!(collector.conflicts.lock_ignore_poison().is_empty(), "nobody was asked");
    assert!(other.exists(&path("/dest/proj/b.txt")).await, "the rest landed");
    assert!(
        !other.exists(&path("/dest/proj/.ssh")).await,
        "❌ a protected folder never lands"
    );
    assert!(
        !other.exists(&path("/dest/proj/notes/secret.key")).await,
        "❌ nor a protected file"
    );
    let names = reasons(&skipped);
    assert!(
        names.contains(&(
            "/src/proj/a.txt".to_string(),
            SkipCause::Conflict {
                destination: DestinationEntry::File,
                destination_size: Some(KnownSize::Exact { bytes: 7 }),
            }
        )),
        "{names:?}"
    );
    assert!(names.contains(&("/src/proj/.ssh".to_string(), SkipCause::Protected)));
    assert!(names.contains(&("/src/proj/notes/secret.key".to_string(), SkipCause::Protected)));
    let complete = collector.complete.lock_ignore_poison()[0].clone();
    let said: Vec<_> = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(said, [(SkipReason::Protected, 2)], "❌ never as already there");
    assert_eq!(skipped.total, 3, "{names:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_move_with_answers_asks_nobody_and_keeps_the_clashing_source() {
    let engine = engine();
    let (mem, other) = volume_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());

    engine
        .start_volume_move(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj/a.txt"), path("/src/proj/b.txt")],
            "other".into(),
            "/dest/proj".into(),
            answered(ClashAnswer::Skip),
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the move starts");
    let skipped = settled(&collector).await.expect("a move carries its skip list");

    assert!(collector.conflicts.lock_ignore_poison().is_empty(), "nobody was asked");
    assert!(mem.exists(&path("/src/proj/a.txt")).await, "the skipped source stays");
    assert!(!mem.exists(&path("/src/proj/b.txt")).await, "the other moved");
    assert!(other.exists(&path("/dest/proj/b.txt")).await);
    assert_eq!(
        reasons(&skipped),
        vec![(
            "/src/proj/a.txt".to_string(),
            SkipCause::Conflict {
                destination: DestinationEntry::File,
                destination_size: Some(KnownSize::Exact { bytes: 7 }),
            }
        )]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_volume_copy_still_copies_what_an_agent_would_leave_out() {
    let engine = engine();
    let (_, other) = volume_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());

    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/dest".into(),
            unanswered(),
            Initiator::User,
            None,
        )
        .await
        .expect("the copy starts");
    settled(&collector).await;

    assert!(
        other.exists(&path("/dest/proj/.ssh/id")).await,
        "a person's copy is theirs to make"
    );
}

// ============================================================================
// A move leaves protected entries behind, and no agent transfer follows a link
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_move_with_answers_leaves_protected_entries_at_the_source_and_counts_them() {
    let engine = engine();
    let (mem, other) = volume_fixture(&engine).await;
    other.create_directory(&path("/out")).await.expect("a destination");
    let collector = Arc::new(CollectorEventSink::new());

    engine
        .start_volume_move(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/out".into(),
            answered(ClashAnswer::Skip),
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the move starts");
    let skipped = settled(&collector).await.expect("a move carries its skip list");

    assert!(other.exists(&path("/out/proj/b.txt")).await, "the rest moved");
    assert!(
        !other.exists(&path("/out/proj/.ssh")).await && !other.exists(&path("/out/proj/notes/secret.key")).await,
        "❌ a protected entry never lands on the other volume"
    );
    assert!(
        mem.exists(&path("/src/proj/.ssh/id")).await,
        "the protected folder stayed, whole"
    );
    assert!(
        mem.exists(&path("/src/proj/notes/secret.key")).await,
        "so did the protected file"
    );
    assert!(
        !mem.exists(&path("/src/proj/b.txt")).await,
        "what moved is gone from the source"
    );
    let names = reasons(&skipped);
    assert!(
        names.contains(&("/src/proj/.ssh".to_string(), SkipCause::Protected)),
        "{names:?}"
    );
    assert!(
        names.contains(&("/src/proj/notes/secret.key".to_string(), SkipCause::Protected)),
        "{names:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_volume_move_still_carries_what_an_agent_would_leave_behind() {
    let engine = engine();
    let (_, other) = volume_fixture(&engine).await;
    other.create_directory(&path("/out")).await.expect("a destination");
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_move(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/out".into(),
            unanswered(),
            Initiator::User,
            None,
        )
        .await
        .expect("the move starts");
    settled(&collector).await;
    assert!(
        other.exists(&path("/out/proj/.ssh/id")).await,
        "a person's move is theirs to make"
    );
}

/// `mem` holds a link at `/src/proj/shortcut`; `other` can't hold links, so a transfer that lands
/// it has to follow it (the pointed-at bytes would land under the link's own name).
async fn link_fixture(engine: &TestOperations) -> (Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let (mem, other) = volume_fixture(engine).await;
    mem.plant_symlink(Path::new("/src/proj/shortcut"), Path::new("/src/proj/.ssh/id"));
    other.create_directory(&path("/out")).await.expect("a destination");
    (mem, other)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_copy_leaves_a_link_it_would_have_to_follow_and_says_so() {
    let engine = engine();
    let (_, other) = link_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/out".into(),
            answered(ClashAnswer::Skip),
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the copy starts");
    let skipped = settled(&collector).await.expect("a skip list");
    assert!(
        !other.exists(&path("/out/proj/shortcut")).await,
        "❌ the link's target never lands under the link's name"
    );
    assert!(
        reasons(&skipped).contains(&("/src/proj/shortcut".to_string(), SkipCause::Link)),
        "{:?}",
        reasons(&skipped)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_move_leaves_a_link_at_the_source_where_a_move_would_follow_it() {
    let engine = engine();
    let (mem, other) = link_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_move(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/out".into(),
            answered(ClashAnswer::Skip),
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the move starts");
    let skipped = settled(&collector).await.expect("a skip list");
    assert!(!other.exists(&path("/out/proj/shortcut")).await);
    assert!(mem.exists(&path("/src/proj/shortcut")).await, "the link stayed");
    assert!(reasons(&skipped).contains(&("/src/proj/shortcut".to_string(), SkipCause::Link)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_copy_of_the_same_link_is_unchanged() {
    let engine = engine();
    let (_, other) = link_fixture(&engine).await;
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            "mem".into(),
            vec![path("/src/proj")],
            "other".into(),
            "/out".into(),
            unanswered(),
            Initiator::User,
            None,
        )
        .await
        .expect("the copy starts");
    settled(&collector).await;
    assert!(
        other.exists(&path("/out/proj/shortcut")).await,
        "a person's copy follows it, as before"
    );
}
