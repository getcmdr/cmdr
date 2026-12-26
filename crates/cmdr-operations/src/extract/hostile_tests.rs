//! Archives and destinations that could trip an extract: the archive's own folder under another
//! spelling, names that are one name on the disk, and bytes that stop reading halfway.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, build_zip, links_archive, stored};
use cmdr_fs::ignore_poison::IgnorePoison;

use super::test_support::{DISK, Scene, refusal, settled};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperationLog;
use crate::types::{ConflictResolution, ExtractLanding, VolumeCopyConfig, WriteOperationError};

const BOTH: [ExtractLanding; 2] = [ExtractLanding::OwnFolder, ExtractLanding::Loose];

/// The clash policy that would do the most harm.
fn overwriting() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    }
}

/// Extracts `archive` loose into `folder` of the scene, told to overwrite.
async fn overwrite_into(scene: &Scene, folder: &str, archive: &str) -> Arc<CollectorEventSink> {
    let events = Arc::new(CollectorEventSink::new());
    let into = scene.dir.join(folder).display().to_string();
    let started = scene
        .start_onto(DISK, into, archive, ExtractLanding::Loose, overwriting(), &events)
        .await;
    started.expect("only the turn reads what's inside");
    settled(&events).await;
    events
}

/// The person can reach the archive's own folder through a link, or type it in another case, and
/// the archive can spell its entry in another case than the disk does. Told to overwrite, the
/// entry replaced the archive under the extract, and everything after it was lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loose_entry_never_lands_on_its_own_archive_however_the_two_are_spelled() {
    for (archive, folder, entry) in [
        ("out/photos.zip", "alias", "photos.zip"),
        ("out/photos.zip", "alias", "PHOTOS.zip"),
        ("out/photos.zip", "OUT", "photos.zip"),
        ("out/sub/photos.zip", "alias", "sub/photos.zip"),
        ("out/sub/photos.zip", "OUT", "sub/photos.zip"),
        ("out/sub/photos.zip", "out", "SUB/photos.zip"),
        ("out/sub/photos.zip", "out", "sub/PHOTOS.zip"),
        // The archive's own name is a link, so its bytes sit in another folder.
        ("linked.zip", "out", "photos.zip"),
    ] {
        let case = format!("{archive} into {folder}, holding {entry}");
        let scene = Scene::new();
        std::os::unix::fs::symlink("out", scene.dir.join("alias")).expect("a link");
        if !scene.dir.join(folder).exists() {
            continue; // This disk tells `OUT` and `out` apart.
        }
        let bytes = build_zip(&[stored(entry, "not the archive"), stored("z.txt", "z")]);
        scene.archive(archive, &bytes);
        let mut kept = scene.dir.join(archive);
        if archive == "linked.zip" {
            let real = scene.out("photos.zip");
            std::fs::rename(&kept, &real).expect("move the bytes");
            std::os::unix::fs::symlink("out/photos.zip", &kept).expect("a link");
            kept = real;
        }
        let events = overwrite_into(&scene, folder, archive).await;
        let why = refusal(&events);
        assert!(
            matches!(why, WriteOperationError::LandsOnItsOwnArchive { .. }),
            "{case}: {why:?}"
        );
        assert_eq!(std::fs::read(&kept).expect("read"), bytes, "{case}");
        assert!(!scene.out("z.txt").exists(), "{case}: refused before anything landed");
    }
}

/// A link to some other folder is a destination like any.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_named_as_its_archive_lands_in_another_folder() {
    let scene = Scene::new();
    std::fs::create_dir(scene.dir.join("other")).expect("a folder");
    std::os::unix::fs::symlink("other", scene.dir.join("alias")).expect("a link");
    let bytes = build_zip(&[stored("photos.zip", "an entry"), stored("z.txt", "z")]);
    scene.archive("out/photos.zip", &bytes);
    let events = overwrite_into(&scene, "alias", "out/photos.zip").await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "{:?}", events.errors);
    let landed = std::fs::read(scene.dir.join("other/photos.zip")).expect("it landed");
    assert_eq!(landed, b"an entry");
    assert_eq!(std::fs::read(scene.out("photos.zip")).expect("read"), bytes);
}

