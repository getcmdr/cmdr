//! Synchronizing FROM an archive: the run reads it through the volume that serves its insides, as
//! the comparison did. Through the drive underneath, no entry is there, so every copy read as
//! "changed since the review" and nothing arrived.

use std::path::Path;
use std::sync::Arc;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, build_zip, links_archive, stored};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::{AppPathBuf, RelativeAppPath};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{RoutedKind, Volume};
use cmdr_operation_log::types::Initiator;

use super::test_support::settled;
use super::{SyncRun, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::source_binding::SourceFingerprint;
use crate::target_binding::TargetExpectation;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::types::{SpaceShortfall, WriteOperationError};

/// An archive beside an empty `out/`, both on the disk volume `root`.
pub(super) struct Scene {
    pub(super) dir: TestDir,
    pub(super) engine: TestOperations,
    pub(super) log: TestOperationLog,
    pub(super) archive: Arc<dyn Volume>,
    pub(super) archive_path: AppPathBuf,
}

impl Scene {
    fn new(format: LinksFormat) -> Self {
        let items = [
            LinkItem::File("real.txt", b"hello"),
            LinkItem::Dir("sub"),
            LinkItem::File("sub/two.txt", b"two"),
            LinkItem::Link("to-file", b"real.txt"),
        ];
        Self::holding(format.file_name(), |_| links_archive(format, &items))
    }

    /// The archive `name`, of the bytes `make` answers for the `out/` it's to be synchronized onto.
    pub(super) fn holding(name: &str, make: impl FnOnce(&Path) -> Vec<u8>) -> Self {
        let dir = TestDir::new("sync-from-archive");
        std::fs::create_dir(dir.join("out")).expect("a folder");
        let native = dir.join(name);
        std::fs::write(&native, make(&dir.join("out"))).expect("write the archive");
        let archive_path = app_path_of(&native);

        let log = TestOperationLog::opened("sync-from-archive");
        let engine = TestOperations::journaling_into(&log);
        let disk = crate::host::testing::scratch_disk_root();
        engine.volumes().register("root", Arc::clone(&disk));
        let archive: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
            disk,
            archive_path.clone(),
            format_for_name(name).expect("a known name"),
            VolumeHost::detached(),
        ));
        engine
            .volumes()
            .route(&archive_path, RoutedKind::Archive, Arc::clone(&archive));
        Self {
            dir,
            engine,
            log,
            archive,
            archive_path,
        }
    }

    /// A copy of each of `rels` out of the archive's folder `inside`, as the review saw it.
    pub(super) async fn run(&self, inside: &str, rels: &[&str]) -> SyncRun {
        let join = |root: &AppPathBuf, rel: &str| {
            root.join_relative(RelativeAppPath::new(rel).expect("plain names"))
                .expect("joins")
        };
        let left_root = match inside {
            "" => self.archive_path.clone(),
            folder => join(&self.archive_path, folder),
        };
        let mut steps = Vec::new();
        for rel in rels {
            let source = SourceFingerprint::read_remote(&*self.archive, &join(&left_root, rel)).await;
            steps.push(SyncStep::Copy {
                from: SyncSide::Left,
                rel_path: (*rel).to_string(),
                landing_rel_path: None,
                overwrite: false,
                source: source.expect("an entry of the archive"),
                target: TargetExpectation::Absent,
                size_hint: None,
                replacement: None,
            });
        }
        SyncRun {
            left_volume_id: "root".into(),
            left_root,
            right_volume_id: "root".into(),
            right_root: app_path_of(&self.dir.join("out")),
            steps,
            progress_interval_ms: 0,
            space_shortfall: SpaceShortfall::Refuse,
            accept_hidden_links: false,
        }
    }

    pub(super) async fn settle(&self, run: SyncRun) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        self.engine
            .start_sync(Arc::clone(&events) as _, run, Initiator::User)
            .await
            .expect("the run starts");
        settled(&events).await;
        events
    }

    pub(super) fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join("out").join(rel)).unwrap_or_else(|why| panic!("{rel}: {why}"))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_folders_and_links_arrive_from_an_archive() {
    for format in [
        LinksFormat::Zip,
        LinksFormat::Tar,
        LinksFormat::TarGz,
        LinksFormat::SevenZ,
    ] {
        let scene = Scene::new(format);

        scene.settle(scene.run("", &["real.txt", "sub", "to-file"]).await).await;

        assert_eq!(scene.read("real.txt"), "hello", "{format:?}");
        assert_eq!(scene.read("sub/two.txt"), "two", "{format:?}");
        let link = std::fs::read_link(scene.dir.join("out/to-file")).expect("a link");
        assert_eq!(link, Path::new("real.txt"), "{format:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_inside_an_archive_synchronizes_too() {
    let scene = Scene::new(LinksFormat::Zip);

    scene.settle(scene.run("sub", &["two.txt"]).await).await;

    assert_eq!(scene.read("two.txt"), "two");
}

/// The end of a run says how many files stayed in the archive because no listing shows them, as a
/// copy's does (#2240): the person may be about to delete it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_counts_what_the_archive_couldnt_show() {
    let scene = Scene::holding("some.zip", |_| {
        build_zip(&[
            stored("a.txt", "a"),
            stored("../b.txt", "b"),
            stored("a.txt/c.txt", "c"),
        ])
    });

    let events = scene.settle(scene.run("", &["a.txt"]).await).await;

    assert_eq!(scene.read("a.txt"), "a");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.first().map(|done| done.unlisted_in_archive), Some(2));
}

