//! A link whose target is gone in a synchronize run (#2287): it's left out and
//! counted, everything else arrives, and it never costs what stands on the other
//! side, though a mirror's deletes run before its copies.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{symlink, test_volume_id};
use cmdr_fs::volume::{Volume, VolumeError, root_volume_id};
use cmdr_operation_log::types::SkipReason;

use super::test_support::{Rig, both_on_this_machine, in_replacement, reasons, verdict_for, verdicts};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::source_binding::SourceFingerprint;
use crate::target_binding::TargetExpectation;
use crate::transfer::volume::follows_links_test_support::{FollowsLinks, NamesNoNodes};
use crate::types::{SourceItemOutcome, WriteOperationError};

use SyncSide::{Left, Right};

/// A link at `rel` on the left (a real folder) to nowhere.
async fn broken_link(rig: &Rig, rel: &str) {
    if let Some((parent, _)) = rel.rsplit_once('/') {
        rig.mkdir(Left, parent).await;
    }
    symlink("no/such/target", rig.native(Left, rel)).expect("a broken link");
}

fn completed(events: &CollectorEventSink) -> (usize, usize) {
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "the run stopped: {:?}",
        events.errors.lock_ignore_poison()
    );
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one terminal event");
    (complete[0].files_processed, complete[0].files_skipped)
}

fn left_out(events: &CollectorEventSink, path: &cmdr_fs::app_path::AppPath) {
    assert_eq!(
        verdict_for(events, path),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::BrokenLink))),
        "{path:?} in {:?}",
        verdicts(events)
    );
}

/// `rel` copied into the place a type replacement clears.
async fn copy_into_replacement(rig: &Rig, rel: &str, key: &str) -> SyncStep {
    SyncStep::Copy {
        from: Left,
        rel_path: rel.into(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, rel).await,
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: Some(key.into()),
    }
}

/// As steps of their own, two levels down included, and inside a folder that
/// copies as one step: the batches after the link's still run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_is_left_out_and_every_later_folder_still_copies() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "a.txt", b"a").await;
    rig.file(Left, "one/two/b.txt", b"b").await;
    rig.file(Left, "whole/deep/c.txt", b"c").await;
    rig.file(Left, "zz/d.txt", b"d").await;
    broken_link(&rig, "gone").await;
    broken_link(&rig, "one/two/gone").await;
    broken_link(&rig, "whole/deep/gone").await;
    let mut steps = Vec::new();
    for rel in ["gone", "a.txt", "one/two/gone", "one/two/b.txt", "whole", "zz/d.txt"] {
        steps.push(rig.copy(Left, rel, false).await);
    }

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events).1, 3, "each link is one skipped item");
    // The one deep in a folder that copied as a single step counts too, though that
    // step reads as done.
    assert_eq!(reasons(&events), [(SkipReason::BrokenLink, 3)]);
    for (rel, bytes) in [
        ("a.txt", "a"),
        ("one/two/b.txt", "b"),
        ("whole/deep/c.txt", "c"),
        ("zz/d.txt", "d"),
    ] {
        assert_eq!(rig.read(Right, rel).await.as_deref(), Some(bytes.as_bytes()), "{rel}");
    }
    left_out(&events, &rig.path(Left, "gone"));
    left_out(&events, &rig.path(Left, "one/two/gone"));
    assert_eq!(rig.expect(Right, "gone").await, TargetExpectation::Absent);
}

/// A folder that holds nothing but broken links is one skipped step, and each link in it
/// counts once: ❌ never the folder on top of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_of_broken_links_counts_each_link_once() {
    let rig = Rig::local_mem().await;
    broken_link(&rig, "links/one").await;
    broken_link(&rig, "links/two").await;
    let steps = vec![rig.copy(Left, "links", false).await];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events).1, 2);
    left_out(&events, &rig.path(Left, "links"));
    assert_eq!(reasons(&events), [(SkipReason::BrokenLink, 2)]);
}

/// What a sync once copied off the link's target stays when the target is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_from_a_broken_link_keeps_the_file_on_the_other_side() {
    let rig = Rig::local_mem().await;
    broken_link(&rig, "notes.txt").await;
    rig.file(Right, "notes.txt", b"the only copy").await;
    let steps = vec![rig.copy(Left, "notes.txt", true).await];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events).1, 1);
    left_out(&events, &rig.path(Left, "notes.txt"));
    assert_eq!(
        rig.read(Right, "notes.txt").await.as_deref(),
        Some(&b"the only copy"[..])
    );
}

