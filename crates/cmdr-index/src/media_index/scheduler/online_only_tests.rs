//! Photos whose bytes are only in the cloud, end to end: full passes and live ticks over a folder that
//! fails the test the moment anything opens such a photo (`../backend/platform/cloud_folder.rs`), read by an engine that
//! opens files itself, as the real one does.
//!
//! These drive the process-global read pool and master-toggle gate, so each holds
//! `crate::test_read_pool_lock()` through [`Library`].

use std::collections::HashSet;

use cmdr_fs::cloud_files::BytesPlace;
use cmdr_fs::testing::test_volume_id;

use super::kick_tests::{build_index, config_with, reset_gate, seed_media_row};
use super::*;
use crate::indexing::events::RecordingSink;
use crate::media_index::backend::platform::cloud_folder::{CloudFolder, ReadingBackend};
use crate::media_index::coverage::{self, FolderCoverageCounts, online_only as cloud_counts};
use crate::media_index::store::{EnrichmentState, MediaStatusRow, MediaStore, media_db_path, open_read_connection};
use crate::{IndexEvent, NoopEventSink};

const ROOT: &str = "root";
const DIR: &str = "/cloud";

/// A drive with one chosen folder, [`DIR`], and what its photos' provider holds.
struct Library {
    data: tempfile::TempDir,
    files: Arc<CloudFolder>,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Library {
    fn with(photos: &[&str], files: CloudFolder) -> Self {
        let volume_id = test_volume_id(ROOT);
        let serial = crate::test_read_pool_lock();
        reset_gate();
        gate::set_enabled(true);
        network::config::set_config(config_with(&[DIR], &[]));
        cloud_counts::forget(&volume_id);
        coverage::invalidate(&volume_id);
        coverage::accounted::invalidate(&volume_id);
        let data = tempfile::tempdir().expect("temp");
        let index_path = data.path().join("index-root.db");
        let rows: Vec<(&str, &str)> = photos.iter().map(|name| (DIR, *name)).collect();
        build_index(&index_path, &rows);
        crate::test_install_root_read_pool(index_path).expect("install pool");
        Self {
            data,
            files: Arc::new(files),
            _serial: serial,
        }
    }

    /// The drive index after the folder's listing changed to `photos`.
    fn now_holds(&self, photos: &[&str]) {
        let index_path = self.data.path().join(format!("index-root-{}.db", photos.len()));
        let _ = std::fs::remove_file(&index_path);
        let rows: Vec<(&str, &str)> = photos.iter().map(|name| (DIR, *name)).collect();
        build_index(&index_path, &rows);
        crate::test_uninstall_root_read_pool();
        crate::test_install_root_read_pool(index_path).expect("install pool");
    }

    fn scheduler(&self) -> MediaScheduler {
        self.scheduler_reporting_to(NoopEventSink::shared())
    }

    fn scheduler_reporting_to(&self, events: Arc<dyn EventSink>) -> MediaScheduler {
        self.scheduler_with(ReadingBackend::over(Arc::clone(&self.files)), events)
    }

    fn scheduler_with(&self, backend: ReadingBackend, events: Arc<dyn EventSink>) -> MediaScheduler {
        let backend: Arc<dyn VisionBackend> = Arc::new(backend);
        let shared = Arc::clone(&backend);
        let factory: BackendFactory = Arc::new(move || Arc::clone(&shared));
        MediaScheduler::new_with_factory(self.data.path().to_path_buf(), backend, factory, events)
            .over_files(self.files.clone())
    }

    fn full_pass(&self) -> usize {
        self.scheduler().run_pass_blocking(&test_volume_id(ROOT)).expect("pass")
    }

    fn live_tick(&self) -> usize {
        self.scheduler()
            .run_live_tick_blocking(&test_volume_id(ROOT), &HashSet::from([DIR.to_string()]))
            .expect("tick")
    }

    fn row(&self, name: &str) -> Option<MediaStatusRow> {
        MediaStore::open(&media_db_path(self.data.path(), &test_volume_id(ROOT)))
            .expect("open")
            .status_for(&photo(name))
            .expect("read")
    }

    /// The text stored for a photo, which an upsert that failed would have wiped.
    fn text(&self, name: &str) -> Option<String> {
        let conn = open_read_connection(&media_db_path(self.data.path(), &test_volume_id(ROOT))).expect("open");
        conn.query_row(
            "SELECT o.text FROM media_ocr o JOIN media_file f ON f.id = o.file_id WHERE f.path = ?1 AND o.source = 'ocr'",
            [photo(name)],
            |row| row.get(0),
        )
        .ok()
    }

    /// What the folder's badge and the drive's line read.
    fn folder(&self) -> FolderCoverageCounts {
        coverage::folder_coverage(self.data.path(), &test_volume_id(ROOT), &[DIR.to_string()])[0]
    }

    fn drive_online_only(&self) -> Option<u64> {
        self.scheduler()
            .stored_coverage_counts(&test_volume_id(ROOT), "/", 0.0, gate::scope())
            .expect("the store reads")
            .covered_online_only
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        crate::test_uninstall_root_read_pool();
        cloud_counts::forget(&test_volume_id(ROOT));
        reset_gate();
    }
}

fn photo(name: &str) -> String {
    format!("{DIR}/{name}")
}

fn online_only(names: &[&str]) -> CloudFolder {
    let folder = CloudFolder::new();
    for name in names {
        folder.set(&photo(name), BytesPlace::OnlineOnly);
    }
    folder
}

#[test]
fn a_pass_opens_no_online_only_photo_and_counts_them() {
    let library = Library::with(&["here.jpg", "a.jpg", "b.jpg"], online_only(&["a.jpg", "b.jpg"]));
    assert_eq!(library.drive_online_only(), None, "nobody asked yet: unknown, not zero");

    assert_eq!(library.full_pass(), 1);

    assert_eq!(library.files.opened(), [photo("here.jpg")]);
    assert!(library.row("a.jpg").is_none(), "neither done nor failed");
    assert_eq!(
        library.folder(),
        FolderCoverageCounts {
            eligible: 3,
            accounted: 1,
            online_only: Some(2)
        }
    );
    assert_eq!(library.drive_online_only(), Some(2));
}

/// The pass's work is what it can read, so its bar reaches the end, and a second pass finds nothing.
#[test]
fn online_only_photos_are_no_part_of_a_passs_progress() {
    let library = Library::with(&["here.jpg", "a.jpg", "b.jpg"], online_only(&["a.jpg", "b.jpg"]));
    let sink = Arc::new(RecordingSink::default());
    library
        .scheduler_reporting_to(sink.clone())
        .run_pass_blocking(&test_volume_id(ROOT))
        .expect("pass");

    let totals: Vec<u64> = sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            IndexEvent::MediaEnrichProgress { total, .. } => Some(total),
            _ => None,
        })
        .collect();
    assert!(!totals.is_empty(), "the pass reported its work");
    assert!(totals.iter().all(|total| *total == 1), "one photo to read: {totals:?}");

    assert_eq!(library.full_pass(), 0);
    assert_eq!(library.files.opened().len(), 1, "no retry burned on the cloud's photos");
}

