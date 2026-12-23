//! A link whose target is gone in a synchronize run (#2287): it's left out and
//! counted, everything else arrives, and it never costs what stands on the other
//! side, though a mirror's deletes run before its copies.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::symlink;
use cmdr_operation_log::types::SkipReason;

use super::test_support::{Rig, in_replacement, reasons, verdict_for, verdicts};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::source_binding::SourceFingerprint;
use crate::target_binding::TargetExpectation;
use crate::transfer::volume::follows_links_test_support::FollowsLinks;
use crate::types::SourceItemOutcome;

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

/// Where the other side holds links, the link itself arrives, broken as it is,
/// so the replacement goes ahead there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_still_replaces_a_folder_where_links_can_be_stored() {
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

    assert_eq!(completed(&events), (3, 0));
    assert_eq!(
        rig.right
            .read_link_target(&rig.path(Right, "photos"))
            .await
            .expect("readable"),
        Some(std::path::PathBuf::from("no/such/target"))
    );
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
        cmdr_fs::volume::Volume::get_metadata(&server, &rig.path(Left, "gone")).await,
        Err(VolumeError::NotFound(_))
    ));
    rig.engine.volumes().register("root", std::sync::Arc::new(server));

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
        rig.engine.volumes().register("root", source.clone());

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
    rig.engine.volumes().register("root", std::sync::Arc::new(server));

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
