//! Pipes, sockets, and devices: a copy and a move leave them out and say so, whether they walk for
//! themselves or start from the walk a dialog showed.

use std::fs;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::event_sinks::{CollectorEventSink, CollectorScanPreviewSink, ScanPreviewEventSink};
use crate::scan_cache::ScanPreviewState;
use crate::scan_preview::run_scan_preview;
use crate::scan_watchdog::{ScanTarget, ScanWatchdog};
use crate::testing::TestOperations;
use crate::transfer::move_op::test_support::move_with_staging;
use crate::types::{ScanPreviewPurpose, SkipCause};
use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::types::SkipReason;

/// `src/{file.txt, inside|}` and `picked|`.
struct Tree {
    _tmp: tempfile::TempDir,
    sources: [PathBuf; 2],
    pipes: [PathBuf; 2],
    dst: PathBuf,
}

fn plant() -> Tree {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (folder, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    fs::create_dir_all(&folder).expect("the scratch folder takes it");
    fs::create_dir_all(&dst).expect("the scratch folder takes it");
    fs::write(folder.join("file.txt"), "x").expect("the scratch folder takes it");
    let pipes = [folder.join("inside"), tmp.path().join("picked")];
    for pipe in &pipes {
        let name = std::ffi::CString::new(pipe.to_str().expect("UTF-8")).expect("no NUL");
        // SAFETY: `name` is a NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }
    Tree {
        sources: [folder, pipes[1].clone()],
        pipes,
        dst,
        _tmp: tmp,
    }
}

/// The walk the window's dialog runs, kept under `preview_id` for the operation it starts.
fn walk_for_a_dialog(engine: &TestOperations, preview_id: &str, sources: &[PathBuf]) {
    let state = Arc::new(ScanPreviewState {
        cancelled: AtomicBool::new(false),
        progress_interval: Duration::from_millis(50),
        leaves_out: cmdr_fs::volume::LeftOutFiles::default(),
    });
    let events: Arc<dyn ScanPreviewEventSink> = Arc::new(CollectorScanPreviewSink::new());
    let watchdog = ScanWatchdog::start(
        engine,
        preview_id.to_string(),
        ScanTarget::of(sources, &test_volume_id("test")),
        Duration::from_secs(600),
        Arc::clone(&state),
        Arc::clone(&events),
    );
    let purpose = ScanPreviewPurpose::Transfer;
    run_scan_preview(
        engine,
        events,
        preview_id.to_string(),
        sources.to_vec(),
        state,
        purpose,
        watchdog,
    );
}

/// ❗ A pipe or a socket has nothing to copy, and the operation says it stayed: a script or a person who
/// deletes the source after a clean copy would take it along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_special_file_is_a_counted_skip_wherever_it_sits_and_whoever_walked() {
    for (moves, from_a_dialog) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("moves: {moves}, from a dialog: {from_a_dialog}");
        let engine = TestOperations::new();
        let tree = plant();
        if from_a_dialog {
            walk_for_a_dialog(&engine, "special-files", &tree.sources);
        }
        let config = WriteOperationConfig {
            preview_id: from_a_dialog.then(|| "special-files".to_string()),
            ..WriteOperationConfig::default()
        };
        let events = Arc::new(CollectorEventSink::new());
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));
        let id = OperationId::from_wire("op-special-files");
        match moves {
            false => copy_files_with_progress_inner(&*events, &id, &state, &tree.sources, &tree.dst, &config),
            true => move_with_staging(&*events, &id, &state, &tree.sources, &tree.dst, &config, 0),
        }
        .unwrap_or_else(|error| panic!("{case}: the rest goes: {error:?}"));

        let complete = events.complete.lock().unwrap();
        assert_eq!(complete[0].files_skipped, 2, "{case}");
        let reasons = complete[0].skip_reasons.iter().map(|said| (said.reason, said.count));
        assert_eq!(reasons.collect::<Vec<_>>(), [(SkipReason::NoContent, 2)], "{case}");
        let top_level = complete[0].top_level_skipped.expect("the picked one is counted");
        assert_eq!((top_level.files, top_level.folders), (1, 0), "{case}");
        // It was there all along, so it's no newcomer.
        assert!(complete[0].appeared_during_move.is_none(), "{case}");

        let left_out = state.skips.snapshot();
        let mut left_out: Vec<_> = (left_out.items.iter())
            .map(|item| (item.path.clone(), item.reason))
            .collect();
        left_out.sort_by_key(|(path, _)| !path.ends_with("inside"));
        let named =
            (tree.pipes.each_ref()).map(|pipe| (pipe.to_str().expect("UTF-8").to_string(), SkipCause::SpecialFile));
        assert_eq!(left_out, named, "{case}");

        assert!(tree.dst.join("src/file.txt").exists(), "{case}");
        assert_eq!(tree.sources[0].join("file.txt").exists(), !moves, "{case}");
        for pipe in &tree.pipes {
            assert!(fs::symlink_metadata(pipe).is_ok(), "{case}: {}", pipe.display());
        }
    }
}
