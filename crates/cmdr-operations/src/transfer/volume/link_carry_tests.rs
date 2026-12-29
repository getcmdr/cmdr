//! A copy lands a symlink as a symlink where the destination holds one, and
//! skips it, counted, where neither the destination nor the source can do better.
//! `DETAILS.md` § "A copy carries a link as the link".
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::symlink;
use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::super::cleanup::volume_rollback_with_progress;
use super::super::copy::copy_volumes_with_progress;
use super::super::faulty_volume::{FaultyOp, FaultyVolume};
use super::super::move_cross::move_volumes_with_progress;
use super::super::transfer_error::WriteFailure;
use crate::event_sinks::CollectorEventSink;
use crate::state::WindDown;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationPhase};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_local::LocalPosixVolume;
use cmdr_operation_log::types::SkipReason;

/// A remote that can hold a link (an SFTP server, to the engine).
fn holds_links() -> Arc<InMemoryVolume> {
    Arc::new(
        InMemoryVolume::new("Holds links")
            .with_space_info(10_000_000, 10_000_000)
            .with_links(),
    )
}

/// A remote with no links at all (SMB, WebDAV, a phone).
fn no_links() -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new("No links").with_space_info(10_000_000, 10_000_000))
}

/// `/tree/keep.txt` plus `/tree/link`, whose target escapes any destination.
const ESCAPING: &str = "../../../etc/passwd";
async fn source_with_link() -> Arc<InMemoryVolume> {
    let source = no_links();
    source.create_directory(app_path!("/tree")).await.unwrap();
    source.create_file(app_path!("/tree/keep.txt"), b"kept").await.unwrap();
    source.plant_symlink(Path::new("/tree/link"), Path::new(ESCAPING));
    source
}

fn local_folder(dir: &Path) -> Arc<dyn Volume> {
    Arc::new(LocalPosixVolume::local_folder(
        "Local",
        dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

async fn copy(
    engine: &TestOperations,
    source: Arc<dyn Volume>,
    sources: &[PathBuf],
    dest: Arc<dyn Volume>,
) -> (Result<(), WriteFailure>, Arc<CollectorEventSink>) {
    let events = Arc::new(CollectorEventSink::new());
    let result = copy_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-link-carry"),
        &Arc::new(engine.new_operation_state(Duration::from_millis(50))),
        source,
        &crate::testing::app_paths_of(sources),
        dest,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    (result, events)
}

async fn target_at(volume: &InMemoryVolume, path: &str) -> Option<PathBuf> {
    volume
        .read_link_target(AppPath::from_normalized(path).expect("a canonical path"))
        .await
        .unwrap()
}

fn skipped(events: &CollectorEventSink) -> usize {
    events.complete.lock_ignore_poison()[0].files_skipped
}

fn no_temps(names: &[String]) {
    assert!(
        !names.iter().any(|name| name.starts_with(".cmdr-tmp-")),
        "no staging left behind: {names:?}"
    );
}

async fn names_at(volume: &dyn Volume, dir: &str) -> Vec<String> {
    let listed = volume
        .list_directory(AppPath::from_normalized(dir).expect("a canonical path"), None)
        .await
        .unwrap();
    listed.into_iter().map(|entry| entry.name.wire().into_owned()).collect()
}

/// The restore case, an escaping target included: the link lands holding exactly
/// its bytes, and nothing is created where it points.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copy_lands_a_link_verbatim_wherever_it_points() {
    let engine = TestOperations::new();
    let dest = holds_links();
    let (result, events) = copy(
        &engine,
        source_with_link().await,
        &[PathBuf::from("/tree")],
        dest.clone(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        target_at(&dest, "/tree/link").await.as_deref(),
        Some(Path::new(ESCAPING))
    );
    assert!(dest.exists(app_path!("/tree/keep.txt")).await);
    assert_eq!(skipped(&events), 0);
    no_temps(&names_at(&*dest, "/tree").await);
    no_temps(&names_at(&*dest, "/").await);
}

/// Three sources take the concurrent driver, whose ledger is its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_concurrent_driver_lands_selected_and_nested_links_too() {
    let engine = TestOperations::new();
    let source = source_with_link().await;
    source.plant_symlink(Path::new("/alone-a"), Path::new("/abs/a"));
    source.plant_symlink(Path::new("/alone-b"), Path::new("b"));
    let dest = holds_links();
    let sources = [
        PathBuf::from("/tree"),
        PathBuf::from("/alone-a"),
        PathBuf::from("/alone-b"),
    ];
    let (result, events) = copy(&engine, source, &sources, dest.clone()).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        target_at(&dest, "/tree/link").await.as_deref(),
        Some(Path::new(ESCAPING))
    );
    assert_eq!(target_at(&dest, "/alone-a").await.as_deref(), Some(Path::new("/abs/a")));
    assert_eq!(target_at(&dest, "/alone-b").await.as_deref(), Some(Path::new("b")));
    assert_eq!(skipped(&events), 0);
}

/// A link selected on its own used to fail as an I/O error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_lands_as_the_link() {
    let engine = TestOperations::new();
    let source = no_links();
    source.plant_symlink(Path::new("/alone"), Path::new("somewhere"));
    let dest = holds_links();
    let (result, events) = copy(&engine, source, &[PathBuf::from("/alone")], dest.clone()).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        target_at(&dest, "/alone").await.as_deref(),
        Some(Path::new("somewhere"))
    );
    let last = events.progress.lock_ignore_poison().last().cloned().expect("progress");
    assert_eq!((last.files_done, last.files_total), (1, 1), "one leaf, done");
}

