//! A link whose target is gone, on its way to a place that can't hold links, is
//! ONE skipped item: everything beside it arrives, and a move leaves the link at
//! the source (#2287). A target that's there but can't be read, or a connection
//! that dropped, still stops the operation: only "gone" is nothing to copy.
//!
//! The links are real ones on a scratch folder of the local disk.
//! `DETAILS.md` § "A child with no bytes is one skipped item".
#![cfg(unix)] // Real symlinks through `LocalPosixVolume`, which is how the link reads as gone.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{PlayedTwin, TestDir, symlink};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_local::LocalPosixVolume;
use cmdr_operation_log::types::SkipReason;

use super::faulty_volume::{FaultyOp, FaultyVolume};
use super::follows_links_test_support::FollowsLinks;
use super::transfer_error::WriteFailure;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::{
    ConflictResolution, SkipCause, SourceItemOutcome, VolumeCopyConfig, WriteCompleteEvent, WriteOperationError,
};

/// The two transfers that can meet one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Copy,
    Move,
}

/// Beside `gone`, a link to nowhere: a file, a working link to it, and a folder
/// two levels deep holding the same pair again.
fn planted() -> TestDir {
    let tmp = TestDir::new("broken_link");
    for (rel, bytes) in [
        ("plain.txt", "plain"),
        ("tree/a.txt", "a"),
        ("tree/sub/b.txt", "b"),
        ("tree/z.txt", "z"),
    ] {
        let path = tmp.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, bytes).expect("a file");
    }
    symlink("plain.txt", tmp.join("works")).expect("a working link");
    symlink("no/such/target", tmp.join("gone")).expect("a broken link");
    symlink("no/such/target", tmp.join("tree/sub/gone")).expect("a broken link");
    tmp
}

fn local(dir: &Path) -> Arc<LocalPosixVolume> {
    Arc::new(LocalPosixVolume::local_folder(
        "Local",
        dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

/// A share: no links, room for everything, `/inbox` to land in.
async fn share() -> Arc<InMemoryVolume> {
    let dest = Arc::new(InMemoryVolume::new("Share").with_space_info(10_000_000, 10_000_000));
    dest.create_directory(app_path!("/inbox")).await.expect("inbox");
    dest
}

fn app(path: &str) -> AppPathBuf {
    crate::testing::app_path_buf(path)
}

async fn run(
    verb: Verb,
    source: Arc<dyn Volume>,
    picked: &[&str],
    dest: Arc<dyn Volume>,
    policy: ConflictResolution,
) -> (Result<(), WriteFailure>, Arc<CollectorEventSink>) {
    let engine = TestOperations::new();
    let events = Arc::new(CollectorEventSink::new());
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let sources = crate::testing::app_path_bufs(picked);
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: policy,
        ..VolumeCopyConfig::default()
    };
    let result = match verb {
        Verb::Copy => {
            copy_volumes_with_progress(
                events.clone(),
                "op-broken-link",
                &state,
                source,
                &sources,
                dest,
                app_path!("/inbox"),
                &config,
            )
            .await
        }
        Verb::Move => {
            move_volumes_with_progress(
                events.clone(),
                "op-broken-link",
                &state,
                source,
                &sources,
                dest,
                app_path!("/inbox"),
                &config,
            )
            .await
        }
    };
    (result, events)
}

async fn holds(volume: &dyn Volume, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(&app(path)).await.ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.ok()?);
    }
    Some(bytes)
}

fn completion(events: &CollectorEventSink) -> WriteCompleteEvent {
    events
        .complete
        .lock_ignore_poison()
        .first()
        .cloned()
        .expect("it completed")
}

/// What the completion says was left out: broken links, then the picked
/// files and folders that landed nothing.
fn left_out(complete: &WriteCompleteEvent) -> (usize, usize, usize) {
    let counted = |reason| {
        let of = complete.skip_reasons.iter().filter(|counted| counted.reason == reason);
        of.map(|counted| counted.count).sum()
    };
    let whole = complete.top_level_skipped.expect("a volume transfer splits its skips");
    (counted(SkipReason::BrokenLink), whole.files, whole.folders)
}

