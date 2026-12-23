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
        Some((SourceItemOutcome::Skipped, Some(SkipReason::NoContent))),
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
    assert_eq!(reasons(&events), [(SkipReason::NoContent, 3)]);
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
    assert_eq!(reasons(&events), [(SkipReason::NoContent, 2)]);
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
    let server = follows_links::FollowsLinks {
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

/// The local disk, with a stat that answers for what a link leads to.
mod follows_links {
    use cmdr_fs::app_path::{AppPath, AppPathBuf};
    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::volume::{Presence, Volume, VolumeError};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    pub(super) struct FollowsLinks {
        pub(super) inner: Arc<dyn Volume>,
    }

    crate::forward_volume_methods!(impl Volume for FollowsLinks, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<AppPathBuf> {
            None
        }
        fn get_metadata<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                std::fs::metadata(crate::testing::std_view(path))
                    .map_err(|e| VolumeError::from_io_at(&e, crate::testing::std_view(path)))?;
                self.inner.get_metadata(path).await
            })
        }
        fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
            Box::pin(async move { self.get_metadata(path).await.is_ok() })
        }
        fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
            Box::pin(async move { Presence::of(&self.get_metadata(path).await) })
        }
    });
}