/// Why `source` was left out, as its `source_item_done` says.
fn skip_reason(events: &CollectorEventSink, source: &str) -> Option<SkipReason> {
    let done = events.source_items_done.lock_ignore_poison();
    done.iter()
        .rfind(|event| event.source_path == source)
        .and_then(|event| event.skip_reason)
}

/// A source that holds a link it has no bytes for, on a destination with no links.
fn answering_no_content(source: Arc<InMemoryVolume>, link: &str) -> Arc<FaultyVolume<InMemoryVolume>> {
    FaultyVolume::wrapping(source)
        .failing_call_at(
            FaultyOp::OpenReadStream,
            link,
            1,
            VolumeError::NoContent(link.to_string()),
        )
        .arc()
}

/// The issue's second half: alone, the link is a counted skip, ❌ not an I/O error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_a_destination_cant_hold_is_a_counted_skip_not_a_failure() {
    let engine = TestOperations::new();
    let inner = no_links();
    inner.plant_symlink(Path::new("/alone"), Path::new("somewhere"));
    let source = answering_no_content(inner, "/alone");
    let dest = no_links();
    let (result, events) = copy(&engine, source.clone(), &[PathBuf::from("/alone")], dest.clone()).await;

    assert!(source.fault_fired(FaultyOp::OpenReadStream));
    assert!(result.is_ok(), "{result:?}");
    assert!(!dest.exists(app_path!("/alone")).await);
    assert_eq!(skipped(&events), 1);
    assert_eq!(skip_reason(&events, "/alone"), Some(SkipReason::NoContent));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_concurrent_driver_counts_a_selected_link_it_cant_land() {
    let engine = TestOperations::new();
    let inner = no_links();
    inner.plant_symlink(Path::new("/alone"), Path::new("somewhere"));
    inner.create_file(app_path!("/a.txt"), b"a").await.unwrap();
    inner.create_file(app_path!("/b.txt"), b"b").await.unwrap();
    let source = answering_no_content(inner, "/alone");
    let dest = no_links();
    let sources = [
        PathBuf::from("/a.txt"),
        PathBuf::from("/alone"),
        PathBuf::from("/b.txt"),
    ];
    let (result, events) = copy(&engine, source.clone(), &sources, dest.clone()).await;

    assert!(source.fault_fired(FaultyOp::OpenReadStream));
    assert!(result.is_ok(), "{result:?}");
    assert!(dest.exists(app_path!("/a.txt")).await && dest.exists(app_path!("/b.txt")).await);
    assert_eq!(skipped(&events), 1);
    assert_eq!(skip_reason(&events, "/alone"), Some(SkipReason::NoContent));
}