/// Whether the bars met their totals at the end.
fn bars_filled(events: &CollectorEventSink) -> bool {
    let progress = events.progress.lock_ignore_poison();
    let last = progress.last().expect("progress");
    last.files_done == last.files_total && last.bytes_done == last.bytes_total
}

fn verdict(events: &CollectorEventSink, source: &str) -> Option<(SourceItemOutcome, Option<SkipReason>)> {
    let done = events.source_items_done.lock_ignore_poison();
    let last = done.iter().rfind(|event| event.source_path == source)?;
    Some((last.outcome, last.skip_reason))
}

fn is_link(path: PathBuf) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Picked itself, beside ordinary files: with two items the serial driver takes
/// the copy, with four the concurrent one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picked_broken_link_is_left_out_and_the_rest_arrives() {
    for verb in [Verb::Copy, Verb::Move] {
        for picked in [
            &["/gone", "/plain.txt"][..],
            &["/gone", "/plain.txt", "/tree/a.txt", "/tree/z.txt"][..],
        ] {
            let what = format!("{verb:?} of {picked:?}");
            let tmp = planted();
            let dest = share().await;
            let (result, events) = run(verb, local(&tmp), picked, dest.clone(), ConflictResolution::Stop).await;

            assert!(result.is_ok(), "{what} stopped at the link: {result:?}");
            assert_eq!(
                holds(&*dest, "/inbox/plain.txt").await.as_deref(),
                Some(&b"plain"[..]),
                "{what}"
            );
            assert!(!dest.exists(app_path!("/inbox/gone")).await, "{what}");
            let complete = completion(&events);
            assert_eq!(
                (complete.files_processed, complete.files_skipped),
                (picked.len(), 1),
                "{what}"
            );
            assert_eq!(left_out(&complete), (1, 1, 0), "{what}");
            assert!(bars_filled(&events), "{what}");
            assert_eq!(
                verdict(&events, "/gone"),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::BrokenLink))),
                "{what}"
            );
            assert!(is_link(tmp.join("gone")), "{what}: the link stays at the source");
            assert_eq!(tmp.join("plain.txt").exists(), verb == Verb::Copy, "{what}");
        }
    }
}

/// The skip list an agent reads names it, picked or deep: a count alone says nothing it
/// can act on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_skip_list_names_a_broken_link() {
    let tmp = planted();
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let result = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-skip-list",
        &state,
        local(&tmp),
        &crate::testing::app_path_bufs(["/gone", "/tree"]),
        share().await,
        app_path!("/inbox"),
        &VolumeCopyConfig::default(),
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    let named = state.skips.snapshot().items;
    assert_eq!(named.len(), 2, "{named:?}");
    assert!(named.iter().all(|item| item.reason == SkipCause::Link), "{named:?}");
    assert!(named.iter().any(|item| item.path == "/gone"), "{named:?}");
    assert!(
        named.iter().any(|item| item.path.ends_with("/tree/sub/gone")),
        "{named:?}"
    );
}

/// Picked alone, it's a finished operation that landed nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_picked_alone_finishes_with_nothing_landed() {
    for verb in [Verb::Copy, Verb::Move] {
        let tmp = planted();
        let dest = share().await;
        let (result, events) = run(verb, local(&tmp), &["/gone"], dest.clone(), ConflictResolution::Stop).await;

        assert!(result.is_ok(), "{verb:?}: {result:?}");
        assert_eq!(completion(&events).files_skipped, 1, "{verb:?}");
        assert!(
            dest.list_directory(app_path!("/inbox"), None)
                .await
                .expect("inbox")
                .is_empty()
        );
        assert!(is_link(tmp.join("gone")), "{verb:?}");
    }
}

