//! The routes that reach the copy engine more than once in one operation, held to the same bar as
//! one copy (`links_last_attack_tests.rs`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat};
use cmdr_fs::app_path::{AppPathBuf, RelativeAppPath};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{Initiator, SkipReason};

use super::super::folding_disk_test_support::FoldingDisk;
use super::super::links_last_test_support::{Scene, tree};
use crate::event_sinks::CollectorEventSink;
use crate::source_binding::SourceFingerprint;
use crate::testing::TestOperations;
use crate::types::SpaceShortfall;
use crate::{SyncRun, SyncSide, SyncStep, TargetExpectation};
use cmdr_fs::testing::{test_volume_id, wait_until_async};

/// A synchronize run from the archive of `scene` onto `dest`, one step per `rels`: what a review
/// with a child or two left out comes to. Answers each step's name and why it stayed out.
async fn synchronize(scene: &Scene, dest: Arc<dyn Volume>, rels: &[&str]) -> Vec<(String, Option<SkipReason>)> {
    let engine = TestOperations::new();
    let zip = scene.source();
    engine.volumes().register(&test_volume_id("zip"), Arc::clone(&zip));
    engine.volumes().register(&test_volume_id("disk"), Arc::clone(&dest));
    let (left_root, right_root) = (zip.root().to_owned(), crate::testing::app_path_of(Path::new("/")));
    let under = |root: &AppPathBuf, rel: &str| {
        root.join_relative(RelativeAppPath::new(rel).expect("plain names"))
            .expect("joins")
    };
    let mut steps = Vec::new();
    for rel in rels {
        steps.push(SyncStep::Copy {
            from: SyncSide::Left,
            rel_path: (*rel).to_string(),
            landing_rel_path: None,
            overwrite: false,
            source: SourceFingerprint::read_remote(&*zip, &under(&left_root, rel))
                .await
                .expect("a source"),
            target: TargetExpectation::read(&*dest, &under(&right_root, rel))
                .await
                .expect("readable"),
            size_hint: None,
            replacement: None,
        });
    }
    let events = Arc::new(CollectorEventSink::new());
    let run = SyncRun {
        left_volume_id: test_volume_id("zip"),
        left_root,
        right_volume_id: test_volume_id("disk"),
        right_root,
        steps,
        progress_interval_ms: 0,
        space_shortfall: SpaceShortfall::Refuse,
        accept_hidden_links: false,
    };
    engine
        .start_sync(Arc::clone(&events) as _, run, Initiator::User)
        .await
        .expect("the run starts");
    wait_until_async(Duration::from_secs(30), "the run to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let done = events.source_items_done.lock_ignore_poison();
    done.iter()
        .map(|item| {
            let name = item.source_path.rsplit('/').next().expect("a name").to_owned();
            (name, item.skip_reason)
        })
        .collect()
}

/// A run copies one folder's items at a time, and an item whose folder isn't the reviewed one any
/// more stays out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_part_of_a_synchronize_run_lands_in_the_folder_it_was_reviewed_for() {
    for (link, folder) in [("X", "x"), ("\u{e9}", "e\u{301}")] {
        for format in LinksFormat::ALL {
            let file = format!("{folder}/planted");
            let deep = format!("{folder}/sub/planted");
            let items = [
                LinkItem::Link(link, b"../outside"),
                LinkItem::File(&file, b"evil"),
                LinkItem::File(&deep, b"evil"),
            ];
            let scene = Scene::new(format, &items);
            let around = scene.around();
            let dest = Arc::new(FoldingDisk::new(scene.disk()));
            let ended = synchronize(&scene, dest, &[link, &file, &deep]).await;
            assert_eq!(scene.around(), around, "{format:?}: {ended:?}");
            assert_eq!(
                tree(&scene.out("")),
                [(link.to_owned(), Some("../outside".into()))],
                "{format:?}"
            );
            let changed = ("planted".to_owned(), Some(SkipReason::TargetChanged));
            assert_eq!(ended, [(link.to_owned(), None), changed.clone(), changed], "{format:?}");
        }
    }
}
