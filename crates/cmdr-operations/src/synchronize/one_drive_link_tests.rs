//! A synchronize between two folders on one drive keeps a link a link (#2338): it arrives holding
//! what it held, whatever it leads to, and nothing behind it is read, written, or removed.
//!
//! `broken_link_tests.rs` and `dead_link_tests.rs` hold what a link may replace. The second
//! comparison, which finds nothing left to do, is the app's
//! (`apps/desktop/src-tauri/src/sync/one_drive_link_test.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::symlink;
use cmdr_fs::volume::{SpaceInfo, Volume, VolumeError, root_volume_id};
use cmdr_operation_log::types::Initiator;

use super::test_support::{Rig, both_on_this_machine, in_replacement, reasons};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;

use SyncSide::{Left, Right};

fn completed(events: &CollectorEventSink, what: &str) {
    let errors = events.errors.lock_ignore_poison();
    assert!(errors.is_empty(), "{what}: the run stopped: {errors:?}");
    assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
}

/// What the link at `rel` on the right holds, `None` when no link is there.
fn target_on_the_right(rig: &Rig, rel: &str) -> Option<PathBuf> {
    std::fs::read_link(rig.native(Right, rel)).ok()
}

/// `rel` copied into the place the replacement at `rel` empties.
async fn copy_into_place(rig: &Rig, rel: &str) -> SyncStep {
    let mut step = in_replacement(rig.copy(Left, rel, false).await, rel);
    if let SyncStep::Copy { target, .. } = &mut step {
        *target = TargetExpectation::Absent;
    }
    step
}

/// To a file, to a folder, and to nowhere, each as a step of its own and inside a folder that
/// copies as one step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_link_arrives_as_the_link_it_is() {
    let rig = both_on_this_machine(false).await;
    rig.file(Left, "real/one.jpg", b"one").await;
    rig.mkdir(Left, "whole").await;
    let links = [
        ("to-file", "real/one.jpg"),
        ("to-folder", "real"),
        ("to-nowhere", "no-such-target"),
        ("whole/to-file", "one.jpg"),
        ("whole/to-folder", "deep"),
        ("whole/to-nowhere", "no-such-target"),
    ];
    rig.file(Left, "whole/one.jpg", b"one").await;
    rig.file(Left, "whole/deep/two.jpg", b"two").await;
    for (rel, target) in links {
        symlink(target, rig.native(Left, rel)).expect("a link");
    }
    let mut steps = Vec::new();
    for rel in ["to-file", "to-folder", "to-nowhere", "whole", "real"] {
        steps.push(rig.copy(Left, rel, false).await);
    }

    let (events, _) = rig.run(steps).await;

    completed(&events, "links");
    assert_eq!(reasons(&events), [], "nothing is left out");
    for (rel, target) in links {
        assert_eq!(target_on_the_right(&rig, rel), Some(PathBuf::from(target)), "{rel}");
    }
    assert_eq!(
        rig.read(Right, "whole/deep/two.jpg").await.as_deref(),
        Some(&b"two"[..])
    );
}

/// ❗ A mirror puts a link in a folder's place. What the folder held goes where the person's
/// settings say, and never through the link: what the link leads to keeps a file of the same name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_a_link_replaces_goes_where_the_settings_say() {
    let dated = ".cmdr-sync/deleted/2026-12-27 120000";
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: dated.into(),
    };
    for how in [SyncDeleteHow::Permanent, aside.clone()] {
        let what = format!("{how:?}");
        let rig = both_on_this_machine(false).await;
        rig.file(Left, "real/one.jpg", b"behind the link").await;
        symlink(rig.native(Left, "real"), rig.native(Left, "photos")).expect("a link");
        rig.file(Right, "photos/one.jpg", b"the old one").await;
        let steps = vec![
            in_replacement(rig.delete(Right, "photos/one.jpg", how.clone()).await, "photos"),
            in_replacement(rig.delete(Right, "photos", how.clone()).await, "photos"),
            copy_into_place(&rig, "photos").await,
        ];

        let (events, _) = rig.run(steps).await;

        completed(&events, &what);
        assert_eq!(
            target_on_the_right(&rig, "photos"),
            Some(rig.native(Left, "real")),
            "{what}"
        );
        assert_eq!(
            rig.read(Left, "real/one.jpg").await.as_deref(),
            Some(&b"behind the link"[..]),
            "{what}"
        );
        let kept = rig.read(Right, &format!("{dated}/photos/one.jpg")).await;
        let expected = (how == aside).then_some(&b"the old one"[..]);
        assert_eq!(kept.as_deref(), expected, "{what}");
    }
}