/// Two levels down, in one folder and in one of three picked items. A move takes
/// everything but the link and the folders that hold it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_link_two_levels_down_is_left_out_and_the_rest_arrives() {
    for verb in [Verb::Copy, Verb::Move] {
        for picked in [&["/tree"][..], &["/tree", "/plain.txt", "/works"][..]] {
            let what = format!("{verb:?} of {picked:?}");
            let tmp = planted();
            let dest = share().await;
            let (result, events) = run(verb, local(&tmp), picked, dest.clone(), ConflictResolution::Stop).await;

            assert!(result.is_ok(), "{what} stopped at the link: {result:?}");
            for (path, bytes) in [("tree/a.txt", "a"), ("tree/sub/b.txt", "b"), ("tree/z.txt", "z")] {
                assert_eq!(
                    holds(&*dest, &format!("/inbox/{path}")).await.as_deref(),
                    Some(bytes.as_bytes()),
                    "{what}: {path}"
                );
                assert_eq!(
                    tmp.join(path).exists(),
                    verb == Verb::Copy,
                    "{what}: {path} at the source"
                );
            }
            assert!(!dest.exists(app_path!("/inbox/tree/sub/gone")).await, "{what}");
            assert!(
                is_link(tmp.join("tree/sub/gone")),
                "{what}: the link stays at the source"
            );
            let complete = completion(&events);
            assert_eq!(complete.files_skipped, 1, "{what}");
            assert_eq!(left_out(&complete), (1, 0, 0), "{what}: every picked item arrived");
            assert!(bars_filled(&events), "{what}");
            // The folder arrived in part, which is no skip of its own.
            assert_eq!(
                verdict(&events, "/tree").map(|v| v.0),
                Some(SourceItemOutcome::Done),
                "{what}"
            );
        }
    }
}

/// A target that's there but can't be read isn't gone: the operation stops, as
/// before, and a move keeps every original it hasn't carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_whose_target_cannot_be_read_still_stops() {
    let refusals: [fn() -> VolumeError; 2] = [
        || VolumeError::PermissionDenied {
            path: "/works".into(),
            raw_os_error: None,
        },
        || VolumeError::DeviceDisconnected("gone away".into()),
    ];
    for verb in [Verb::Copy, Verb::Move] {
        for refusal in refusals {
            let what = format!("{verb:?} on {:?}", refusal());
            let tmp = planted();
            let source = FaultyVolume::wrapping(local(&tmp))
                .failing_call_at(FaultyOp::OpenReadStream, "/works", 1, refusal())
                .arc();
            let dest = share().await;
            let (result, events) = run(verb, source.clone(), &["/works"], dest, ConflictResolution::Stop).await;

            assert!(
                source.fault_fired(FaultyOp::OpenReadStream),
                "{what}: the cell never met the link"
            );
            assert!(result.is_err(), "{what}: a link that can't be read is no skip");
            assert!(events.complete.lock_ignore_poison().is_empty(), "{what}");
            assert!(is_link(tmp.join("works")), "{what}");
        }
    }
}

/// An ordinary file that vanished under the transfer is not a broken link: the
/// failure stands and names the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_vanished_mid_transfer_still_stops() {
    let tmp = planted();
    let source = FaultyVolume::wrapping(local(&tmp))
        .failing_call_at(
            FaultyOp::OpenReadStream,
            "/plain.txt",
            1,
            VolumeError::NotFound("/plain.txt".into()),
        )
        .arc();
    let (result, _) = run(
        Verb::Copy,
        source.clone(),
        &["/plain.txt"],
        share().await,
        ConflictResolution::Stop,
    )
    .await;

    assert!(source.fault_fired(FaultyOp::OpenReadStream));
    let failure = result.expect_err("a vanished file is a failure");
    assert!(
        matches!(&failure.error, WriteOperationError::SourceNotFound { path } if path.ends_with("plain.txt")),
        "{failure:?}"
    );
}

