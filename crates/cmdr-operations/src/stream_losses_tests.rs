//! A drive that can't hold extra data streams (#1841): what the completion says, what the dialog
//! hears before anything moves, and that a drive which keeps them says nothing. No test may mount
//! a FAT stick, so `drop_all_for_test` plays one: the copy itself then runs on NTFS, and the count
//! is off the source either way.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::TestDir;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::types::WriteOperationConfig;

/// A drive that keeps streams, or that can't say (every macOS and Linux one), drops none.
#[test]
fn a_drive_that_doesnt_say_it_drops_streams_drops_none() {
    let dir = TestDir::new("stream_losses_volume");
    let streams = DestinationStreams::default();
    assert!(!streams.drops_at(&dir.join("to come").join("a.txt")));
}

/// An ordinary copy onto a stick holds nothing to lose, so it says nothing.
#[test]
fn a_copy_of_plain_files_onto_a_drive_without_streams_says_nothing() {
    let dir = TestDir::new("stream_losses_plain");
    let (src, dst) = (dir.join("src"), dir.join("dst"));
    fs::create_dir_all(src.join("sub")).expect("a tree");
    fs::write(src.join("sub").join("a.txt"), "a").expect("a file");
    fs::create_dir(&dst).expect("dst");
    let engine = TestOperations::new();
    let state = engine.new_operation_state(Duration::ZERO);
    state.destination_streams.drop_all_for_test();
    let sink = CollectorEventSink::new();

    copy_files_with_progress_inner(
        &sink,
        "op-plain",
        &Arc::new(state),
        &[src],
        &dst,
        &WriteOperationConfig::default(),
    )
    .expect("the copy");

    let completions = sink.complete.lock().expect("the completions");
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].metadata_left_behind, None);
}

/// The dialog's question ends when its preview goes, and one for no preview finds nothing.
#[test]
fn a_preview_that_is_gone_holds_no_stream() {
    let engine = TestOperations::new();
    assert_eq!(engine.stream_in_preview("nobody's preview"), None);
    let dir = TestDir::new("stream_losses_gone");
    fs::write(dir.join("a.txt"), "a").expect("a file");
    engine.register_local_root();
    assert_eq!(
        engine.find_stream_left_behind("nobody's preview", "root", &crate::testing::app_path_of(&dir)),
        None
    );
}

/// A transfer's finished scan of `source` on `volume_id`.
async fn finished_scan(engine: &TestOperations, volume_id: &str, source: &Path) -> String {
    let sink = Arc::new(crate::event_sinks::CollectorScanPreviewSink::new());
    let started = engine
        .start_scan_preview(
            Arc::clone(&sink) as Arc<dyn crate::event_sinks::ScanPreviewEventSink>,
            uuid::Uuid::new_v4().to_string(),
            vec![crate::testing::app_path_of(source)],
            volume_id.to_string(),
            50,
            crate::types::ScanPreviewPurpose::Transfer,
            cmdr_fs::os_junk_files::OsJunkFiles::Skip,
        )
        .await
        .expect("the scan starts");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(30), "the scan's end", || {
        !sink.complete.lock().expect("the completions").is_empty()
    })
    .await;
    started.preview_id
}

/// Every drive but the boot one is scanned through its volume, which counts files and lists none.
/// The look still asks each item, in a folder too, and nothing the transfer leaves out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_look_reaches_every_item_on_the_boot_drive_and_on_another() {
    let dir = TestDir::new("stream_losses_second_drive");
    let work = dir.join("work");
    fs::create_dir_all(work.join("sub")).expect("a tree");
    for name in ["a.txt", "sub/deep.txt", "sub/.DS_Store"] {
        fs::write(work.join(name), name).expect("a file");
    }
    let engine = TestOperations::new();
    engine.register_local_root();
    let other = cmdr_local::LocalVolume::local_folder("Data", dir.to_path_buf(), engine.host().volume_host().clone());
    engine.volumes().register("data-drive", Arc::new(other));

    for volume_id in ["root", "data-drive"] {
        for (wanted, found) in [
            ("a.txt", Some("a.txt")),
            ("deep.txt", Some("deep.txt")),
            ("sub", Some("sub")),
            ("work", Some("work")),
            ("nowhere", None),
            (".DS_Store", None),
        ] {
            let preview = finished_scan(&engine, volume_id, &work).await;
            let holds = |path: &Path| path.file_name().is_some_and(|name| name == wanted);
            assert_eq!(
                engine.first_in_preview(&preview, holds).as_deref(),
                found,
                "{wanted} on {volume_id}"
            );
        }
    }
}

/// The real streams, through the real engines.
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
mod on_ntfs {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::event_sinks::{CollectorScanPreviewSink, ScanPreviewEventSink};
    use crate::scan_cache::ScanPreviewState;
    use crate::scan_preview::run_scan_preview;
    use crate::scan_watchdog::{SCAN_INACTIVITY_LIMIT, ScanTarget, ScanWatchdog};
    use crate::state::WriteOperationState;
    use crate::transfer::move_op::test_support::run_cross_fs_move_on;
    use crate::types::{
        ConflictResolution, LostMetadata, LostMetadataClass, MetadataLeftBehind, ScanPreviewPurpose,
        WriteOperationConfig,
    };