/// ❗ A link to a folder that holds both sides, and one to the other side itself: each is one link,
/// ❌ never a copy of everything around the sync into the sync.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_a_folder_holding_the_sync_is_one_link() {
    let rig = both_on_this_machine(false).await;
    let around = rig.native(Left, "").parent().expect("a scratch folder").to_owned();
    std::fs::write(around.join("beside.txt"), b"beside").expect("a file beside the two sides");
    rig.mkdir(Left, "in").await;
    let links = [
        ("around", around.clone()),
        ("in/around", around),
        ("up", PathBuf::from("..")),
        ("other-side", rig.native(Right, "")),
    ];
    for (rel, target) in &links {
        symlink(target, rig.native(Left, rel)).expect("a link");
    }
    let mut steps = Vec::new();
    for rel in ["around", "in", "up", "other-side"] {
        steps.push(rig.copy(Left, rel, false).await);
    }

    let (events, _) = rig.run(steps).await;

    completed(&events, "links around the sync");
    for (rel, target) in &links {
        let stored = target_on_the_right(&rig, rel);
        assert_eq!(stored.as_ref(), Some(target), "{rel}");
    }
}

/// ❗ Undo takes the link and nothing behind it, and brings back the folder it replaced. A link that
/// leads elsewhere by then is somebody's, and stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_takes_the_links_and_nothing_behind_them() {
    let rig = both_on_this_machine(false).await;
    rig.file(Left, "real/one.jpg", b"behind the link").await;
    for rel in ["photos", "plain", "changed"] {
        symlink(rig.native(Left, "real"), rig.native(Left, rel)).expect("a link");
    }
    rig.file(Right, "photos/one.jpg", b"the old one").await;
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-27 120000".into(),
    };
    let steps = vec![
        in_replacement(rig.delete(Right, "photos/one.jpg", aside.clone()).await, "photos"),
        in_replacement(rig.delete(Right, "photos", aside).await, "photos"),
        copy_into_place(&rig, "photos").await,
        rig.copy(Left, "plain", false).await,
        rig.copy(Left, "changed", false).await,
    ];
    let (events, started) = rig.run(steps).await;
    completed(&events, "the run");
    let changed = rig.native(Right, "changed");
    std::fs::remove_file(&changed).expect("the link landed");
    symlink("somewhere-else", &changed).expect("somebody's link");
    rig.log.writer().flush_blocking().expect("the journal flushes");

    let undoing = Arc::new(CollectorEventSink::new());
    let undo = rig
        .engine
        .undo_operations(&started.part_operation_ids, Initiator::User, undoing as _)
        .await;

    assert_eq!(target_on_the_right(&rig, "plain"), None, "{undo:?}");
    assert_eq!(target_on_the_right(&rig, "photos"), None, "{undo:?}");
    assert_eq!(
        target_on_the_right(&rig, "changed"),
        Some(PathBuf::from("somewhere-else")),
        "{undo:?}"
    );
    assert_eq!(
        rig.read(Right, "photos/one.jpg").await.as_deref(),
        Some(&b"the old one"[..]),
        "{undo:?}"
    );
    assert_eq!(
        rig.read(Left, "real/one.jpg").await.as_deref(),
        Some(&b"behind the link"[..]),
        "{undo:?}"
    );
}

/// ❗ A link that stays in a replaced folder's place keeps the folder's files set aside: the undo
/// ❌ never brings one home through it, into the folder the link leads to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_brings_nothing_home_through_a_link_that_stays() {
    let rig = both_on_this_machine(false).await;
    rig.mkdir(Left, "real").await;
    rig.mkdir(Left, "elsewhere").await;
    symlink(rig.native(Left, "real"), rig.native(Left, "photos")).expect("a link");
    rig.file(Right, "photos/one.jpg", b"the old one").await;
    let dated = ".cmdr-sync/deleted/2026-12-27 120000";
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: dated.into(),
    };
    let steps = vec![
        in_replacement(rig.delete(Right, "photos/one.jpg", aside.clone()).await, "photos"),
        in_replacement(rig.delete(Right, "photos", aside).await, "photos"),
        copy_into_place(&rig, "photos").await,
    ];
    let (events, started) = rig.run(steps).await;
    completed(&events, "the run");
    let photos = rig.native(Right, "photos");
    std::fs::remove_file(&photos).expect("the link landed");
    symlink(rig.native(Left, "elsewhere"), &photos).expect("somebody's link");
    rig.log.writer().flush_blocking().expect("the journal flushes");

    let undoing = Arc::new(CollectorEventSink::new());
    let undo = rig
        .engine
        .undo_operations(&started.part_operation_ids, Initiator::User, undoing as _)
        .await;

    assert_eq!(rig.read(Left, "elsewhere/one.jpg").await, None, "{undo:?}");
    assert_eq!(rig.read(Left, "real/one.jpg").await, None, "{undo:?}");
    assert_eq!(
        rig.read(Right, &format!("{dated}/photos/one.jpg")).await.as_deref(),
        Some(&b"the old one"[..]),
        "{undo:?}"
    );
    assert_eq!(undo.skipped, 2, "the link and the file: {undo:?}");
}