#[test]
fn a_folder_of_only_cloud_photos_ends_its_pass_and_says_so() {
    let library = Library::with(&["a.jpg", "b.jpg"], online_only(&["a.jpg", "b.jpg"]));
    let sink = Arc::new(RecordingSink::default());
    library
        .scheduler_reporting_to(sink.clone())
        .run_pass_blocking(&test_volume_id(ROOT))
        .expect("pass");

    let events = sink.events();
    assert!(
        matches!(
            events.as_slice(),
            [IndexEvent::MediaEnrichTerminal {
                reason: MediaEnrichTerminalReason::Completed {
                    enriched: 0,
                    gc_count: 0
                },
                ..
            }]
        ),
        "it ends as completed work, with no bar that never moves: {events:?}"
    );
    assert_eq!(library.files.opened(), Vec::<String>::new());
    assert_eq!(library.folder().online_only, Some(2));
}

/// The provider frees the photo between the pass's ask and the engine's read.
#[test]
fn a_photo_freed_between_the_queue_and_the_read_isnt_opened_or_failed() {
    let library = Library::with(&["a.jpg"], CloudFolder::new().freed_after(1, &photo("a.jpg")));

    assert_eq!(library.full_pass(), 0);

    assert_eq!(library.files.opened(), Vec::<String>::new());
    assert!(library.row("a.jpg").is_none());
    assert_eq!(library.folder().online_only, Some(1), "and it's counted");
}

/// "Couldn't tell" never opens, and never claims a cloud either.
#[test]
fn a_photo_nothing_can_place_is_neither_opened_nor_counted_nor_failed() {
    let library = Library::with(
        &["a.jpg"],
        CloudFolder::new().with(&photo("a.jpg"), BytesPlace::Unknown),
    );

    assert_eq!(library.full_pass(), 0);

    assert_eq!(library.files.opened(), Vec::<String>::new());
    assert!(library.row("a.jpg").is_none());
    assert_eq!(library.folder().online_only, Some(0));
}