/// The bars finish: a skipped child counts toward the file total.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_child_still_moves_the_file_bar() {
    let engine = TestOperations::new();
    let source = answering_no_content(source_with_link().await, "/tree/link");
    let (result, events) = copy(&engine, source, &[PathBuf::from("/tree")], no_links()).await;

    assert!(result.is_ok(), "{result:?}");
    let last = events
        .progress
        .lock_ignore_poison()
        .iter()
        .rfind(|e| e.phase == WriteOperationPhase::Copying)
        .cloned()
        .expect("progress");
    assert_eq!(last.files_done, last.files_total);
    assert_eq!(skipped(&events), 1);
}

/// `/real/a.txt`, plus `/tree/link -> ../real` and `/tree/keep.txt`.
fn local_tree(dir: &Path) {
    std::fs::create_dir_all(dir.join("real")).unwrap();
    std::fs::write(dir.join("real/a.txt"), b"aaa").unwrap();
    std::fs::create_dir_all(dir.join("tree")).unwrap();
    std::fs::write(dir.join("tree/keep.txt"), b"kept").unwrap();
    symlink("../real", dir.join("tree/link")).unwrap();
}

/// Local to a link-holding remote: the walk never goes through the link, and its
/// target's bytes don't count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_link_to_a_folder_lands_as_the_link_on_a_destination_that_holds_it() {
    let engine = TestOperations::new();
    let dir = TestDir::new("link-carry-local");
    local_tree(&dir);
    let dest = holds_links();
    let (result, events) = copy(&engine, local_folder(&dir), &[PathBuf::from("/tree")], dest.clone()).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        target_at(&dest, "/tree/link").await.as_deref(),
        Some(Path::new("../real"))
    );
    assert!(!dest.exists(app_path!("/tree/link/a.txt")).await);
    let last = events.progress.lock_ignore_poison().last().cloned().expect("progress");
    assert_eq!(last.files_total, 2, "the file and the link");
    assert_eq!(last.files_done, 2);
    assert_eq!(last.bytes_total, 4, "the file's bytes alone");
}

/// A selected local link to a folder: one leaf, and no walk of what's behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_local_link_counts_as_one_leaf_when_it_lands_as_the_link() {
    let engine = TestOperations::new();
    let dir = TestDir::new("link-carry-selected-local");
    local_tree(&dir);
    let dest = holds_links();
    let (result, events) = copy(
        &engine,
        local_folder(&dir),
        &[PathBuf::from("/tree/link")],
        dest.clone(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(target_at(&dest, "/link").await.as_deref(), Some(Path::new("../real")));
    let last = events.progress.lock_ignore_poison().last().cloned().expect("progress");
    assert_eq!((last.files_total, last.bytes_total), (1, 0));
}

/// Where the link can't land, a source with bytes keeps its documented route: the
/// destination gets what the link points at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_with_no_links_still_gets_what_a_local_link_points_at() {
    let engine = TestOperations::new();
    let dir = TestDir::new("link-carry-materialized");
    local_tree(&dir);
    let dest = no_links();
    let (result, _) = copy(&engine, local_folder(&dir), &[PathBuf::from("/tree")], dest.clone()).await;

    assert!(result.is_ok(), "{result:?}");
    assert!(dest.exists(app_path!("/tree/link/a.txt")).await);
}

/// A stick (exFAT under a local volume): a link-capable backend on a filesystem with none.
fn stick() -> Arc<InMemoryVolume> {
    Arc::new(
        InMemoryVolume::new("exFAT")
            .with_space_info(10_000_000, 10_000_000)
            .with_links_refused(),
    )
}