/// The other side holds the folder the link used to lead to. The plan clears it
/// for the link, and nothing would come in its place, so all of it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_a_broken_link_would_replace_stays_whole() {
    let rig = Rig::local_mem().await;
    broken_link(&rig, "photos").await;
    rig.file(Right, "photos/one.jpg", b"one").await;
    rig.file(Right, "extra.txt", b"extra").await;
    let steps = vec![
        in_replacement(
            rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
            "photos",
        ),
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        rig.delete(Right, "extra.txt", SyncDeleteHow::Permanent).await,
        copy_into_replacement(&rig, "photos", "photos").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events), (4, 3));
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"one"[..]));
    assert_eq!(
        rig.read(Right, "extra.txt").await,
        None,
        "the mirror's own delete still runs"
    );
    left_out(&events, &rig.path(Left, "photos"));
    left_out(&events, &rig.path(Right, "photos"));
    left_out(&events, &rig.path(Right, "photos/one.jpg"));
}

/// A folder takes a file's place, and one of the items for it is a broken link:
/// the others arrive, so the replacement goes ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_goes_ahead_when_anything_beside_the_link_arrives() {
    let rig = Rig::local_mem().await;
    broken_link(&rig, "d/gone").await;
    rig.file(Left, "d/real.txt", b"real").await;
    rig.file(Right, "d", b"the old file").await;
    let steps = vec![
        in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
        copy_into_replacement(&rig, "d/gone", "d").await,
        copy_into_replacement(&rig, "d/real.txt", "d").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events), (3, 1));
    assert_eq!(rig.read(Right, "d/real.txt").await.as_deref(), Some(&b"real"[..]));
    left_out(&events, &rig.path(Left, "d/gone"));
}

/// Where the other side holds links, the link could arrive as itself, and a link that leads
/// nowhere is still no trade for a folder (#2388). `dead_link_tests.rs` has the other shapes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_never_replaces_a_folder_where_links_can_be_stored() {
    let rig = Rig::local_mem_with(super::test_support::in_memory("Right").with_links()).await;
    broken_link(&rig, "photos").await;
    rig.file(Right, "photos/one.jpg", b"one").await;
    let steps = vec![
        in_replacement(
            rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
            "photos",
        ),
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        copy_into_replacement(&rig, "photos", "photos").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events), (3, 3));
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"one"[..]));
    left_out(&events, &rig.path(Left, "photos"));
    left_out(&events, &rig.path(Right, "photos"));
    left_out(&events, &rig.path(Right, "photos/one.jpg"));
    assert_eq!(reasons(&events), [(SkipReason::BrokenLink, 3)]);
}

/// A server whose stat follows links (SFTP's) finds nothing at a broken one: the
/// verdict names the link, ❌ never a source that changed or went away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stat_that_follows_links_still_names_the_link() {
    use cmdr_fs::volume::VolumeError;
    let rig = Rig::local_mem().await;
    broken_link(&rig, "gone").await;
    let mut step = rig.copy(Left, "gone", false).await;
    // As the app captures a server's: off the review's listing, which names the link.
    if let SyncStep::Copy { source, .. } = &mut step {
        *source = SourceFingerprint::read_remote(&*rig.left, &rig.path(Left, "gone"))
            .await
            .expect("the listing's row");
    }
    let server = FollowsLinks {
        inner: std::sync::Arc::clone(&rig.left),
    };
    assert!(matches!(
        Volume::get_metadata(&server, &rig.path(Left, "gone")).await,
        Err(VolumeError::NotFound(_))
    ));
    rig.engine
        .volumes()
        .register(&root_volume_id(), std::sync::Arc::new(server));

    let (events, _) = rig.run(vec![step]).await;

    assert_eq!(completed(&events), (1, 1));
    left_out(&events, &rig.path(Left, "gone"));
    assert!(!events.source_items_done.lock_ignore_poison()[0].source_removed);
}

/// A link whose target is there but won't open would stop the copy. It has to stop
/// the run BEFORE the folder it would replace goes, ❌ never after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_cannot_be_read_stops_the_run_before_its_folder_goes() {
    let rig = Rig::local_mem().await;
    // A link to itself: its target can't be told, which is not the same as gone.
    symlink("photos", rig.native(Left, "photos")).expect("a looping link");
    rig.file(Right, "photos/one.jpg", b"one").await;
    let steps = vec![
        in_replacement(
            rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
            "photos",
        ),
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        copy_into_replacement(&rig, "photos", "photos").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(events.errors.lock_ignore_poison().len(), 1, "the run stops and says so");
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"one"[..]));
}

