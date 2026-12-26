//! Where an extract lands: in a folder of its own, one nothing had, or loose.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{
    LinkItem, LinksFormat, build_solid_7z, build_stored_rar, build_tar_gz, build_zip, dir, gzipped, links_archive,
    stored,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::rollback::{execute_rollback, rollback_operation};
use cmdr_operation_log::types::Initiator;

use super::test_support::{Scene, refusal, settled};
use crate::event_sinks::CollectorEventSink;
use crate::rollback::Reversal;
use crate::testing::TestOperationLog;
use crate::types::{ConflictResolution, ExtractLanding, VolumeCopyConfig, WriteOperationError};

/// `files` in every format that takes them, each named `photos`.
fn every_format(files: &[(&str, &[u8])]) -> [(&'static str, Vec<u8>); 4] {
    let entries: Vec<_> = files
        .iter()
        .map(|(name, bytes)| stored(*name, bytes.to_vec()))
        .collect();
    [
        ("photos.zip", build_zip(&entries)),
        ("photos.tar.gz", build_tar_gz(files)),
        ("photos.7z", build_solid_7z(files)),
        ("photos.rar", build_stored_rar(files)),
    ]
}

const SEVERAL: &[(&str, &[u8])] = &[("a.txt", b"a"), ("sub/b.txt", b"b")];
const ONE_FOLDER: &[(&str, &[u8])] = &[("Trip/a.txt", b"a"), ("Trip/sub/b.txt", b"b")];
const ONE_FILE: &[(&str, &[u8])] = &[("a.txt", b"a")];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_entries_or_a_lone_file_get_a_folder_named_after_the_archive() {
    for (files, landed) in [
        (
            SEVERAL,
            &["photos/", "photos/a.txt: a", "photos/sub/", "photos/sub/b.txt: b"][..],
        ),
        (ONE_FILE, &["photos/", "photos/a.txt: a"][..]),
    ] {
        for (name, bytes) in every_format(files) {
            let scene = Scene::new();
            scene.archive(name, &bytes);
            let events = scene.extract(name, ExtractLanding::OwnFolder).await;
            assert_eq!(
                scene.landed(),
                landed,
                "{name}: {:?}",
                events.errors.lock_ignore_poison()
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_with_its_own_folder_gets_no_second_one() {
    for (name, bytes) in every_format(ONE_FOLDER) {
        let scene = Scene::new();
        scene.archive(name, &bytes);
        scene.extract(name, ExtractLanding::OwnFolder).await;
        let landed = ["Trip/", "Trip/a.txt: a", "Trip/sub/", "Trip/sub/b.txt: b"];
        assert_eq!(scene.landed(), landed, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lone_gz_gets_a_folder_as_any_archive_does() {
    let scene = Scene::new();
    scene.archive("notes.txt.gz", &gzipped(b"hello"));
    scene.extract("notes.txt.gz", ExtractLanding::OwnFolder).await;
    assert_eq!(scene.landed(), ["notes.txt/", "notes.txt/notes.txt: hello"]);
}

/// The own folder's name counts up itself, ❌ never a folder around it; a file or a link that
/// leads nowhere takes a name as a folder does; and nothing there is touched.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_counts_up_and_what_has_it_stays() {
    let scene = Scene::new();
    std::fs::create_dir(scene.out("Trip")).expect("a folder");
    std::fs::write(scene.out("Trip/a.txt"), "mine").expect("a file");
    std::fs::write(scene.out("Trip (1)"), "a file").expect("a file");
    std::os::unix::fs::symlink("nowhere", scene.out("Trip (2)")).expect("a link");
    scene.archive("photos.zip", &every_format(ONE_FOLDER)[0].1);

    // Overwrite, from the dialog's last use, has nothing to say about a folder that's new.
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    };
    let started = scene
        .start("photos.zip", ExtractLanding::OwnFolder, config, &events)
        .await;
    started.expect("the extract starts");
    settled(&events).await;

    assert_eq!(
        scene.landed(),
        [
            "Trip (1): a file",
            "Trip (2) -> nowhere",
            "Trip (3)/",
            "Trip (3)/a.txt: a",
            "Trip (3)/sub/",
            "Trip (3)/sub/b.txt: b",
            "Trip/",
            "Trip/a.txt: mine",
        ]
    );
}

/// ❗ The name is picked at each one's turn: picked at the start, both would say "photos" and
/// the second would merge into the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_same_named_archives_queued_together_never_merge() {
    let scene = Scene::new();
    let one = build_zip(&[stored("a.txt", "one"), stored("b.txt", "one")]);
    let two = build_zip(&[stored("a.txt", "two"), stored("b.txt", "two")]);
    scene.archive("first/photos.zip", &one);
    scene.archive("second/photos.zip", &two);
    let disk = scene.hold_the_disk().await;
    let mut both = Vec::new();
    for archive in ["first/photos.zip", "second/photos.zip"] {
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig::default();
        let started = scene.start(archive, ExtractLanding::OwnFolder, config, &events).await;
        started.expect("the extract waits its turn");
        both.push(events);
    }
    disk.send(()).expect("the placeholder still holds the disk");
    for events in &both {
        settled(events).await;
    }
    assert_eq!(
        scene.landed(),
        [
            "photos (1)/",
            "photos (1)/a.txt: two",
            "photos (1)/b.txt: two",
            "photos/",
            "photos/a.txt: one",
            "photos/b.txt: one",
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loose_entries_land_side_by_side_under_the_persons_clash_policy() {
    for (name, bytes) in every_format(SEVERAL) {
        let scene = Scene::new();
        std::fs::write(scene.out("a.txt"), "mine").expect("a file");
        scene.archive(name, &bytes);
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Skip,
            ..VolumeCopyConfig::default()
        };
        let started = scene.start(name, ExtractLanding::Loose, config, &events).await;
        started.expect("the extract starts");
        settled(&events).await;
        assert_eq!(scene.landed(), ["a.txt: mine", "sub/", "sub/b.txt: b"], "{name}");
        assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1, "{name}");
    }
}

/// An entry with the archive's own name, extracted right beside it with Overwrite, would
/// replace the archive while it's being read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loose_entry_never_lands_on_its_own_archive() {
    let scene = Scene::new();
    let bytes = build_zip(&[stored("photos.zip", "not the archive"), stored("a.txt", "a")]);
    scene.archive("out/photos.zip", &bytes);
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    };
    let started = scene
        .start("out/photos.zip", ExtractLanding::Loose, config, &events)
        .await;
    started.expect("only the turn reads what's inside");
    settled(&events).await;
    let why = refusal(&events);
    assert!(
        matches!(why, WriteOperationError::LandsOnItsOwnArchive { .. }),
        "{why:?}"
    );
    assert_eq!(std::fs::read(scene.out("photos.zip")).expect("read"), bytes);
    assert!(!scene.out("a.txt").exists(), "refused before anything landed");
}

/// Top-level links stay and are counted, whichever way the rest lands; one deeper down lands as
/// any archive's does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_top_level_link_stays_in_the_archive_and_is_counted() {
    let several = [
        LinkItem::File("a.txt", b"a"),
        LinkItem::Link("latest", b"a.txt"),
        LinkItem::Dir("sub"),
        LinkItem::File("sub/b.txt", b"b"),
        LinkItem::Link("sub/near", b"b.txt"),
    ];
    let one_folder = [
        LinkItem::Dir("Trip"),
        LinkItem::File("Trip/a.txt", b"a"),
        LinkItem::Link("latest", b"Trip"),
    ];
    let own = &[
        "photos/",
        "photos/a.txt: a",
        "photos/sub/",
        "photos/sub/b.txt: b",
        "photos/sub/near -> b.txt",
    ][..];
    let loose = &["a.txt: a", "sub/", "sub/b.txt: b", "sub/near -> b.txt"][..];
    let lone = &["Trip/", "Trip/a.txt: a"][..];
    for (items, landing, landed) in [
        (&several[..], ExtractLanding::OwnFolder, own),
        (&several[..], ExtractLanding::Loose, loose),
        (&one_folder[..], ExtractLanding::OwnFolder, lone),
    ] {
        for (format, name) in [
            (LinksFormat::Zip, "photos.zip"),
            (LinksFormat::TarGz, "photos.tar.gz"),
            (LinksFormat::SevenZ, "photos.7z"),
        ] {
            let scene = Scene::new();
            scene.archive(name, &links_archive(format, items));
            let events = scene.extract(name, landing).await;
            assert_eq!(scene.landed(), landed, "{name} {landing:?}");
            let complete = events.complete.lock_ignore_poison();
            assert_eq!(complete[0].files_skipped, 1, "{name} {landing:?}: {complete:?}");
        }
    }
}

/// A name that leads out of the folder lands nothing out there, and the rest still lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hostile_name_never_leaves_the_folder() {
    for landing in [ExtractLanding::OwnFolder, ExtractLanding::Loose] {
        let scene = Scene::new();
        let bytes = build_zip(&[
            stored("../escaped.txt", "out"),
            stored("/rooted.txt", "out"),
            stored("sub/../../escaped2.txt", "out"),
            stored("a.txt", "a"),
        ]);
        scene.archive("photos.zip", &bytes);
        let events = scene.extract("photos.zip", landing).await;
        for name in ["escaped.txt", "rooted.txt", "escaped2.txt"] {
            assert!(!scene.dir.join(name).exists(), "{landing:?}: {name}");
        }
        assert!(!std::path::Path::new("/rooted.txt").exists());
        assert!(
            scene.landed().iter().any(|item| item.ends_with("a.txt: a")),
            "{landing:?}: {:?}",
            events.errors.lock_ignore_poison()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_archive_lands_nothing_and_completes() {
    for landing in [ExtractLanding::OwnFolder, ExtractLanding::Loose] {
        let scene = Scene::new();
        scene.archive("photos.zip", &build_zip(&[]));
        let events = scene.extract("photos.zip", landing).await;
        assert_eq!(scene.landed(), [""; 0], "{landing:?}");
        assert_eq!(
            events.complete.lock_ignore_poison()[0].files_processed,
            0,
            "{landing:?}"
        );
        assert!(events.errors.lock_ignore_poison().is_empty());
    }
}

/// An empty folder isn't an empty archive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lone_empty_folder_lands() {
    let scene = Scene::new();
    scene.archive("photos.zip", &build_zip(&[dir("Trip/")]));
    scene.extract("photos.zip", ExtractLanding::OwnFolder).await;
    assert_eq!(scene.landed(), ["Trip/"]);
}

/// The wrapper is the operation's to undo: it's gone too, and what stood there isn't.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_an_extract_takes_the_folder_it_made() {
    let log = TestOperationLog::new("extract-undo");
    let scene = Scene::journaling_into(&log);
    std::fs::create_dir(scene.out("photos")).expect("a folder");
    scene.archive("photos.zip", &every_format(SEVERAL)[0].1);
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig::default();
    let started = scene
        .start("photos.zip", ExtractLanding::OwnFolder, config, &events)
        .await;
    let operation = started.expect("the extract starts");
    settled(&events).await;
    assert!(scene.out("photos (1)/sub/b.txt").exists());

    let volumes = &**scene.engine.volumes();
    let plan = rollback_operation(volumes, log.writer(), &operation, |_| Ok(())).expect("it can be undone");
    let reversal = Reversal::on(&scene.engine, "extract-test");
    let (writer, inverse) = (log.writer(), &plan.inverse_op_id);
    let runner = reversal.runner();
    let report = execute_rollback(volumes, writer, &plan.original, inverse, Initiator::User, runner).await;

    assert_eq!(report.skipped, 0, "{report:?}");
    assert_eq!(scene.landed(), ["photos/"]);
}