/// Names that differ only in case, or in how an accent is spelled, are one file on most Macs. The
/// first one stays and the other is a counted skip, ❌ never a replacement and never the end of the
/// extract; a disk that tells them apart gets both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entries_that_share_a_name_on_the_disk_never_replace_each_other() {
    for (one, two) in [("Photo.txt", "photo.txt"), ("\u{e9}.txt", "e\u{301}.txt")] {
        for landing in BOTH {
            for policy in [ConflictResolution::Stop, ConflictResolution::Overwrite] {
                let case = format!("{one:?} {landing:?} {policy:?}");
                let scene = Scene::new();
                std::fs::write(scene.dir.join(one), "").expect("a file");
                let twins = if scene.dir.join(two).exists() { 1 } else { 2 };
                let entries = [stored(one, "one"), stored(two, "two"), stored("z.txt", "z")];
                scene.archive("photos.zip", &build_zip(&entries));
                let events = Arc::new(CollectorEventSink::new());
                let config = VolumeCopyConfig {
                    conflict_resolution: policy,
                    ..VolumeCopyConfig::default()
                };
                let started = scene.start("photos.zip", landing, config, &events).await;
                started.expect("the extract starts");
                settled(&events).await;
                assert!(
                    events.errors.lock_ignore_poison().is_empty(),
                    "{case}: {:?}",
                    events.errors
                );
                let landed = scene.landed();
                let files: Vec<_> = landed.iter().filter(|item| !item.ends_with('/')).collect();
                assert_eq!(files.len(), twins + 1, "{case}: {landed:?}");
                let skipped = events.complete.lock_ignore_poison()[0].files_skipped;
                assert_eq!(skipped, 2 - twins, "{case}");
            }
        }
    }
}

/// A folder that's there under another spelling has the name as much as one spelled the same.
#[cfg(target_os = "macos")] // Where one disk takes both for one name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_taken_under_another_spelling_counts_up() {
    for (there, inside) in [("e\u{301}t\u{e9}", "\u{e9}te\u{301}"), ("TRIP", "Trip")] {
        let scene = Scene::new();
        std::fs::create_dir(scene.out(there)).expect("a folder");
        std::fs::write(scene.out(there).join("a.txt"), "mine").expect("a file");
        let name = format!("{inside}/a.txt");
        scene.archive("photos.zip", &build_zip(&[stored(name.as_str(), "a")]));
        let events = Arc::new(CollectorEventSink::new());
        let landing = ExtractLanding::OwnFolder;
        let started = scene.start("photos.zip", landing, overwriting(), &events).await;
        started.expect("the extract starts");
        settled(&events).await;
        assert_eq!(std::fs::read(scene.out(there).join("a.txt")).expect("read"), b"mine");
        let new = scene.out(&format!("{inside} (1)")).join("a.txt");
        assert_eq!(std::fs::read(new).expect("it landed"), b"a");
    }
}

/// The damaged file never shows up under its name, what landed before it stays until the undo,
/// and the undo leaves nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_stops_reading_halfway_never_lands() {
    let log = TestOperationLog::new("extract-damaged");
    let scene = Scene::journaling_into(&log);
    let entries = [
        stored("a.txt", "a"),
        stored("b.bin", vec![b'x'; 3 << 20]),
        stored("c.txt", "c"),
    ];
    let mut bytes = build_zip(&entries);
    let is_b = |part: &[u8]| part.iter().all(|byte| *byte == b'x');
    let at = bytes.windows(4096).position(is_b).expect("b's bytes");
    bytes[at + (2 << 20)] = b'y';
    scene.archive("photos.zip", &bytes);
    let events = Arc::new(CollectorEventSink::new());
    let landing = ExtractLanding::OwnFolder;
    let started = scene.start("photos.zip", landing, overwriting(), &events).await;
    let id = started.expect("the extract starts");
    settled(&events).await;
    let why = refusal(&events);
    assert!(
        matches!(why, WriteOperationError::ArchiveEntryDamaged { .. }),
        "{why:?}"
    );
    let left = scene.landed();
    assert!(
        !left
            .iter()
            .any(|item| item.contains("b.bin") || item.contains("cmdr-tmp")),
        "{left:?}"
    );
    assert_eq!(scene.undo(&log, &id).await, 0);
    assert_eq!(scene.landed(), [""; 0]);
}

/// A folder and a link out that are one name on the disk: whichever has it, nothing goes through
/// the link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_goes_through_a_link_that_shares_its_name_with_a_folder() {
    for (link, folder) in [("x", "X"), ("\u{e9}", "e\u{301}")] {
        for landing in BOTH {
            for (format, name) in [(LinksFormat::Zip, "photos.zip"), (LinksFormat::TarGz, "photos.tar.gz")] {
                let scene = Scene::new();
                let outside = scene.dir.join("outside");
                std::fs::create_dir(&outside).expect("a folder");
                let target = outside.display().to_string();
                let evil = format!("{folder}/evil.txt");
                let items = [
                    LinkItem::Link(link, target.as_bytes()),
                    LinkItem::File(&evil, b"evil"),
                    LinkItem::File("z.txt", b"z"),
                ];
                scene.archive(name, &links_archive(format, &items));
                let events = Arc::new(CollectorEventSink::new());
                let started = scene.start(name, landing, overwriting(), &events).await;
                started.expect("the extract starts");
                settled(&events).await;
                let through = std::fs::read_dir(&outside).expect("list").count();
                assert_eq!(through, 0, "{link:?} {name} {landing:?}");
            }
        }
    }
}