/// A plain file that won't open is the same loss: picked itself, or the first one in the
/// folder that would take a file's place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cannot_be_read_stops_the_run_before_what_it_replaces_goes() {
    use crate::transfer::volume::{FaultyOp, FaultyVolume};
    use cmdr_fs::volume::VolumeError;
    for (unreadable, key, theirs) in [("notes", "notes", "notes/one.jpg"), ("d/a.txt", "d", "d")] {
        let rig = Rig::local_mem().await;
        rig.file(Left, unreadable, b"mine").await;
        rig.file(Right, theirs, b"theirs").await;
        let mut steps = vec![in_replacement(
            rig.delete(Right, theirs, SyncDeleteHow::Permanent).await,
            key,
        )];
        if theirs != key {
            steps.push(in_replacement(
                rig.delete(Right, key, SyncDeleteHow::Permanent).await,
                key,
            ));
        }
        steps.push(copy_into_replacement(&rig, key, key).await);
        let refused = rig.path(Left, unreadable);
        let disk = FollowsLinks {
            inner: std::sync::Arc::clone(&rig.left),
        };
        let source = FaultyVolume::wrapping(std::sync::Arc::new(disk))
            .failing_call_at(
                FaultyOp::OpenReadStream,
                rig.native(Left, unreadable),
                1,
                VolumeError::PermissionDenied {
                    path: refused.wire().into_owned(),
                    raw_os_error: None,
                },
            )
            .arc();
        rig.engine.volumes().register(&root_volume_id(), source.clone());

        let (events, _) = rig.run(steps).await;

        assert!(source.fault_fired(FaultyOp::OpenReadStream), "{key}");
        assert_eq!(events.errors.lock_ignore_poison().len(), 1, "{key}: it says so");
        assert_eq!(rig.read(Right, theirs).await.as_deref(), Some(&b"theirs"[..]), "{key}");
    }
}

/// A link to a folder that's there copies as that folder, so it still replaces what
/// stands on the other side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_a_folder_still_replaces_a_file() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "real/one.jpg", b"one").await;
    symlink("real", rig.native(Left, "photos")).expect("a working link");
    rig.file(Right, "photos", b"the old file").await;
    let steps = vec![
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        copy_into_replacement(&rig, "photos", "photos").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events), (2, 0));
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"one"[..]));
}

/// The folder that takes a file's place copies as ONE step, and holds nothing but
/// broken links: the file would go for an empty folder, so it stays. One real file
/// anywhere in it, or nothing in it at all, and the replacement goes ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_stays_when_the_folder_replacing_it_holds_only_broken_links() {
    for (beside, stays) in [(None, true), (Some("d/deep/real.txt"), false)] {
        let rig = Rig::local_mem().await;
        broken_link(&rig, "d/one").await;
        broken_link(&rig, "d/deep/two").await;
        if let Some(rel) = beside {
            rig.file(Left, rel, b"real").await;
        }
        rig.file(Right, "d", b"the only copy").await;
        let steps = vec![
            in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
            copy_into_replacement(&rig, "d", "d").await,
        ];

        let (events, _) = rig.run(steps).await;

        completed(&events);
        let kept = rig.read(Right, "d").await;
        assert_eq!(kept.is_some(), stays, "beside the links: {beside:?}");
        if stays {
            left_out(&events, &rig.path(Left, "d"));
            left_out(&events, &rig.path(Right, "d"));
        } else {
            assert_eq!(rig.read(Right, "d/deep/real.txt").await.as_deref(), Some(&b"real"[..]));
        }
    }

    let rig = Rig::local_mem().await;
    rig.mkdir(Left, "d").await;
    rig.file(Right, "d", b"the old file").await;
    let steps = vec![
        in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
        copy_into_replacement(&rig, "d", "d").await,
    ];
    let (events, _) = rig.run(steps).await;
    assert_eq!(completed(&events).1, 0, "an empty folder is what the person has there");
}

/// Off a server whose stat follows links, the folder a broken link would have replaced
/// stays for the reason the link does, ❌ never "it changed".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_kept_for_a_servers_broken_link_says_so() {
    let rig = Rig::local_mem().await;
    broken_link(&rig, "photos").await;
    rig.file(Right, "photos/one.jpg", b"one").await;
    let mut copy = copy_into_replacement(&rig, "photos", "photos").await;
    if let SyncStep::Copy { source, .. } = &mut copy {
        *source = SourceFingerprint::read_remote(&*rig.left, &rig.path(Left, "photos"))
            .await
            .expect("the listing's row");
    }
    let steps = vec![
        in_replacement(
            rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
            "photos",
        ),
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        copy,
    ];
    let server = FollowsLinks {
        inner: std::sync::Arc::clone(&rig.left),
    };
    rig.engine
        .volumes()
        .register(&root_volume_id(), std::sync::Arc::new(server));

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events), (3, 3));
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"one"[..]));
    left_out(&events, &rig.path(Left, "photos"));
    left_out(&events, &rig.path(Right, "photos"));
}