/// A link the sync itself went through (a folder kept on another drive) is the way home for what it
/// set aside, however the link is dated: the file was found through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_goes_home_through_the_link_the_sync_went_through() {
    for dated in ["202001010000", "203501010000"] {
        let mut rig = both_on_this_machine(false).await;
        rig.file(Right, "in/x.txt", b"set aside").await;
        let link = rig.native(Left, "").parent().expect("a scratch folder").join("way");
        symlink(rig.native(Right, ""), &link).expect("a link to the right side");
        let touched = std::process::Command::new("touch")
            .args(["-h", "-t", dated])
            .arg(&link)
            .status()
            .expect("touch runs");
        assert!(touched.success(), "the link itself is dated");
        rig.right_root = crate::testing::app_path_of(&link);
        let aside = SyncDeleteHow::MoveAside {
            folder_rel_path: ".cmdr-sync/deleted/2026-12-27 120000".into(),
        };
        let (events, started) = rig.run(vec![rig.delete(Right, "in/x.txt", aside).await]).await;
        completed(&events, dated);
        rig.log.writer().flush_blocking().expect("the journal flushes");

        let undoing = Arc::new(CollectorEventSink::new());
        let undo = rig
            .engine
            .undo_operations(&started.part_operation_ids, Initiator::User, undoing as _)
            .await;

        assert_eq!(
            rig.read(Right, "in/x.txt").await.as_deref(),
            Some(&b"set aside"[..]),
            "{dated}: {undo:?}"
        );
    }
}

/// The left's disk with a few bytes of room.
struct NearlyFull {
    inner: Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for NearlyFull, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn get_space_info_at<'a>(
        &'a self,
        _path: &'a cmdr_fs::app_path::AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(SpaceInfo::bounded(1_000_000, 10)) })
    }
});

/// ❗ The room a run needs doesn't count what its links lead to, picked or in a folder, with a
/// delete before them (the run's own check) and without one (each copy's).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_link_leads_to_needs_no_room() {
    for deletes in [false, true] {
        let rig = both_on_this_machine(false).await;
        std::fs::create_dir_all(rig.native(Left, "whole")).expect("a folder");
        let big: AppPathBuf = rig.path(Left, "big/film.mov");
        rig.file(Left, "big/film.mov", &[7; 5_000]).await;
        for rel in ["film", "whole/film"] {
            symlink(crate::testing::std_view(&big), rig.native(Left, rel)).expect("a link");
        }
        symlink(rig.native(Left, "big"), rig.native(Left, "folder")).expect("a link");
        rig.file(Right, "extra.txt", b"x").await;
        let mut steps = Vec::new();
        if deletes {
            steps.push(rig.delete(Right, "extra.txt", SyncDeleteHow::Permanent).await);
        }
        for rel in ["film", "folder", "whole"] {
            steps.push(rig.copy(Left, rel, false).await);
        }
        let disk = NearlyFull {
            inner: Arc::clone(&rig.left),
        };
        rig.engine.volumes().register(&root_volume_id(), Arc::new(disk));

        let (events, _) = rig.run(steps).await;

        let what = format!("with a delete: {deletes}");
        completed(&events, &what);
        for rel in ["film", "folder", "whole/film"] {
            assert!(target_on_the_right(&rig, rel).is_some(), "{what}: {rel}");
        }
    }
}

/// A relative link that leads to another file from the left, and to the very file it would
/// overwrite once it stands on the right: the file stays (#2436's rule, from the link's new place).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_would_lead_to_itself_from_its_new_place_overwrites_nothing() {
    let mut rig = both_on_this_machine(false).await;
    // One level further down than the left, so `..` is another folder there.
    rig.right_root = rig.path(Right, "deep");
    rig.mkdir(Right, "").await;
    let beside = rig.native(Left, "").parent().expect("a scratch folder").join("deep");
    std::fs::create_dir_all(&beside).expect("a folder beside the left one");
    std::fs::write(beside.join("x"), b"another file").expect("a file in it");
    let target: PathBuf = ["..", "deep", "x"].iter().collect();
    symlink(target, rig.native(Left, "x")).expect("a link");
    rig.file(Right, "x", b"the only copy").await;
    let steps = vec![rig.copy(Left, "x", true).await];

    let (events, _) = rig.run(steps).await;

    completed(&events, "a link to itself");
    assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"the only copy"[..]));
    assert_eq!(
        reasons(&events),
        [(cmdr_operation_log::types::SkipReason::LinkToDestination, 1)]
    );
}
