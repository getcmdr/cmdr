//! An extract with links taken back from the history, and two extracts into one folder at
//! once: the undo removes the links it made and nothing behind any link, and no order of the
//! two gets a file through a link (`links_last.rs`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat};
use cmdr_fs::volume::Volume;
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};

use super::super::links_last_test_support::{Scene, tree};
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::FakeVolumes;
use crate::journal;
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::ConflictResolution;

const OP: &str = "op-archive-links";

/// A finished, journaled extract of a whole archive, ready to be undone.
struct Extracted {
    scene: Scene,
    engine: TestOperations,
    log: TestOperationLog,
    volumes: FakeVolumes,
}

impl Extracted {
    async fn of(format: LinksFormat, items: &[LinkItem<'_>], picked: &[&str]) -> Self {
        Self::onto(Scene::new(format, items), picked, ConflictResolution::Skip).await
    }

    /// The archive of `scene`, out onto whatever it already has there.
    async fn onto(scene: Scene, picked: &[&str], policy: ConflictResolution) -> Self {
        let log = TestOperationLog::new("archive-links-undo");
        let engine = TestOperations::journaling_into(&log);
        let volumes = FakeVolumes::default();
        volumes.register("zip", scene.source());
        volumes.register("disk", scene.disk() as Arc<dyn Volume>);
        let state = Arc::new(
            engine
                .new_operation_state(Duration::ZERO)
                .with_journal_volumes("zip".into(), "disk".into()),
        );
        journal::open_volume_op(
            state.scope(),
            &OperationId::from_wire(OP),
            OpKind::Copy,
            Initiator::User,
            "zip",
            Some("disk"),
            picked.len() as u64,
        );
        let events = Arc::new(CollectorEventSink::new());
        let result = scene.copy_as(OP, picked, scene.disk(), policy, &state, events).await;
        result.as_ref().expect("the extract finishes");
        journal::finalize_op_recorded(
            state.scope(),
            OpKind::Copy,
            journal::execution_status_from_error(None),
            &state.endings,
        );
        Self {
            scene,
            engine,
            log,
            volumes,
        }
    }

    async fn undo(&self) -> RollbackReport {
        let writer = self.log.writer();
        let plan = rollback_operation(&self.volumes, writer, &OperationId::from_wire(OP), |_| Ok(()))
            .expect("the extract can be undone");
        let reversal = Reversal::on(&self.engine, "archive-links-test");
        execute_rollback(
            &self.volumes,
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await
    }
}

const APP: &[LinkItem<'_>] = &[
    LinkItem::Dir("app"),
    LinkItem::Link("app/current", b"versions/a"),
    LinkItem::Link("app/away", b"../../outside"),
    LinkItem::Dir("app/versions"),
    LinkItem::Dir("app/versions/a"),
    LinkItem::File("app/versions/a/code", b"code"),
    LinkItem::Link("alone", b"../outside/file"),
];

#[tokio::test]
async fn undoing_an_extract_takes_its_links_and_nothing_behind_them() {
    for format in LinksFormat::ALL {
        let extracted = Extracted::of(format, APP, &["app", "alone"]).await;
        assert!(
            extracted.scene.out("app/away/file").exists(),
            "{format:?}: the link leads out"
        );
        let around = extracted.scene.around();

        let report = extracted.undo().await;

        let left = tree(&extracted.scene.out(""));
        if format == LinksFormat::SevenZ {
            // Its fixture dates no file, so the undo can't tell the original and keeps the copy.
            assert!(left.iter().all(|(_, target)| target.is_none()), "{format:?}: {left:?}");
        } else {
            assert_eq!(report.skipped, 0, "{format:?}: {report:?}");
            assert_eq!(left, [], "{format:?}: all of it is gone");
        }
        assert_eq!(extracted.scene.around(), around, "{format:?} reached outside");
    }
}

/// A link kept beside a taken name: its row still names the link it came from, or the undo would
/// look for an original that never was and leave the link behind.
#[tokio::test]
async fn undoing_an_extract_takes_a_link_that_landed_under_another_name() {
    for format in [LinksFormat::Zip, LinksFormat::TarGz] {
        let scene = Scene::new(format, APP);
        std::fs::create_dir(scene.out("app")).expect("a folder");
        std::fs::write(scene.out("app/current"), "mine").expect("a file");
        std::fs::write(scene.out("alone"), "mine").expect("a file");
        let before = tree(&scene.out(""));
        let extracted = Extracted::onto(scene, &["app", "alone"], ConflictResolution::Rename).await;
        let landed = tree(&extracted.scene.out(""));
        let links = landed.iter().filter(|(_, target)| target.is_some()).count();
        assert_eq!(links, 3, "{format:?}: {landed:?}");

        let report = extracted.undo().await;

        assert_eq!(report.skipped, 0, "{format:?}: {report:?}");
        assert_eq!(tree(&extracted.scene.out("")), before, "{format:?}: as it was");
    }
}

/// A link the person made into something of their own since, and a folder that a later
/// extract's link took the place of: both stay, with everything behind them.
#[tokio::test]
async fn an_undo_spares_what_took_a_links_place_and_never_goes_through_a_newer_link() {
    let extracted = Extracted::of(LinksFormat::Zip, APP, &["app", "alone"]).await;
    let out = |path: &str| extracted.scene.out(path);
    // Theirs now: a file where the link was, saved a while later (a disk may hand it the
    // link's own node number, so the date is what tells them apart).
    std::fs::remove_file(out("alone")).expect("the link");
    std::fs::write(out("alone"), "mine").expect("a file");
    let theirs = std::fs::File::options().append(true).open(out("alone")).expect("open");
    theirs
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .expect("date it");
    // `versions` as a link to a folder that holds the same file, date and all.
    let twin = extracted.scene.dir.join("outside/versions/a");
    std::fs::create_dir_all(&twin).expect("a folder");
    std::fs::copy(out("app/versions/a/code"), twin.join("code")).expect("a twin");
    let dated = std::fs::metadata(out("app/versions/a/code")).expect("stat").modified();
    let file = std::fs::File::options()
        .append(true)
        .open(twin.join("code"))
        .expect("open");
    file.set_modified(dated.expect("a date")).expect("date it");
    drop(file);
    std::fs::remove_dir_all(out("app/versions")).expect("the folder");
    std::os::unix::fs::symlink("../../outside/versions", out("app/versions")).expect("a link");
    let around = extracted.scene.around();

    let report = extracted.undo().await;

    assert!(report.skipped >= 2, "{report:?}");
    assert_eq!(extracted.scene.around(), around, "the undo went through a link");
    assert_eq!(std::fs::read(out("alone")).expect("theirs"), b"mine");
    let link = std::fs::read_link(out("app/versions")).expect("the newer link stays");
    assert_eq!(link, Path::new("../../outside/versions"));
}

/// Two archives into one folder at once: one brings a link `x` that leads outside, the other a
/// folder `x` full of files. Whichever gets the name, nothing lands behind the link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_extracts_at_once_never_write_through_each_others_links() {
    let names: Vec<String> = (0..12).map(|i| format!("x/{i}")).collect();
    let folder: Vec<_> = names.iter().map(|name| LinkItem::File(name, b"evil")).collect();
    for policy in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ] {
        for round in 0..12 {
            let link = Scene::new(LinksFormat::Zip, &[LinkItem::Link("x", b"../outside")]);
            let files = Scene::new(LinksFormat::TarGz, &folder);
            // `files` extracts into `link`'s folder too.
            let into = link.disk();
            let around = link.around();
            let one = {
                let into = Arc::clone(&into);
                tokio::spawn(async move {
                    let ran = link.copy(&["x"], into, policy).await;
                    (link, ran.result.is_ok())
                })
            };
            let two = tokio::spawn(async move { files.copy(&["x"], into, policy).await.result.is_ok() });
            let (link, _) = one.await.expect("the link's extract ends");
            two.await.expect("the folder's extract ends");
            assert_eq!(
                link.around(),
                around,
                "{policy:?}, round {round}: something went through the link"
            );
        }
    }
}

/// An empty folder goes only as the one the extract made, as a file does.
#[tokio::test]
async fn an_undo_takes_only_the_folders_the_extract_made() {
    let items = [
        LinkItem::Dir("app"),
        LinkItem::Dir("app/kept"),
        LinkItem::Dir("app/kept/empty"),
    ];
    for format in LinksFormat::ALL {
        let extracted = Extracted::of(format, &items, &["app"]).await;
        let theirs = extracted.scene.dir.join("outside/app/kept/empty");
        std::fs::create_dir_all(&theirs).expect("their folders");
        for swapped in ["app/kept", "app"] {
            std::fs::remove_dir_all(extracted.scene.out(swapped)).expect("the folder");
            let behind = extracted.scene.dir.join("outside").join(swapped);
            std::os::unix::fs::symlink(behind, extracted.scene.out(swapped)).expect("a link");
        }
        let around = extracted.scene.around();
        let report = extracted.undo().await;
        assert_eq!(extracted.scene.around(), around, "{format:?}: {report:?}");
        assert!(theirs.is_dir(), "{format:?}");
    }
}