/// A link that leads back up its own path lands nothing either, and neither does a link to a
/// folder of broken links, so a folder holding only those never takes the file's place. A share
/// the OS mounted calls the first one a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_stays_when_the_folder_replacing_it_holds_only_links_that_land_nothing() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    for hidden in [None, Some(FolderIds::Kept), Some(FolderIds::MadeUpPerPath)] {
        for real_file in [false, true] {
            let rig = Rig::local_mem().await;
            rig.mkdir(Left, "d").await;
            symlink("..", rig.native(Left, "d/up")).expect("a link back up");
            if hidden.is_none() {
                broken_link(&rig, "elsewhere/gone").await;
                symlink("../elsewhere", rig.native(Left, "d/linked")).expect("a working link");
            }
            // Beside the folder, so only a walk that goes back up finds it.
            rig.file(Left, "beside.txt", b"beside").await;
            if real_file {
                rig.file(Left, "d/real.txt", b"real").await;
            }
            rig.file(Right, "d", b"the only copy").await;
            let _hidden = hidden.map(|ids| hide_links_under(&rig.native(Left, ""), ids));
            let steps = vec![
                in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
                copy_into_replacement(&rig, "d", "d").await,
            ];

            let (events, _) = rig.run(steps).await;

            completed(&events);
            let what = format!("{hidden:?}, with a real file: {real_file}");
            let kept = rig.read(Right, "d").await;
            assert_eq!(kept.is_some(), !real_file, "{what}");
            let landed = rig.read(Right, "d/real.txt").await;
            assert_eq!(landed.is_some(), real_file, "{what}");
            assert_eq!(rig.read(Right, "d/up/beside.txt").await, None, "{what}");
        }
    }
}

/// The same for the replacing entry itself: a link back up its own path would land a copy of
/// everything around it, which nobody picked, so what stands in its place stays. A share the OS
/// mounted calls that link a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_or_folder_stays_when_the_link_replacing_it_leads_back_up() {
    use cmdr_fs::testing::{FolderIds, hide_links_under};
    for (target, hidden) in [
        ("..", None),
        (".", None),
        ("..", Some(FolderIds::Kept)),
        ("..", Some(FolderIds::MadeUpPerPath)),
    ] {
        for replaces_folder in [false, true] {
            let rig = Rig::local_mem().await;
            rig.file(Left, "beside.txt", b"beside").await;
            rig.file(Left, "d/new.txt", b"new").await;
            symlink(target, rig.native(Left, "d/up")).expect("a link back up");
            let only_copy = if replaces_folder { "d/up/only.txt" } else { "d/up" };
            rig.file(Right, only_copy, b"the only copy").await;
            let _hidden = hidden.map(|ids| hide_links_under(&rig.native(Left, ""), ids));
            let steps = vec![
                in_replacement(rig.delete(Right, only_copy, SyncDeleteHow::Permanent).await, "d/up"),
                copy_into_replacement(&rig, "d/up", "d/up").await,
                rig.copy(Left, "d/new.txt", false).await,
            ];

            let (events, _) = rig.run(steps).await;

            completed(&events);
            let what = format!("a link to {target}, hidden: {hidden:?}, replacing a folder: {replaces_folder}");
            assert_eq!(
                rig.read(Right, only_copy).await.as_deref(),
                Some(&b"the only copy"[..]),
                "{what}"
            );
            assert_eq!(rig.read(Right, "d/up/beside.txt").await, None, "{what}");
            assert_eq!(
                rig.read(Right, "d/new.txt").await.as_deref(),
                Some(&b"new"[..]),
                "{what}"
            );
            assert_eq!(
                verdict_for(&events, &rig.path(Left, "d/up")),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::NoContent))),
                "{what}"
            );
        }
    }
}

/// The same on a server that names no nodes (SFTP), where the link is asked where it leads by
/// path: as the replacing entry, and as all there is in the folder that replaces. A link to
/// another folder still replaces, and beside other items a loop never stops the run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_names_no_nodes_loses_nothing_to_a_link_back_up_either() {
    for (target, key, stays) in [
        ("..", "d/up", true),
        ("..", "d", true),
        (".", "d/up", true),
        ("../elsewhere", "d/up", false),
        ("../elsewhere", "d", false),
    ] {
        let rig = Rig::local_mem().await;
        rig.file(Left, "beside.txt", b"beside").await;
        rig.file(Left, "elsewhere/real.txt", b"real").await;
        rig.mkdir(Left, "d").await;
        symlink(target, rig.native(Left, "d/up")).expect("a link");
        symlink("..", rig.native(Left, "elsewhere/loop")).expect("a link back up");
        rig.file(Right, key, b"the only copy").await;
        let steps = vec![
            in_replacement(rig.delete(Right, key, SyncDeleteHow::Permanent).await, key),
            copy_into_replacement(&rig, key, key).await,
            rig.copy(Left, "elsewhere", false).await,
        ];
        let server = NamesNoNodes {
            inner: std::sync::Arc::clone(&rig.left),
        };
        rig.engine
            .volumes()
            .register(&root_volume_id(), std::sync::Arc::new(server));

        let (events, _) = rig.run(steps).await;

        completed(&events);
        let what = format!("{key}, through a link to {target}");
        assert_eq!(rig.read(Right, key).await.is_some(), stays, "{what}");
        let landed = rig.read(Right, "d/up/real.txt").await;
        assert_eq!(landed.is_some(), !stays, "{what}");
        assert!(rig.read(Right, "elsewhere/real.txt").await.is_some(), "{what}");
        assert_eq!(rig.read(Right, "elsewhere/loop/beside.txt").await, None, "{what}");
    }
}

