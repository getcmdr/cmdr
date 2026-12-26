//! A local copy stopped before its first file (#2462): it says `write-cancelled` once, copies
//! nothing, and leaves nothing it made. Each cell runs the real start and stops it from the
//! event that marks the place, so no cell waits on a clock.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId};

use crate::event_sinks::{CollectorEventSink, CollectorScanPreviewSink};
use crate::host::{OperationEventSink, SinkDecorator};
use crate::testing::{TestOperationLog, TestOperations, app_paths_of};
use crate::types::{ScanPreviewPurpose, WriteOperationConfig, WriteOperationPhase, WriteProgressEvent};

const WAIT: Duration = Duration::from_secs(5);

/// Where the stop lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The last source is checked: before the preview is read back, or the sources are walked.
    SourcesChecked,
    /// The walk's last word: before the space check. A copy with a preview has none.
    Walked,
    /// Everything is prepared, folders claimed for duplicates included.
    Prepared,
}

struct StopsAt {
    engine: crate::Operations,
    inner: Arc<CollectorEventSink>,
    place: Place,
    rollback: bool,
}

impl SinkDecorator for StopsAt {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        let through = event.files_total > 0 && event.files_done == event.files_total;
        let here = match self.place {
            Place::SourcesChecked => event.phase == WriteOperationPhase::Preparing && through,
            Place::Walked => event.phase == WriteOperationPhase::Scanning && through,
            Place::Prepared => event.phase == WriteOperationPhase::Copying,
        };
        if here {
            let id = OperationId::from_wire(event.operation_id.as_str());
            self.engine.cancel_write_operation(&id, self.rollback);
        }
        self.inner.emit_progress(event);
    }
}

/// Copies a file and a folder from `from` into `to`, stopped at `place`, and checks everything
/// but the disk.
async fn stopped(place: Place, rollback: bool, previewed: bool, from: &Path, to: &Path) {
    let what = format!("{place:?}, rollback {rollback}, previewed {previewed}");
    let log = TestOperationLog::new("copy-cancel-before-first");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    std::fs::create_dir_all(from.join("docs")).expect("seed");
    std::fs::write(from.join("a.txt"), b"a").expect("seed");
    std::fs::write(from.join("docs").join("b.txt"), b"b").expect("seed");
    let sources = vec![from.join("a.txt"), from.join("docs")];
    if previewed {
        let sink = Arc::new(CollectorScanPreviewSink::new());
        let (purpose, junk) = (ScanPreviewPurpose::Transfer, OsJunkFiles::Include);
        engine
            .start_scan_preview(
                Arc::clone(&sink) as Arc<_>,
                "preview".into(),
                app_paths_of(&sources),
                "root".into(),
                0,
                purpose,
                junk,
            )
            .await
            .expect("the preview starts");
        wait_until_async(WAIT, "the preview", || !sink.complete.lock_ignore_poison().is_empty()).await;
    }
    let heard = Arc::new(CollectorEventSink::new());
    let started = engine
        .copy_files_start(
            Arc::new(StopsAt {
                engine: (*engine).clone(),
                inner: Arc::clone(&heard),
                place,
                rollback,
            }),
            sources,
            to.to_path_buf(),
            WriteOperationConfig {
                preview_id: previewed.then(|| "preview".into()),
                // Every source and every walked entry is a tick.
                progress_interval_ms: 0,
                ..WriteOperationConfig::default()
            },
            vec![],
            None,
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("the copy starts");
    wait_until_async(WAIT, "the copy to settle", || {
        !heard.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let cancelled = heard.cancelled.lock_ignore_poison();
    assert_eq!(cancelled.len(), 1, "{what}: one write-cancelled");
    assert_eq!(cancelled[0].files_processed, 0, "{what}");
    assert!(heard.complete.lock_ignore_poison().is_empty(), "{what}");
    assert!(heard.errors.lock_ignore_poison().is_empty(), "{what}");
    assert!(heard.source_items_done.lock_ignore_poison().is_empty(), "{what}");
    if place != Place::Prepared {
        let progress = heard.progress.lock_ignore_poison();
        assert!(
            progress.iter().all(|event| event.phase != WriteOperationPhase::Copying),
            "{what}: it stops at its next step, ❌ never after all of them"
        );
    }
    let conn = open_read_connection(log.db()).expect("the log reads");
    let row = read_operation(&conn, &OperationId::from_wire(&started.operation_id))
        .expect("the log reads")
        .expect("journaled");
    assert_eq!(row.execution_status, ExecutionStatus::Canceled, "{what}");
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .expect("the folder reads")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

const CELLS: [(Place, bool); 5] = [
    (Place::SourcesChecked, true),
    (Place::SourcesChecked, false),
    (Place::Walked, false),
    (Place::Prepared, true),
    (Place::Prepared, false),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_first_file_leaves_the_destination_as_it_was() {
    for (place, previewed) in CELLS {
        for rollback in [false, true] {
            let dir = TestDir::new("copy_cancel_before_first");
            let to = dir.join("to");
            std::fs::create_dir(&to).expect("seed");
            stopped(place, rollback, previewed, &dir.join("from"), &to).await;
            assert!(names_in(&to).is_empty(), "{place:?}, rollback {rollback}");
            assert_eq!(names_in(&dir.join("from")), ["a.txt", "docs"]);
        }
    }
}

/// The copy made its destination, folders above it included, so they go too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_first_file_takes_the_new_destination_folder_back() {
    for (place, previewed) in CELLS {
        for rollback in [false, true] {
            let dir = TestDir::new("copy_cancel_new_destination");
            stopped(place, rollback, previewed, &dir.join("from"), &dir.join("new/deeper")).await;
            assert_eq!(names_in(&dir), ["from"], "{place:?}, rollback {rollback}");
        }
    }
}

/// Duplicating in place claims `docs (1)` before the first file, and a stop gives it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_first_file_gives_a_claimed_duplicate_back() {
    for (place, previewed) in CELLS {
        for rollback in [false, true] {
            let dir = TestDir::new("copy_cancel_duplicate");
            stopped(place, rollback, previewed, &dir.join("from"), &dir.join("from")).await;
            assert_eq!(
                names_in(&dir.join("from")),
                ["a.txt", "docs"],
                "{place:?}, rollback {rollback}"
            );
        }
    }
}
