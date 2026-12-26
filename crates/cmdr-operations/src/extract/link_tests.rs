//! The links at the top of an archive, which an extract lands as a copy lands the ones inside a
//! folder: last, as links, holding what the archive says, or not at all.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

use super::test_support::{Scene, settled};
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperationLog, app_path_buf};
use crate::types::{ArchiveExamination, ConflictResolution, ExtractLanding, VolumeCopyConfig};

const FORMATS: [(LinksFormat, &str); 4] = [
    (LinksFormat::Zip, "photos.zip"),
    (LinksFormat::Tar, "photos.tar"),
    (LinksFormat::TarGz, "photos.tar.gz"),
    (LinksFormat::SevenZ, "photos.7z"),
];

const FLAT: &[LinkItem<'_>] = &[LinkItem::File("a.txt", b"a"), LinkItem::Link("latest", b"a.txt")];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_at_the_top_lands_with_the_rest() {
    for (format, name) in FORMATS {
        for (landing, landed) in [
            (
                ExtractLanding::OwnFolder,
                &["photos/", "photos/a.txt: a", "photos/latest -> a.txt"][..],
            ),
            (ExtractLanding::Loose, &["a.txt: a", "latest -> a.txt"][..]),
        ] {
            let scene = Scene::new();
            scene.archive(name, &links_archive(format, FLAT));
            let events = scene.extract(name, landing).await;
            assert_eq!(scene.landed(), landed, "{name} {landing:?}");
            let complete = events.complete.lock_ignore_poison();
            let counts = (complete[0].files_processed, complete[0].files_skipped);
            assert_eq!(counts, (2, 0), "{name} {landing:?}: {complete:?}");
        }
    }
}

/// The archive's only folder and a link to it: both go into one new folder, so the link leads
/// where it did, ❌ never beside a folder of that name that was there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_beside_the_only_folder_puts_both_in_a_new_one() {
    let items = [
        LinkItem::Dir("Trip"),
        LinkItem::File("Trip/a.txt", b"a"),
        LinkItem::Link("latest", b"Trip"),
    ];
    for (format, name) in FORMATS {
        let scene = Scene::new();
        scene.archive(name, &links_archive(format, &items));
        scene.extract(name, ExtractLanding::OwnFolder).await;
        assert_eq!(
            scene.landed(),
            [
                "photos/",
                "photos/Trip/",
                "photos/Trip/a.txt: a",
                "photos/latest -> Trip"
            ],
            "{name}"
        );
    }
}

/// Links are something to extract, so an archive of nothing else isn't an empty one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_of_links_alone_lands_them() {
    let items = [LinkItem::Link("latest", b"a.txt"), LinkItem::Link("near", b"b.txt")];
    for (landing, landed) in [
        (
            ExtractLanding::OwnFolder,
            &["photos/", "photos/latest -> a.txt", "photos/near -> b.txt"][..],
        ),
        (ExtractLanding::Loose, &["latest -> a.txt", "near -> b.txt"][..]),
    ] {
        let scene = Scene::new();
        scene.archive("photos.tar.gz", &links_archive(LinksFormat::TarGz, &items));
        let found = scene.examine("photos.tar.gz").await;
        assert!(
            matches!(
                found,
                ArchiveExamination::Ready {
                    files: 2,
                    left_out: 0,
                    ..
                }
            ),
            "{found:?}"
        );
        scene.extract("photos.tar.gz", landing).await;
        assert_eq!(scene.landed(), landed, "{landing:?}");
    }
}

/// ❗ A link that leads out of the folder lands as the archive has it, as one in a folder does
/// (`transfer/volume/DETAILS.md` § "An archive's links land last"), and nothing goes through it:
/// neither this archive's files nor those of the next one, told to overwrite.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_out_lands_as_it_is_and_nothing_goes_through_it() {
    for (format, name) in FORMATS {
        for (landing, at) in [(ExtractLanding::OwnFolder, "photos/"), (ExtractLanding::Loose, "")] {
            let scene = Scene::new();
            let outside = scene.dir.join("outside");
            std::fs::create_dir(&outside).expect("a folder");
            std::fs::write(outside.join("a.txt"), "mine").expect("a file");
            let absolute = outside.display().to_string();
            let items = [
                LinkItem::File("a.txt", b"a"),
                LinkItem::Link("rooted", absolute.as_bytes()),
                LinkItem::Link("up", b"../outside"),
            ];
            scene.archive(name, &links_archive(format, &items));
            scene.extract(name, landing).await;
            let mut landed = vec![
                format!("{at}a.txt: a"),
                format!("{at}rooted -> {absolute}"),
                format!("{at}up -> ../outside"),
            ];
            if !at.is_empty() {
                landed.insert(0, at.to_string());
            }
            assert_eq!(scene.landed(), landed, "{name} {landing:?}");

            let next = [
                LinkItem::File("rooted/a.txt", b"evil"),
                LinkItem::File("up/a.txt", b"evil"),
            ];
            scene.archive("next.zip", &links_archive(LinksFormat::Zip, &next));
            let events = Arc::new(CollectorEventSink::new());
            let config = VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Overwrite,
                ..VolumeCopyConfig::default()
            };
            let started = scene.start("next.zip", ExtractLanding::Loose, config, &events).await;
            started.expect("the extract starts");
            settled(&events).await;
            let kept: Vec<_> = std::fs::read_dir(&outside).expect("list").flatten().collect();
            assert_eq!(kept.len(), 1, "{name} {landing:?}: {kept:?}");
            let text = std::fs::read(outside.join("a.txt")).expect("read");
            assert_eq!(text, b"mine", "{name} {landing:?}");
        }
    }
}