/// The same onto a side that stores links: asked by path, a link back up is still no trade for a
/// file (`dead_link_tests.rs` asks by node).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_servers_link_back_up_never_replaces_a_file_where_links_can_be_stored() {
    for (at, target) in [("x", ".."), ("x", "."), ("x/up", "..")] {
        let rig = both_on_this_machine(true).await;
        rig.mkdir(Left, if at == "x" { "" } else { "x" }).await;
        symlink(target, rig.native(Left, at)).expect("a link back up");
        rig.file(Right, "x", b"the only copy").await;
        let steps = vec![
            in_replacement(rig.delete(Right, "x", SyncDeleteHow::Permanent).await, "x"),
            copy_into_replacement(&rig, "x", "x").await,
        ];
        let server = NamesNoNodes {
            inner: std::sync::Arc::clone(&rig.left),
        };
        rig.engine
            .volumes()
            .register(&root_volume_id(), std::sync::Arc::new(server));

        let (events, _) = rig.run(steps).await;

        let what = format!("{at} -> {target}");
        assert_eq!(completed(&events), (2, 2), "{what}");
        assert_eq!(reasons(&events), [(SkipReason::NoContent, 2)], "{what}");
        assert_eq!(
            rig.read(Right, "x").await.as_deref(),
            Some(&b"the only copy"[..]),
            "{what}"
        );
    }
}

/// `photos` moved to the backup drive, with a link left where it was: the mirror would remove the
/// photos for a link that leads to them. The link may lead to the entry itself, or into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_link_leads_to_never_goes_to_make_room_for_the_link() {
    for apart in [false, true] {
        for (target, only_copy) in [("x", "x"), ("x", "x/in/one.jpg"), ("x/in", "x/in/one.jpg")] {
            let rig = both_on_this_machine(apart).await;
            rig.file(Right, only_copy, b"the only copy").await;
            symlink(rig.native(Right, target), rig.native(Left, "x")).expect("a link to the other side");
            let mut steps = Vec::new();
            for rel in ["x/in/one.jpg", "x/in", "x"] {
                if only_copy.starts_with(rel) {
                    steps.push(in_replacement(
                        rig.delete(Right, rel, SyncDeleteHow::Permanent).await,
                        "x",
                    ));
                }
            }
            steps.push(copy_into_replacement(&rig, "x", "x").await);

            let (events, _) = rig.run(steps).await;

            completed(&events);
            let what = format!("a link to {target}, volumes apart: {apart}");
            assert_eq!(
                rig.read(Right, only_copy).await.as_deref(),
                Some(&b"the only copy"[..]),
                "{what}"
            );
            assert_eq!(
                verdict_for(&events, &rig.path(Left, "x")),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::LinkToDestination))),
                "{what}"
            );
        }
    }
}

/// The same link over the file itself, which an ordinary overwriting step would replace (#2436): both
/// stay, and the run says why, ❌ never that something changed since the comparison.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_never_overwrites_the_file_it_leads_to() {
    for apart in [false, true] {
        let rig = both_on_this_machine(apart).await;
        rig.file(Right, "photo.jpg", b"the only copy").await;
        rig.file(Left, "other.jpg", b"other").await;
        symlink(rig.native(Right, "photo.jpg"), rig.native(Left, "photo.jpg")).expect("a link to the other side");
        let steps = vec![
            rig.copy(Left, "photo.jpg", true).await,
            rig.copy(Left, "other.jpg", false).await,
        ];

        let (events, _) = rig.run(steps).await;

        let what = format!("volumes apart: {apart}");
        assert_eq!(completed(&events), (2, 1), "{what}");
        assert_eq!(
            rig.read(Right, "photo.jpg").await.as_deref(),
            Some(&b"the only copy"[..]),
            "{what}"
        );
        assert!(!rig.native(Right, "photo.jpg").is_symlink(), "{what}");
        assert_eq!(
            verdict_for(&events, &rig.path(Left, "photo.jpg")),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::LinkToDestination))),
            "{what}"
        );
        assert_eq!(reasons(&events), [(SkipReason::LinkToDestination, 1)], "{what}");
    }
}