/// How many links the ending counts as left out for the drive, and nothing else.
fn links_not_held(events: &CollectorEventSink) -> usize {
    let complete = events.complete.lock_ignore_poison();
    let counted: Vec<_> = complete[0].skip_reasons.iter().map(|c| (c.reason, c.count)).collect();
    assert_eq!(counted, [(SkipReason::LinkNotHeld, complete[0].files_skipped)]);
    complete[0].files_skipped
}

/// A drive that can't hold links gets everything but the links, on both drivers, nested and
/// selected, ❌ never what they point at (#1843). The proof leaves nothing behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destination_whose_filesystem_refuses_links_gets_everything_but_them() {
    let all = [
        PathBuf::from("/tree"),
        PathBuf::from("/picked"),
        PathBuf::from("/real/a.txt"),
        PathBuf::from("/loose.txt"),
    ];
    for sources in [&all[..1], &all[..]] {
        let engine = TestOperations::new();
        let dir = TestDir::new("link-carry-refused");
        local_tree(&dir);
        symlink("real", dir.join("picked")).unwrap();
        std::fs::write(dir.join("loose.txt"), b"loose").unwrap();
        let dest = stick();
        let (result, events) = copy(&engine, local_folder(&dir), sources, dest.clone()).await;

        assert!(result.is_ok(), "{result:?}");
        assert!(dest.exists(app_path!("/tree/keep.txt")).await);
        assert!(!dest.exists(app_path!("/tree/link")).await && !dest.exists(app_path!("/picked")).await);
        assert_eq!(links_not_held(&events), if sources.len() == 1 { 1 } else { 2 });
        let last = events.progress.lock_ignore_poison().last().cloned().expect("progress");
        assert_eq!(last.files_done, last.files_total, "the bars finish");
        no_temps(&names_at(&*dest, "/").await);
        no_temps(&names_at(&*dest, "/tree").await);
    }
}

/// A folder refused for a reason of its own says nothing about links, so the copy meets that
/// reason, ❌ never "this drive can't hold links".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_that_is_not_about_links_leaves_none_out() {
    let engine = TestOperations::new();
    let dir = TestDir::new("link-carry-denied");
    local_tree(&dir);
    let denied = VolumeError::PermissionDenied {
        path: "/link".into(),
        raw_os_error: Some(libc::EPERM),
    };
    let dest = FaultyVolume::wrapping(holds_links())
        .failing_call(FaultyOp::CreateSymlink, 1, denied)
        .arc();
    let (result, events) = copy(&engine, local_folder(&dir), &[PathBuf::from("/tree")], dest.clone()).await;

    assert!(dest.fault_fired(FaultyOp::CreateSymlink));
    assert!(result.is_ok(), "{result:?}");
    assert!(dest.exists(app_path!("/tree/link/a.txt")).await, "the older route");
    assert!(events.complete.lock_ignore_poison()[0].skip_reasons.is_empty());
}

/// A move's rule stands (#570): followed, and the sweep takes the link alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_still_follows_a_link_onto_a_destination_that_could_hold_it() {
    let engine = TestOperations::new();
    let dir = TestDir::new("link-carry-move");
    local_tree(&dir);
    let dest = holds_links();
    let result = move_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire("op-link-carry-move"),
        &Arc::new(engine.new_operation_state(Duration::from_millis(50))),
        local_folder(&dir),
        &crate::testing::app_paths_of(&[PathBuf::from("/tree")]),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(dest.exists(app_path!("/tree/link/a.txt")).await);
    assert_eq!(
        std::fs::read(dir.join("real/a.txt")).unwrap(),
        b"aaa",
        "the target stays"
    );
}

/// `/from` on one server: links to a file, to a folder, and to nowhere, in a folder and beside it.
async fn one_server() -> Arc<InMemoryVolume> {
    let server = holds_links();
    for folder in ["/from", "/from/tree", "/from/real", "/to"] {
        server
            .create_directory(AppPath::from_normalized(folder).expect("a canonical path"))
            .await
            .unwrap();
    }
    server
        .create_file(app_path!("/from/real/big.bin"), &[7; 5_000])
        .await
        .unwrap();
    server
        .create_file(app_path!("/from/tree/keep.txt"), b"kept")
        .await
        .unwrap();
    for (link, target) in SERVER_LINKS {
        server.plant_symlink(Path::new(&format!("/from/{link}")), Path::new(target));
    }
    server
}