/// The other way around, the drive underneath would take the writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_writes_into_an_archive_is_refused_whole() {
    let scene = Scene::new(LinksFormat::Zip);
    std::fs::write(scene.dir.join("out/new.txt"), "new").expect("write");
    let source = SourceFingerprint::read_local(&scene.dir.join("out/new.txt")).expect("a local source");
    for inside in ["", "sub"] {
        let mut run = scene.run(inside, &[]).await;
        run.steps.push(SyncStep::Copy {
            from: SyncSide::Right,
            rel_path: "new.txt".into(),
            landing_rel_path: None,
            overwrite: false,
            source: source.clone(),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        });

        let refused = scene
            .engine
            .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
            .await;

        assert!(
            matches!(refused, Err(WriteOperationError::ReadOnlyDevice { .. })),
            "{inside:?}: {refused:?}"
        );
    }
}

/// A server that didn't answer whether the root is an archive: the run stops there, since the
/// drive's answer would read every entry as gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_nobody_could_confirm_is_refused() {
    let scene = Scene::new(LinksFormat::Zip);
    let run = scene.run("sub", &["two.txt"]).await;
    let asked = TestOperations::new();
    asked
        .volumes()
        .register("root", crate::host::testing::scratch_disk_root());
    asked
        .volumes()
        .undecided_route(&scene.archive_path, RoutedKind::Archive);

    let refused = asked
        .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
        .await;

    assert!(
        matches!(refused, Err(WriteOperationError::ConnectionInterrupted { .. })),
        "{refused:?}"
    );
}

/// A mirror onto the folder the archive is in would delete the archive it copies from, also when
/// that folder is reached another way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_never_synchronizes_onto_the_folder_it_is_in() {
    let scene = Scene::new(LinksFormat::Zip);
    let way_around = TestDir::new("sync-from-archive-link");
    std::os::unix::fs::symlink(&*scene.dir, way_around.join("link")).expect("a link");
    for inside in ["", "sub"] {
        for right_root in [app_path_of(&scene.dir), app_path_of(&way_around.join("link"))] {
            let mut run = scene.run(inside, &["two.txt"][..usize::from(inside == "sub")]).await;
            run.right_root = right_root.clone();

            let refused = scene
                .engine
                .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
                .await;

            assert!(
                matches!(refused, Err(WriteOperationError::DestinationInsideSource { .. })),
                "{inside:?} onto {right_root:?}: {refused:?}"
            );
        }
    }
}