/// A link to the folder that holds the replaced entry leads back up its own path once it stands
/// there, so the entry stays. A link to anything else on the other side replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_the_other_sides_folder_replaces_only_where_nothing_is_lost() {
    for (target, apart, stays) in [
        ("", false, true),
        ("", true, true),
        ("other", false, false),
        ("other", true, false),
        // Only the whole name counts.
        ("x-ray", false, false),
    ] {
        let rig = both_on_this_machine(apart).await;
        rig.file(Right, "x", b"the old file").await;
        rig.file(Right, "other/real.txt", b"real").await;
        rig.file(Right, "x-ray/real.txt", b"real").await;
        symlink(rig.native(Right, target), rig.native(Left, "x")).expect("a link to the other side");
        let steps = vec![
            in_replacement(rig.delete(Right, "x", SyncDeleteHow::Permanent).await, "x"),
            copy_into_replacement(&rig, "x", "x").await,
        ];

        let (events, _) = rig.run(steps).await;

        completed(&events);
        let what = format!("a link to {target:?}, volumes apart: {apart}");
        assert_eq!(rig.read(Right, "x").await.is_some(), stays, "{what}");
        if !target.is_empty() {
            assert!(rig.read(Right, "x/real.txt").await.is_some(), "{what}");
        }
    }
}

/// The link's text may spell the place another way than the disk does.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_spells_the_place_in_another_case_or_form_is_still_told() {
    for (name, spelled) in [("Photos", "pHOTOS"), ("caf\u{e9}", "cafe\u{301}")] {
        let rig = both_on_this_machine(false).await;
        rig.file(Right, name, b"the only copy").await;
        symlink(rig.native(Right, spelled), rig.native(Left, name)).expect("a link to the other side");
        let steps = vec![
            in_replacement(rig.delete(Right, name, SyncDeleteHow::Permanent).await, name),
            copy_into_replacement(&rig, name, name).await,
        ];

        let (events, _) = rig.run(steps).await;

        completed(&events);
        assert!(rig.read(Right, name).await.is_some(), "{name} through {spelled}");
    }
}

/// A root reached through a link is the folder the link leads to: one inside the other side is
/// refused, or the mirror would remove the files it's copying.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_that_is_a_link_into_the_other_side_is_refused() {
    for apart in [false, true] {
        let mut rig = both_on_this_machine(apart).await;
        rig.file(Right, "sub/a.txt", b"the only copy").await;
        symlink(rig.native(Right, "sub"), rig.native(Left, "way-in")).expect("a link to the other side");
        rig.left_root = rig.path(Left, "way-in");
        let steps = vec![
            rig.delete(Right, "sub/a.txt", SyncDeleteHow::Permanent).await,
            rig.copy(Left, "a.txt", false).await,
        ];
        let events = std::sync::Arc::new(CollectorEventSink::new());

        let started = rig
            .engine
            .start_sync(
                std::sync::Arc::clone(&events) as _,
                rig.plan(steps),
                cmdr_operation_log::types::Initiator::User,
            )
            .await;

        assert!(
            matches!(started, Err(WriteOperationError::DestinationInsideSource { .. })),
            "volumes apart: {apart}"
        );
    }
}

mod names_no_place {
    //! A server that follows its links and names only the node at the end (SMB, NFS).
    use std::sync::Arc;

    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::volume::{EntryKind, RealPath, Volume, VolumeError};

    pub(super) struct NamesNoPlace {
        pub(super) inner: Arc<dyn Volume>,
        /// The connection goes right when it's asked what's a link.
        pub(super) drops: bool,
    }

    crate::forward_volume_methods!(impl Volume for NamesNoPlace, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn resolved_path<'a>(
            &'a self,
            _path: &'a AppPath,
        ) -> std::pin::Pin<Box<dyn Future<Output = RealPath> + Send + 'a>> {
            Box::pin(async { RealPath::CantSay })
        }
        fn entry_kind<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> std::pin::Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                match self.drops {
                    true => Err(VolumeError::DeviceDisconnected("the server is gone".into())),
                    false => self.inner.entry_kind(path).await,
                }
            })
        }
    });
}