/// Straight into the destination, a link meets what's there as any entry does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loose_link_never_takes_a_name_the_person_said_to_skip() {
    let scene = Scene::new();
    std::fs::write(scene.out("latest"), "mine").expect("a file");
    scene.archive("photos.tar.gz", &links_archive(LinksFormat::TarGz, FLAT));
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };
    let started = scene
        .start("photos.tar.gz", ExtractLanding::Loose, config, &events)
        .await;
    started.expect("the extract starts");
    settled(&events).await;
    assert_eq!(scene.landed(), ["a.txt: a", "latest: mine"]);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_an_extract_takes_its_links_and_not_what_they_lead_to() {
    for landing in [ExtractLanding::OwnFolder, ExtractLanding::Loose] {
        let log = TestOperationLog::new("extract-undo-links");
        let scene = Scene::journaling_into(&log);
        std::fs::write(scene.dir.join("outside.txt"), "mine").expect("a file");
        let items = [
            LinkItem::File("a.txt", b"a"),
            LinkItem::Link("latest", b"a.txt"),
            LinkItem::Link("up", b"../outside.txt"),
        ];
        scene.archive("photos.tar.gz", &links_archive(LinksFormat::TarGz, &items));
        let events = Arc::new(CollectorEventSink::new());
        let started = scene
            .start("photos.tar.gz", landing, VolumeCopyConfig::default(), &events)
            .await;
        let operation = started.expect("the extract starts");
        settled(&events).await;
        assert!(
            scene.landed().iter().any(|item| item.ends_with("latest -> a.txt")),
            "{landing:?}"
        );

        assert_eq!(scene.undo(&log, &operation).await, 0, "{landing:?}");
        assert_eq!(scene.landed(), [""; 0], "{landing:?}");
        let outside = std::fs::read(scene.dir.join("outside.txt")).expect("read");
        assert_eq!(outside, b"mine", "{landing:?}");
    }
}

/// A drive that can't hold a link gets the rest, and the link is a counted skip, ❌ never a file
/// holding its target's text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_without_links_gets_the_rest() {
    for says_so_only_when_asked in [false, true] {
        for (landing, folder) in [(ExtractLanding::OwnFolder, "/photos"), (ExtractLanding::Loose, "")] {
            let scene = Scene::new();
            let into = format!("/{landing:?}");
            let stick = InMemoryVolume::new("Stick").with_space_info(1_000_000, 900_000);
            let stick: Arc<dyn Volume> = Arc::new(if says_so_only_when_asked {
                stick.with_links_refused()
            } else {
                stick
            });
            scene
                .engine
                .volumes()
                .register(&test_volume_id("stick"), Arc::clone(&stick));
            scene.archive("photos.tar.gz", &links_archive(LinksFormat::TarGz, FLAT));
            let events = Arc::new(CollectorEventSink::new());
            let config = VolumeCopyConfig::default();
            let started = scene
                .start_onto("stick", into.clone(), "photos.tar.gz", landing, config, &events)
                .await;
            started.expect("the extract starts");
            settled(&events).await;

            let at = |name: &str| app_path_buf(&format!("{into}{folder}/{name}"));
            let read = stick.read_range(&at("a.txt"), 0, 10).await;
            assert_eq!(read.expect("it landed"), b"a", "{says_so_only_when_asked} {landing:?}");
            let link = stick.entry_kind(&at("latest")).await;
            assert!(
                matches!(link, Err(VolumeError::NotFound(_))),
                "{says_so_only_when_asked} {landing:?}: {link:?}"
            );
            let complete = events.complete.lock_ignore_poison();
            assert_eq!(
                complete[0].files_skipped, 1,
                "{says_so_only_when_asked} {landing:?}: {complete:?}"
            );
        }
    }
}
