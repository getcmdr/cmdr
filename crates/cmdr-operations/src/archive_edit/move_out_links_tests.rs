//! Links moved out of a zip: gone from it only once they're links on the disk, and kept
//! in it, whole folder and all, when they can't be made (`transfer/volume/links_last.rs`).
//! Into another archive they never go at all.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, and links read off a real disk.

use std::path::PathBuf;

use super::test_support::*;
use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_archive::{ArchiveFormat, ArchiveVolume, LinkPointsAt};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_operation_log::types::SkipReason;

const APP: &[LinkItem<'_>] = &[
    LinkItem::Link("App/Kit", b"Versions/A/Kit"),
    LinkItem::File("App/Versions/A/Kit", b"the code"),
    LinkItem::Link("App/Versions/Current", b"A"),
    LinkItem::Link("alone", b"../somewhere"),
    LinkItem::File("rest.txt", b"rest"),
];

struct Zip {
    dir: TestDir,
    path: PathBuf,
}

impl Zip {
    fn of(items: &[LinkItem<'_>]) -> Self {
        let dir = TestDir::new("move-links-out");
        let path = dir.join("a.zip");
        std::fs::write(&path, links_archive(LinksFormat::Zip, items)).expect("write the zip");
        std::fs::create_dir(dir.join("out")).expect("mkdir");
        Self { dir, path }
    }

    fn out(&self, path: &str) -> PathBuf {
        self.dir.join("out").join(path)
    }

    fn on_disk(&self) -> Arc<dyn Volume> {
        Arc::new(cmdr_local::LocalPosixVolume::local_folder(
            "dest",
            self.dir.join("out"),
            crate::host::testing::pane_order_host(),
        ))
    }

    /// Moves `picked` out to the root of `dest`, and answers what the completion said.
    async fn move_out(&self, picked: &[&str], dest: Arc<dyn Volume>) -> WriteCompleteEvent {
        self.move_out_answering(picked, dest, None).await
    }

    /// [`Self::move_out`] with the answers an agent's start brings.
    async fn move_out_answering(
        &self,
        picked: &[&str],
        dest: Arc<dyn Volume>,
        answers: Option<crate::types::StartAnswers>,
    ) -> WriteCompleteEvent {
        let engine = TestOperations::new();
        let parent: Arc<dyn Volume> = Arc::new(
            InMemoryVolume::new("parent")
                .with_local_fs_access()
                .with_lane_key(unique_lane_id()),
        );
        let source: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
            parent,
            crate::testing::app_path_of(&self.path),
            ArchiveFormat::Zip,
            VolumeHost::detached(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        engine
            .route_archive_move_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                "root".to_string(),
                source,
                crate::testing::app_paths_of(picked.iter().map(|inner| self.path.join(inner))),
                "dest".to_string(),
                dest,
                crate::testing::app_path_of(Path::new("/")),
                crate::VolumeCopyConfig {
                    progress_interval_ms: 0,
                    answers,
                    ..Default::default()
                },
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("start move-out");
        wait_until_async(Duration::from_secs(20), "the write-complete event", || {
            !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
        })
        .await;
        let complete = events.complete.lock_ignore_poison().pop();
        complete.unwrap_or_else(|| panic!("the move finished: {:?}", events.errors.lock_ignore_poison()))
    }

    /// Where the link at `inner` of the zip points now, or `None` when it's gone.
    async fn target(&self, inner: &str) -> Option<LinkPointsAt> {
        let source: Arc<dyn cmdr_archive::ArchiveByteSource> =
            Arc::new(cmdr_archive::LocalFileSource::open(&self.path).expect("open the zip"));
        let index = cmdr_archive::ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Zip, None).expect("parse");
        let runtime = cmdr_fs::rt::Runtime::current();
        index.get(inner)?;
        index.link_target(inner, source, None, &runtime).await.expect("reads")
    }
}

fn points_at(target: &str) -> Option<LinkPointsAt> {
    Some(LinkPointsAt::Target(target.into()))
}

#[tokio::test]
async fn a_folder_and_a_lone_link_move_out_as_links_and_leave_the_zip() {
    let zip = Zip::of(APP);

    let complete = zip.move_out(&["App", "alone"], zip.on_disk()).await;

    assert_eq!(complete.files_skipped, 0);
    let on_disk = |path: &str| std::fs::read_link(zip.out(path)).ok();
    assert_eq!(on_disk("App/Kit"), Some("Versions/A/Kit".into()));
    assert_eq!(on_disk("App/Versions/Current"), Some("A".into()));
    assert_eq!(on_disk("alone"), Some("../somewhere".into()));
    assert_eq!(std::fs::read(zip.out("App/Kit")).expect("through it"), b"the code");
    for gone in ["App/Kit", "App/Versions/Current", "alone"] {
        assert_eq!(zip.target(gone).await, None, "{gone}");
    }
    assert!(read_entry(&zip.path, "App/Versions/A/Kit").is_none());
    assert_eq!(read_entry(&zip.path, "rest.txt").as_deref(), Some(b"rest".as_slice()));
}

/// What stays in the zip when it's rewritten stays a link.
#[tokio::test]
async fn moving_one_link_out_leaves_the_others_links() {
    let zip = Zip::of(APP);
    zip.move_out(&["alone"], zip.on_disk()).await;
    assert_eq!(std::fs::read_link(zip.out("alone")).ok(), Some("../somewhere".into()));
    assert_eq!(zip.target("alone").await, None);
    assert_eq!(zip.target("App/Kit").await, points_at("Versions/A/Kit"));
}

/// The bug this card is about: a text file at the destination, and the link gone from the
/// zip. Where the destination holds no links, both stay in the zip, and the completion
/// says how many and why.
#[tokio::test]
async fn links_the_destination_cant_hold_stay_in_the_zip() {
    let zip = Zip::of(APP);
    let phone = Arc::new(
        InMemoryVolume::new("phone")
            .with_space_info(10_000_000, 10_000_000)
            .with_lane_key(unique_lane_id()),
    );

    let complete = zip
        .move_out(&["App", "alone", "rest.txt"], Arc::clone(&phone) as _)
        .await;

    assert_eq!(complete.files_skipped, 3);
    let reasons: Vec<_> = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(reasons, [(SkipReason::NoContent, 3)]);
    assert!(!phone.exists(cmdr_fs::app_path!("/alone")).await, "no stand-in");
    assert_eq!(zip.target("alone").await, points_at("../somewhere"));
    assert_eq!(zip.target("App/Kit").await, points_at("Versions/A/Kit"));
    assert_eq!(
        read_entry(&zip.path, "App/Versions/A/Kit").as_deref(),
        Some(b"the code".as_slice()),
        "the folder stays whole, its file too"
    );
    assert!(read_entry(&zip.path, "rest.txt").is_none(), "the rest moved");
}

/// A folder has the link's name at the destination: the link stays in the zip.
#[tokio::test]
async fn a_link_whose_name_a_folder_has_stays_in_the_zip() {
    let zip = Zip::of(APP);
    std::fs::create_dir(zip.out("alone")).expect("mkdir");
    let complete = zip.move_out(&["alone"], zip.on_disk()).await;
    assert_eq!(complete.files_skipped, 1);
    assert!(zip.out("alone").is_dir());
    assert_eq!(zip.target("alone").await, points_at("../somewhere"));
}

/// An agent's move makes no links, as its copy doesn't: what holds one stays in the zip, whole.
#[tokio::test]
async fn an_agents_move_makes_no_links_and_leaves_them_in_the_zip() {
    let zip = Zip::of(APP);
    let answers = crate::types::StartAnswers::skipping_clashes();

    let complete = zip
        .move_out_answering(&["App", "alone", "rest.txt"], zip.on_disk(), Some(answers))
        .await;

    assert_eq!(complete.files_skipped, 3);
    for link in ["App/Kit", "App/Versions/Current", "alone"] {
        assert!(zip.out(link).symlink_metadata().is_err(), "{link}");
    }
    assert_eq!(zip.target("alone").await, points_at("../somewhere"));
    assert_eq!(zip.target("App/Kit").await, points_at("Versions/A/Kit"));
    assert!(
        read_entry(&zip.path, "App/Versions/A/Kit").is_some(),
        "its folder stays whole"
    );
    assert!(read_entry(&zip.path, "rest.txt").is_none(), "the rest moved");
}

/// Into another archive no link is made: each stays out and is counted, and a move then keeps
/// the source whole (`copy_into.rs`).
#[tokio::test]
async fn links_stay_out_of_another_zip_and_a_move_keeps_the_archive_they_came_from() {
    for format in LinksFormat::ALL {
        for is_move in [false, true] {
            let engine = TestOperations::new();
            let dir = TestDir::new("links-into-a-zip");
            let from = dir.join(format.file_name());
            let bytes = links_archive(format, APP);
            std::fs::write(&from, &bytes).expect("write the source archive");
            let into = dir.join("into.zip");
            write_multi_zip(&into, &[("keep.txt", b"keep")]);
            let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
            let source: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
                parent,
                crate::testing::app_path_of(&from),
                cmdr_archive::format_for_name(format.file_name()).expect("a known name"),
                VolumeHost::detached(),
            ));

            let events = Arc::new(CollectorEventSink::new());
            engine
                .route_archive_copy_into(
                    Arc::clone(&events) as Arc<dyn OperationEventSink>,
                    source,
                    ["App", "alone"].map(|inner| from.join(inner)).into(),
                    into.clone(),
                    unique_lane_id(),
                    ConflictResolution::Overwrite,
                    0,
                    is_move,
                    None,
                    None,
                )
                .await
                .expect("start the copy into the zip");
            wait_until_async(Duration::from_secs(20), "the write-complete event", || {
                !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
            })
            .await;

            let complete = events.complete.lock_ignore_poison().pop();
            let complete =
                complete.unwrap_or_else(|| panic!("{format:?} finished: {:?}", events.errors.lock_ignore_poison()));
            assert_eq!(complete.files_skipped, 3, "{format:?}, move {is_move}");
            let landed = read_entry(&into, "App/Versions/A/Kit");
            assert_eq!(landed.as_deref(), Some(b"the code".as_slice()), "{format:?}");
            for link in ["App/Kit", "App/Versions/Current", "alone"] {
                assert_eq!(read_entry(&into, link), None, "{format:?} packed {link}");
            }
            assert_eq!(
                std::fs::read(&from).expect("the source"),
                bytes,
                "{format:?} kept whole"
            );
        }
    }
}