/// The same on a drive that can't say where a link leads, only which node it reaches. A link to the
/// other root is told by its node, and one that may lead deeper stops a run that removes anything.
/// Two plain folders, or a run that only copies, still start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_through_a_link_is_told_by_its_node_where_no_place_is_named() {
    for (left, target, removes, stopped) in [
        ("way-in", "", false, true),
        ("way-in", "", true, true),
        ("way-in", "sub", true, true),
        ("way-in/deep", "sub", true, true),
        ("way-in", "sub", false, false),
        ("plain", "sub", true, false),
    ] {
        let mut rig = both_on_this_machine(false).await;
        // Where the roots really are: macOS's temp folder is under `/var`, a link of its own.
        for root in [&mut rig.left_root, &mut rig.right_root] {
            if let cmdr_fs::volume::RealPath::At(real) = rig.left.resolved_path(root).await {
                *root = real;
            }
        }
        rig.file(Right, "sub/deep/a.txt", b"the only copy").await;
        rig.mkdir(Left, "plain").await;
        symlink(rig.native(Right, target), rig.native(Left, "way-in")).expect("a link to the other side");
        let drive: std::sync::Arc<dyn Volume> = std::sync::Arc::new(names_no_place::NamesNoPlace {
            inner: std::sync::Arc::clone(&rig.left),
            drops: false,
        });
        rig.engine.volumes().register(&test_volume_id("root"), drive);
        let steps = vec![match removes {
            true => rig.delete(Right, "sub/deep/a.txt", SyncDeleteHow::Permanent).await,
            false => rig.copy(Right, "sub/deep/a.txt", false).await,
        }];
        rig.left_root = rig.path(Left, left);

        let started = rig
            .engine
            .start_sync(
                std::sync::Arc::new(CollectorEventSink::new()),
                rig.plan(steps),
                cmdr_operation_log::types::Initiator::User,
            )
            .await;

        let refused = matches!(started, Err(WriteOperationError::DestinationInsideSource { .. }));
        assert_eq!(
            refused, stopped,
            "{left}, a link to {target:?}, removes: {removes}: {started:?}"
        );
    }
}

/// A connection that goes while the start asks whether a root lies behind a link says nothing about
/// links: the run doesn't start on it, and says that the connection went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_lost_while_looking_for_links_starts_nothing() {
    let mut rig = both_on_this_machine(false).await;
    rig.file(Right, "sub/deep/a.txt", b"the only copy").await;
    symlink(rig.native(Right, "sub"), rig.native(Left, "way-in")).expect("a link to the other side");
    let steps = vec![rig.delete(Right, "sub/deep/a.txt", SyncDeleteHow::Permanent).await];
    let drive: std::sync::Arc<dyn Volume> = std::sync::Arc::new(names_no_place::NamesNoPlace {
        inner: std::sync::Arc::clone(&rig.left),
        drops: true,
    });
    rig.engine.volumes().register(&test_volume_id("root"), drive);
    rig.left_root = rig.path(Left, "way-in");

    let started = rig
        .engine
        .start_sync(
            std::sync::Arc::new(CollectorEventSink::new()),
            rig.plan(steps),
            cmdr_operation_log::types::Initiator::User,
        )
        .await;

    assert!(
        matches!(started, Err(WriteOperationError::DeviceDisconnected { .. })),
        "got {started:?}"
    );
}

/// A stick, which claims links through its backend and refuses each one.
async fn onto_a_stick() -> Rig {
    Rig::local_mem_with(super::test_support::in_memory("Stick").with_links_refused()).await
}

/// A working link on its way to a drive that can't hold links (#1843): left out and counted,
/// as a copy leaves it out, ❌ never the file or folder it leads to under its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_cannot_hold_links_gets_everything_but_them() {
    let rig = onto_a_stick().await;
    rig.file(Left, "real/one.jpg", b"one").await;
    rig.file(Left, "whole/deep/c.txt", b"c").await;
    symlink("real", rig.native(Left, "photos")).expect("a working link");
    symlink("c.txt", rig.native(Left, "whole/deep/link")).expect("a working link");
    let mut steps = Vec::new();
    for rel in ["photos", "real", "whole"] {
        steps.push(rig.copy(Left, rel, false).await);
    }

    let (events, _) = rig.run(steps).await;

    assert_eq!(completed(&events).1, 2);
    assert_eq!(reasons(&events), [(SkipReason::LinkNotHeld, 2)]);
    assert_eq!(rig.read(Right, "real/one.jpg").await.as_deref(), Some(&b"one"[..]));
    assert_eq!(rig.read(Right, "whole/deep/c.txt").await.as_deref(), Some(&b"c"[..]));
    for link in ["photos", "whole/deep/link"] {
        assert_eq!(rig.expect(Right, link).await, TargetExpectation::Absent, "{link}");
    }
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "photos")),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::LinkNotHeld)))
    );
}