const SERVER_LINKS: [(&str, &str); 6] = [
    ("to-file", "/from/real/big.bin"),
    ("to-folder", "/from/real"),
    ("to-nowhere", "gone"),
    ("tree/to-file", "../real/big.bin"),
    ("tree/to-folder", "../real"),
    ("tree/to-nowhere", "gone"),
];

/// F5 within one server (SFTP) keeps every link a link, picked or in a folder, on both drivers, and
/// what the links lead to isn't in the totals the space check reads (#2338).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_inside_one_volume_keeps_links_links() {
    // One source at a time takes the serial driver, four at once the concurrent one.
    let picked = ["to-file", "to-folder", "to-nowhere", "tree"].map(|name| PathBuf::from(format!("/from/{name}")));
    let one_by_one: Vec<&[PathBuf]> = picked.chunks(1).collect();
    for batches in [one_by_one, vec![&picked[..]]] {
        let what = format!("{} batches", batches.len());
        let server = one_server().await;
        for sources in batches {
            let engine = TestOperations::new();
            let events = Arc::new(CollectorEventSink::new());
            let result = copy_volumes_with_progress(
                events.clone(),
                &OperationId::from_wire("op-one-server"),
                &Arc::new(engine.new_operation_state(Duration::from_millis(50))),
                server.clone(),
                &crate::testing::app_paths_of(sources),
                server.clone(),
                &crate::testing::app_path_of(Path::new("/to")),
                &VolumeCopyConfig {
                    progress_interval_ms: 0,
                    ..VolumeCopyConfig::default()
                },
            )
            .await;
            assert!(result.is_ok(), "{what}: {result:?}");
            assert_eq!(skipped(&events), 0, "{what}");
            let last = events.progress.lock_ignore_poison().last().cloned().expect("progress");
            assert!(last.bytes_total < 5_000, "{what}: {} bytes planned", last.bytes_total);
        }
        for (link, target) in SERVER_LINKS {
            let stored = target_at(&server, &format!("/to/{link}")).await;
            assert_eq!(stored.as_deref(), Some(Path::new(target)), "{what}: {link}");
        }
        assert!(server.exists(app_path!("/to/tree/keep.txt")).await, "{what}");
        no_temps(&names_at(&*server, "/to").await);
        no_temps(&names_at(&*server, "/to/tree").await);
    }
}

/// Under a blanket Skip the file at the name stays; under an Overwrite the link
/// replaces it through the safe landing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_meeting_a_file_honors_the_policy() {
    for (policy, replaced) in [(ConflictResolution::Skip, false), (ConflictResolution::Overwrite, true)] {
        let engine = TestOperations::new();
        let source = source_with_link().await;
        let dest = holds_links();
        dest.create_directory(app_path!("/tree")).await.unwrap();
        dest.create_file(app_path!("/tree/link"), b"mine").await.unwrap();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));

        let result = copy_volumes_with_progress(
            events,
            &OperationId::from_wire("op-link-carry-clash"),
            &state,
            source,
            &crate::testing::app_paths_of(&[PathBuf::from("/tree")]),
            Arc::clone(&dest) as Arc<dyn Volume>,
            &crate::testing::app_path_of(Path::new("/")),
            &VolumeCopyConfig {
                conflict_resolution: policy,
                progress_interval_ms: 0,
                ..VolumeCopyConfig::default()
            },
        )
        .await;

        assert!(result.is_ok(), "{policy:?}: {result:?}");
        let at_name = target_at(&dest, "/tree/link").await;
        assert_eq!(at_name.is_some(), replaced, "{policy:?}");
        if !replaced {
            let kept = dest.read_range(app_path!("/tree/link"), 0, 16).await.unwrap();
            assert_eq!(kept, b"mine");
        }
        no_temps(&names_at(&*dest, "/tree").await);
    }
}