    fn write_stream(item: &Path, name: &str) {
        let mut stream = item.as_os_str().to_owned();
        stream.push(":");
        stream.push(name);
        fs::write(stream, "another app's data").expect("a named stream");
    }

    /// A transfer dialog's scan preview of `sources`, walked to its end.
    fn finished_preview(engine: &TestOperations, sources: Vec<PathBuf>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let state = Arc::new(ScanPreviewState {
            cancelled: std::sync::atomic::AtomicBool::new(false),
            progress_interval: Duration::from_millis(200),
            os_junk: cmdr_fs::os_junk_files::OsJunkFiles::Include,
        });
        let events = Arc::new(CollectorScanPreviewSink::new());
        let watchdog = ScanWatchdog::start(
            engine,
            id.clone(),
            ScanTarget::of(&sources, cmdr_fs::volume::DEFAULT_VOLUME_ID),
            SCAN_INACTIVITY_LIMIT,
            Arc::clone(&state),
            Arc::clone(&events) as Arc<dyn ScanPreviewEventSink>,
        );
        run_scan_preview(
            engine,
            events,
            id.clone(),
            sources,
            state,
            ScanPreviewPurpose::Transfer,
            watchdog,
        );
        id
    }

    fn holds(item: &Path) -> bool {
        holds_extra_stream_at(item)
    }

    /// `src/work/` with a stream of its own, holding `tagged.txt` (a named stream), `web.txt`
    /// (the download mark alone), and `plain.txt`; and an empty `dst`.
    fn fixture() -> (TestDir, PathBuf, PathBuf) {
        let dir = TestDir::new("stream_losses");
        let work = dir.join("src").join("work");
        fs::create_dir_all(&work).expect("work");
        for name in ["tagged.txt", "web.txt", "plain.txt"] {
            fs::write(work.join(name), name).expect("a file");
        }
        write_stream(&work, "folder-tags");
        write_stream(&work.join("tagged.txt"), "extra");
        write_stream(&work.join("web.txt"), "Zone.Identifier");
        let dst = dir.join("dst");
        fs::create_dir(&dst).expect("dst");
        (dir, work, dst)
    }

    fn state(engine: &TestOperations, onto_fat: bool) -> Arc<WriteOperationState> {
        let state = engine.new_operation_state(Duration::ZERO);
        if onto_fat {
            state.destination_streams.drop_all_for_test();
        }
        Arc::new(state)
    }

    fn left_behind(sink: &CollectorEventSink) -> Option<MetadataLeftBehind> {
        let completions = sink.complete.lock().expect("the completions");
        assert_eq!(completions.len(), 1, "one completion");
        completions[0].metadata_left_behind.clone()
    }

    /// The file and the folder, ❌ not the download mark's file.
    fn two_items_lost_streams() -> Option<MetadataLeftBehind> {
        Some(MetadataLeftBehind {
            classes: vec![LostMetadata {
                class: LostMetadataClass::AlternateStreams,
                item_count: 2,
            }],
        })
    }

    fn copied(work: &Path, dst: &Path, onto_fat: bool) -> Option<MetadataLeftBehind> {
        let engine = TestOperations::new();
        let sink = CollectorEventSink::new();
        copy_files_with_progress_inner(
            &sink,
            "op-streams",
            &state(&engine, onto_fat),
            &[work.to_path_buf()],
            dst,
            &WriteOperationConfig::default(),
        )
        .expect("the copy");
        left_behind(&sink)
    }

    #[test]
    fn a_copy_onto_a_drive_without_streams_says_what_stayed_behind() {
        let (_dir, work, dst) = fixture();
        assert_eq!(copied(&work, &dst, true), two_items_lost_streams());
    }

    #[test]
    fn a_copy_onto_ntfs_keeps_a_files_streams_and_says_nothing() {
        let (_dir, work, dst) = fixture();
        assert_eq!(copied(&work, &dst, false), None);
        assert!(holds(&dst.join("work").join("tagged.txt")));
    }

    /// A move deletes the originals, so the count is taken before it does.
    #[test]
    fn a_move_between_drives_says_it_too() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        let state = state(&engine, true);
        let sources = [work.clone()];
        let sink =
            run_cross_fs_move_on(&state, &sources, &dst, ConflictResolution::Stop, "op-streams").expect("the move");
        assert_eq!(left_behind(&sink), two_items_lost_streams());
        assert!(!work.exists(), "the originals went");
    }

    /// The dialog's look through a finished preview names one item, skips the download mark, and
    /// says nothing for a drive that keeps streams.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_finished_preview_names_an_item_that_holds_a_stream() {
        let (_dir, work, dst) = fixture();
        let engine = TestOperations::new();
        engine.register_local_root();
        for (sources, found) in [
            (vec![work.join("web.txt"), work.join("plain.txt")], None),
            (
                vec![work.join("plain.txt"), work.join("tagged.txt")],
                Some("tagged.txt"),
            ),
            (vec![work.clone()], Some("tagged.txt")),
        ] {
            let preview = finished_preview(&engine, sources);
            assert_eq!(engine.stream_in_preview(&preview).as_deref(), found);
            assert_eq!(
                engine.find_stream_left_behind(&preview, "root", &crate::testing::app_path_of(&dst)),
                None,
                "NTFS keeps them"
            );
        }
    }
}