/// ❗ What an earlier sync put where the link is stays: the run's deletes come before its
/// copies, and this copy would land nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_the_drive_cannot_hold_never_clears_what_stands_at_its_name() {
    let rig = onto_a_stick().await;
    rig.file(Left, "real/one.jpg", b"one").await;
    symlink("real", rig.native(Left, "photos")).expect("a working link");
    rig.file(Right, "photos/one.jpg", b"theirs").await;
    let steps = vec![
        in_replacement(
            rig.delete(Right, "photos/one.jpg", SyncDeleteHow::Permanent).await,
            "photos",
        ),
        in_replacement(rig.delete(Right, "photos", SyncDeleteHow::Permanent).await, "photos"),
        copy_into_replacement(&rig, "photos", "photos").await,
    ];

    let (events, _) = rig.run(steps).await;

    assert!(events.errors.lock_ignore_poison().is_empty());
    assert_eq!(rig.read(Right, "photos/one.jpg").await.as_deref(), Some(&b"theirs"[..]));
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "photos")),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::LinkNotHeld)))
    );
}

/// The local disk, holding no links: a real stick under a driver that has none (Linux, Windows).
struct HoldsNoLinks {
    inner: std::sync::Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for HoldsNoLinks, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn create_symlink<'a>(
        &'a self,
        _path: &'a cmdr_fs::app_path::AppPath,
        _target: &'a std::path::Path,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
});

/// A mirror onto a really mounted stick (`CMDR_STICK_MOUNT`) that holds what an earlier run copied
/// through two links, a folder's and a file's. Where the drive holds no links, all of it stays,
/// byte for byte, and both are counted. macOS's drivers do hold them, so there the links land, and
/// what they lead to is still where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a mounted stick, named in CMDR_STICK_MOUNT"]
async fn a_mirror_onto_a_real_stick_keeps_what_an_earlier_run_copied_through_a_link() {
    let mount = std::env::var_os("CMDR_STICK_MOUNT").expect("CMDR_STICK_MOUNT names a mounted stick");
    let holds_links = [false].into_iter().chain(cfg!(target_os = "macos").then_some(true));
    for holds_links in holds_links {
        let stick = cmdr_fs::testing::TestDir::new_in("mirror_links", std::path::Path::new(&mount));
        let mut rig = Rig::local_mem().await;
        let disk = crate::host::testing::scratch_disk_root();
        rig.right = if holds_links {
            disk
        } else {
            std::sync::Arc::new(HoldsNoLinks { inner: disk })
        };
        rig.engine
            .volumes()
            .register(&test_volume_id("right"), std::sync::Arc::clone(&rig.right));
        rig.right_root = crate::testing::app_path_of(&stick);
        rig.file(Left, "real/deep/one.jpg", b"one").await;
        rig.file(Left, "notes.txt", b"notes").await;
        symlink("real", rig.native(Left, "photos")).expect("a folder link");
        symlink("notes.txt", rig.native(Left, "shortcut")).expect("a file link");
        rig.file(Right, "photos/deep/one.jpg", b"one").await;
        rig.file(Right, "shortcut", b"notes").await;
        rig.file(Right, "gone-from-the-left.txt", b"extra").await;

        let mut steps = Vec::new();
        for (rel, unit) in [
            ("photos/deep/one.jpg", Some("photos")),
            ("photos/deep", Some("photos")),
            ("photos", Some("photos")),
            ("shortcut", Some("shortcut")),
            ("gone-from-the-left.txt", None),
        ] {
            let step = rig.delete(Right, rel, SyncDeleteHow::Permanent).await;
            steps.push(match unit {
                Some(key) => in_replacement(step, key),
                None => step,
            });
        }
        for link in ["photos", "shortcut"] {
            steps.push(copy_into_replacement(&rig, link, link).await);
        }
        for rel in ["real", "notes.txt"] {
            steps.push(rig.copy(Left, rel, false).await);
        }

        let (events, _) = rig.run(steps).await;

        completed(&events);
        let what = format!("the drive holds links: {holds_links}");
        let one = rig.read(Right, "photos/deep/one.jpg").await;
        assert_eq!(one.as_deref(), Some(&b"one"[..]), "{what}");
        assert_eq!(
            rig.read(Right, "shortcut").await.as_deref(),
            Some(&b"notes"[..]),
            "{what}"
        );
        assert_eq!(rig.read(Right, "real/deep/one.jpg").await.as_deref(), Some(&b"one"[..]));
        assert_eq!(
            rig.expect(Right, "gone-from-the-left.txt").await,
            TargetExpectation::Absent,
            "a file the left never had still goes"
        );
        for link in ["photos", "shortcut"] {
            assert_eq!(rig.native(Right, link).is_symlink(), holds_links, "{what}: {link}");
            assert!(rig.native(Left, link).is_symlink(), "{what}: {link}");
            let (outcome, reason) = verdict_for(&events, &rig.path(Left, link)).expect("a verdict");
            if holds_links {
                assert_eq!((outcome, reason), (SourceItemOutcome::Done, None), "{what}: {link}");
            } else {
                assert_eq!(
                    (outcome, reason),
                    (SourceItemOutcome::Skipped, Some(SkipReason::LinkNotHeld)),
                    "{what}: {link}"
                );
            }
        }
    }
}