/// ❗ A link pointing at a folder is no folder to merge with: under a blanket
/// Overwrite it never crosses types (`../../../CLAUDE.md`), so the folder and
/// everything in it stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_meeting_a_real_folder_leaves_the_folder_alone() {
    let engine = TestOperations::new();
    let source = source_with_link().await;
    let dest = holds_links();
    dest.create_directory(app_path!("/tree")).await.unwrap();
    dest.create_directory(app_path!("/tree/link")).await.unwrap();
    dest.create_file(app_path!("/tree/link/mine.txt"), b"mine")
        .await
        .unwrap();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));

    let result = copy_volumes_with_progress(
        events,
        &OperationId::from_wire("op-link-carry-folder"),
        &state,
        source,
        &crate::testing::app_paths_of(&[PathBuf::from("/tree")]),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(dest.exists(app_path!("/tree/link/mine.txt")).await);
    assert_eq!(target_at(&dest, "/tree/link").await, None);
}

/// A rollback takes back the link it landed, and leaves one whose target changed
/// since: that's not ours any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_removes_the_links_it_landed_and_only_those() {
    let engine = TestOperations::new();
    let dest = holds_links();
    dest.plant_symlink(Path::new("/ours"), Path::new("t"));
    dest.plant_symlink(Path::new("/changed"), Path::new("someone else's"));
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let mut ledger = vec![
        crate::ledger::WrittenFile::volume_link(app_path!("/ours").to_owned(), PathBuf::from("t")),
        crate::ledger::WrittenFile::volume_link(app_path!("/changed").to_owned(), PathBuf::from("t")),
    ];

    let as_dyn: Arc<dyn Volume> = Arc::clone(&dest) as Arc<dyn Volume>;
    volume_rollback_with_progress(
        &as_dyn,
        &mut ledger,
        &[],
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-link-carry-rollback"),
        &WindDown::of(&state),
        1,
        1,
        1,
        1,
    )
    .await;

    assert!(!dest.exists(app_path!("/ours")).await);
    assert_eq!(
        target_at(&dest, "/changed").await.as_deref(),
        Some(Path::new("someone else's"))
    );
}

/// A link in a folder, spelled as a link beside that folder would lead to the same place. One that
/// never leaves the folder has no such spelling.
#[test]
fn a_nested_links_target_reads_from_beside_its_folder() {
    for (target, levels, above) in [
        ("../real", 0, Some("../real")),
        ("../real", 1, Some("real")),
        ("./../real/x", 1, Some("real/x")),
        ("../../../real", 2, Some("../real")),
        ("..", 1, Some(".")),
        ("/full/path", 3, Some("/full/path")),
        ("sibling", 1, None),
        ("../sibling", 2, None),
        (".", 1, None),
    ] {
        assert_eq!(
            super::as_read_from_above(Path::new(target), levels)
                .as_deref()
                .and_then(Path::to_str),
            above,
            "{target} from {levels} down"
        );
    }
}

/// Reading the picked links is a round trip each on a server, so a stop has to end it: a filter
/// typed letter by letter would otherwise leave a walk behind for each one.
#[tokio::test]
async fn reading_links_stops_when_told_to() {
    let volume = InMemoryVolume::new("links").with_links();
    let mut links = Vec::new();
    for n in 0..50 {
        let link = format!("/link-{n}");
        volume.plant_symlink(Path::new(&link), Path::new("/real"));
        links.push(AppPath::from_normalized(&link).expect("a canonical path").to_owned());
    }
    assert_eq!(super::links_among(&volume, links.clone(), &|| false).await.len(), 50);

    let asked = std::sync::atomic::AtomicUsize::new(0);
    let stopped = || asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 5;
    assert_eq!(super::links_among(&volume, links, &stopped).await.len(), 5);
}