#[test]
fn a_photo_that_comes_down_is_indexed_by_the_next_tick_or_the_next_pass() {
    let library = Library::with(&["a.jpg", "b.jpg"], online_only(&["a.jpg", "b.jpg"]));
    library.full_pass();
    assert_eq!(library.live_tick(), 0, "still in the cloud");

    library.files.set(&photo("a.jpg"), BytesPlace::OnDevice);
    assert_eq!(library.live_tick(), 1);
    assert_eq!(library.row("a.jpg").expect("indexed").state, EnrichmentState::Done);
    assert_eq!(
        library.folder().online_only,
        Some(1),
        "the tick's folder is counted anew"
    );

    library.files.set(&photo("b.jpg"), BytesPlace::OnDevice);
    assert_eq!(library.full_pass(), 1);
    assert_eq!(
        library.folder(),
        FolderCoverageCounts {
            eligible: 2,
            accounted: 2,
            online_only: Some(0)
        }
    );
}

/// A provider adds a photo without its bytes: the tick indexes nothing, and the folder still holds one
/// more. Else its badge says "1 of 1 images indexed" beside a photo that isn't.
#[test]
fn a_cloud_photo_that_appears_joins_the_folders_total() {
    let library = Library::with(&["here.jpg"], online_only(&["new.jpg"]));
    library.full_pass();
    library.now_holds(&["here.jpg", "new.jpg"]);

    assert_eq!(library.live_tick(), 0);
    assert_eq!(
        library.folder(),
        FolderCoverageCounts {
            eligible: 2,
            accounted: 1,
            online_only: Some(1)
        }
    );

    // And it leaves the total with its file, though no entry went with it.
    library.now_holds(&["here.jpg"]);
    assert_eq!(library.live_tick(), 0);
    assert_eq!(
        library.folder(),
        FolderCoverageCounts {
            eligible: 1,
            accounted: 1,
            online_only: Some(0)
        }
    );
}

/// The seeded entry's date differs from the drive index's, as after a "Remove Download" that touched
/// it, so every pass sees the photo as changed and would re-read it.
#[test]
fn an_indexed_photo_thats_freed_keeps_its_entry_through_everything() {
    let library = Library::with(&["a.jpg"], online_only(&["a.jpg"]));
    seed_media_row(library.data.path(), &photo("a.jpg"));
    let before = library.row("a.jpg");
    assert!(before.is_some());
    let kept = |after: &str| {
        assert_eq!(library.row("a.jpg"), before, "the entry after {after}");
        assert_eq!(
            library.text("a.jpg").as_deref(),
            Some("seeded"),
            "its text after {after}"
        );
        assert_eq!(library.folder().online_only, Some(0), "it IS indexed, after {after}");
    };

    // A full pass runs the whole-store garbage collection too, and each of these a new scheduler,
    // which is what a restart starts with.
    library.full_pass();
    kept("a full pass");
    library.live_tick();
    kept("a live tick");
    cloud_counts::forget(&test_volume_id(ROOT));
    library.full_pass();
    kept("a restart");
    // An OS upgrade's new models make every entry stale at once.
    library
        .scheduler_with(
            ReadingBackend::upgraded(Arc::clone(&library.files)),
            NoopEventSink::shared(),
        )
        .run_pass_blocking(&test_volume_id(ROOT))
        .expect("pass");
    kept("a model upgrade");
    assert_eq!(library.files.opened(), Vec::<String>::new());
}

/// Freed at the worst moment, with an entry to lose: the read says so, and nothing is written.
#[test]
fn an_indexed_photo_freed_under_its_re_read_keeps_its_entry() {
    let library = Library::with(&["a.jpg"], CloudFolder::new().freed_after(1, &photo("a.jpg")));
    seed_media_row(library.data.path(), &photo("a.jpg"));
    let before = library.row("a.jpg");

    library.full_pass();

    assert_eq!(library.row("a.jpg"), before);
    assert_eq!(library.text("a.jpg").as_deref(), Some("seeded"));
    assert_eq!(library.folder().online_only, Some(0));
}

/// The count follows the settings without waiting for the next pass.
#[test]
fn narrowing_or_excluding_takes_the_folders_photos_out_of_the_count() {
    let library = Library::with(&["a.jpg"], online_only(&["a.jpg"]));
    library.full_pass();
    assert_eq!(library.drive_online_only(), Some(1));

    network::config::set_config(config_with(&[], &[]));
    assert_eq!(library.drive_online_only(), Some(0), "the folder isn't chosen any more");

    network::config::set_config(config_with(&[DIR], &[DIR]));
    let _ = library
        .scheduler()
        .retro_delete_excluded_folder(DIR, &[(test_volume_id(ROOT), "/".to_string())]);
    assert_eq!(library.drive_online_only(), Some(0));
    assert_eq!(library.folder().online_only, Some(0));
}

/// A photo the pass has nothing to do for costs no look at the disk.
#[test]
fn an_up_to_date_photo_isnt_asked_about() {
    let library = Library::with(&["a.jpg"], CloudFolder::new());
    library.full_pass();
    let asked = library.files.asked();
    library.full_pass();
    assert_eq!(library.files.asked(), asked);
}