/// What stands at the link's name on the other side stays, under every policy
/// that would have replaced it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_never_costs_the_file_of_its_name() {
    for verb in [Verb::Copy, Verb::Move] {
        for picked in ["/gone", "/tree"] {
            let what = format!("{verb:?} of {picked}");
            let tmp = planted();
            let dest = share().await;
            let theirs = if picked == "/gone" {
                "/inbox/gone"
            } else {
                "/inbox/tree/sub/gone"
            };
            dest.create_directory_all(app_path!("/inbox/tree/sub"))
                .await
                .expect("mkdir");
            dest.create_file(&app(theirs), b"theirs").await.expect("their file");
            let (result, events) = run(
                verb,
                local(&tmp),
                &[picked],
                dest.clone(),
                ConflictResolution::Overwrite,
            )
            .await;

            assert!(result.is_ok(), "{what}: {result:?}");
            assert_eq!(holds(&*dest, theirs).await.as_deref(), Some(&b"theirs"[..]), "{what}");
            assert_eq!(completion(&events).files_skipped, 1, "{what}");
            let link = if picked == "/gone" { "gone" } else { "tree/sub/gone" };
            assert!(is_link(tmp.join(link)), "{what}: the link stays at the source");
        }
    }
}

/// A FOLDER at the link's name, which the person said to overwrite: it was set
/// aside for a replacement that never came, so it comes back whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_set_aside_for_a_broken_link_comes_back() {
    for verb in [Verb::Copy, Verb::Move] {
        for picked in [
            &["/gone"][..],
            &["/tree"][..],
            &["/gone", "/plain.txt", "/tree/a.txt", "/tree/z.txt"][..],
        ] {
            let what = format!("{verb:?} of {picked:?}");
            let tmp = planted();
            let dest = share().await;
            let theirs = if picked[0] == "/gone" {
                "/inbox/gone"
            } else {
                "/inbox/tree/sub/gone"
            };
            dest.create_directory_all(&app(theirs)).await.expect("mkdir");
            dest.create_file(&app(&format!("{theirs}/keep.txt")), b"theirs")
                .await
                .expect("their file");

            let engine = TestOperations::new();
            let state = Arc::new(engine.new_operation_state(Duration::ZERO));
            let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
            let sources = crate::testing::app_path_bufs(picked);
            let config = VolumeCopyConfig {
                progress_interval_ms: 0,
                conflict_resolution: ConflictResolution::Stop,
                ..VolumeCopyConfig::default()
            };
            let inbox: &AppPath = app_path!("/inbox");
            let result = match verb {
                Verb::Copy => {
                    copy_volumes_with_progress(
                        events.clone(),
                        "op-aside",
                        &state,
                        local(&tmp),
                        &sources,
                        dest.clone(),
                        inbox,
                        &config,
                    )
                    .await
                }
                Verb::Move => {
                    move_volumes_with_progress(
                        events.clone(),
                        "op-aside",
                        &state,
                        local(&tmp),
                        &sources,
                        dest.clone(),
                        inbox,
                        &config,
                    )
                    .await
                }
            };

            assert!(result.is_ok(), "{what}: {result:?}");
            assert_eq!(
                holds(&*dest, &format!("{theirs}/keep.txt")).await.as_deref(),
                Some(&b"theirs"[..]),
                "{what}: the folder must come back"
            );
            let parent = app(theirs.rsplit_once('/').expect("a parent").0);
            let names: Vec<String> = dest
                .list_directory(&parent, None)
                .await
                .expect("listed")
                .into_iter()
                .map(|entry| entry.name.wire().into_owned())
                .collect();
            assert!(
                names.iter().all(|name| !name.contains(".cmdr-")),
                "{what}: nothing wears a scratch name: {names:?}"
            );
        }
    }
}

/// A link to a folder moves as what it leads to. When something in there stayed
/// behind, the link stays too: it's the person's way to what never arrived.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_link_to_a_folder_stays_when_something_in_it_was_left_out() {
    for picked in ["/linked", "/holder"] {
        let tmp = planted();
        symlink("tree", tmp.join("linked")).expect("a link to a folder");
        std::fs::create_dir(tmp.join("holder")).expect("mkdir");
        symlink("../tree", tmp.join("holder/linked")).expect("a link to a folder");
        let dest = share().await;
        // Where it is on the disk, as a pane selects it and the walk's listing names it.
        let at = crate::testing::app_path_of(&tmp.join(&picked[1..])).wire().into_owned();
        let (result, events) = run(Verb::Move, local(&tmp), &[&at], dest.clone(), ConflictResolution::Stop).await;

        assert!(result.is_ok(), "{picked}: {result:?}");
        let (link, landed) = match picked {
            "/linked" => ("linked", "/inbox/linked/sub/b.txt"),
            _ => ("holder/linked", "/inbox/holder/linked/sub/b.txt"),
        };
        assert_eq!(holds(&*dest, landed).await.as_deref(), Some(&b"b"[..]), "{picked}");
        assert_eq!(completion(&events).files_skipped, 1, "{picked}");
        assert!(is_link(tmp.join(link)), "{picked}: the link leads to what stayed");
        assert!(is_link(tmp.join("tree/sub/gone")), "{picked}");
        assert!(tmp.join("tree/a.txt").exists(), "{picked}: the target is never swept");
        let done = events.source_items_done.lock_ignore_poison();
        assert!(done.iter().all(|event| !event.source_removed), "{picked}: {done:?}");
    }
}

/// The same for a file in there that no lookup finds (#2283), which a move can't take along either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_link_to_a_folder_stays_when_nothing_opens_a_file_in_it() {
    for picked in ["/linked", "/holder"] {
        let tmp = TestDir::new("link_to_unreachable");
        std::fs::create_dir_all(tmp.join("tree")).expect("mkdir");
        std::fs::create_dir(tmp.join("holder")).expect("mkdir");
        std::fs::write(tmp.join("tree/a.txt"), "a").expect("a file");
        std::fs::write(tmp.join("tree/other"), "other").expect("the file nothing opens");
        symlink("tree", tmp.join("linked")).expect("a link to a folder");
        symlink("../tree", tmp.join("holder/linked")).expect("a link to a folder");
        let link = tmp.join(match picked {
            "/linked" => "linked",
            _ => "holder/linked",
        });
        let _played = PlayedTwin::of(&link, "other", "cafe\u{301}.txt");
        let dest = share().await;
        let at = crate::testing::app_path_of(&tmp.join(&picked[1..])).wire().into_owned();
        let (result, events) = run(Verb::Move, local(&tmp), &[&at], dest.clone(), ConflictResolution::Stop).await;

        assert!(result.is_ok(), "{picked}: {result:?}");
        assert_eq!(completion(&events).files_skipped, 1, "{picked}");
        assert!(is_link(link), "{picked}: the link leads to what stayed");
        assert!(tmp.join("tree/other").exists(), "{picked}");
        let done = events.source_items_done.lock_ignore_poison();
        assert!(done.iter().all(|event| !event.source_removed), "{picked}: {done:?}");
    }
}

/// Where the destination holds links, a broken one arrives as itself and replaces the
/// folder the person said to overwrite, on a server whose stat follows links too: that
/// one finds nothing at the link, ❌ which never reads as "nothing landed".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_link_that_landed_replaces_the_folder_for_good() {
    let tmp = planted();
    let server = TestDir::new("broken_link_server");
    std::fs::create_dir_all(server.join("inbox/gone")).expect("mkdir");
    std::fs::write(server.join("inbox/gone/old.txt"), "old").expect("a file");
    let dest: Arc<dyn Volume> = Arc::new(FollowsLinks { inner: local(&server) });

    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
    let result = copy_volumes_with_progress(
        events,
        "op-link-replaces",
        &state,
        local(&tmp),
        &crate::testing::app_path_bufs(["/gone"]),
        dest,
        app_path!("/inbox"),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            conflict_resolution: ConflictResolution::Stop,
            ..VolumeCopyConfig::default()
        },
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert!(is_link(server.join("inbox/gone")));
    let names: Vec<_> = std::fs::read_dir(server.join("inbox"))
        .expect("listed")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["gone"], "the folder it replaced is gone");
}
