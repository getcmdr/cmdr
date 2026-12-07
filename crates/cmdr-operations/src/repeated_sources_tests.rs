//! A source list that names one path more than once acts on it once
//! (`wire_paths::distinct_sources`): an app's drag list can repeat a path, and the
//! copy refused the whole batch as two sources landing on one name (cr#141), while
//! the preview had counted the repeat as a second item.
#![cfg(unix)] // The local POSIX disk the starts run on here.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::types::Initiator;

use super::event_sinks::{CollectorEventSink, CollectorScanPreviewSink, OperationEventSink, ScanPreviewEventSink};
use super::testing::{TestOperations, app_path_of, app_paths_of};
use super::types::{ScanPreviewPurpose, VolumeCopyConfig, WriteOperationConfig};

const WAIT: Duration = Duration::from_secs(10);

fn engine() -> TestOperations {
    let engine = TestOperations::new();
    engine.register_local_root();
    engine
}

/// `a.eml`, `b.eml`, and `c.eml` in `mail/`, and an empty `dest/`.
fn mail(name: &str) -> (TestDir, Vec<PathBuf>, PathBuf) {
    let dir = TestDir::new(name);
    std::fs::create_dir_all(dir.join("mail")).expect("source folder");
    std::fs::create_dir_all(dir.join("dest")).expect("dest folder");
    let files: Vec<PathBuf> = ["a.eml", "b.eml", "c.eml"]
        .iter()
        .map(|name| {
            let path = dir.join("mail").join(name);
            std::fs::write(&path, name.as_bytes()).expect("a fixture file");
            path
        })
        .collect();
    let dest = dir.join("dest");
    (dir, files, dest)
}

/// Each path listed right after itself, as the reported drag list had it.
fn repeated(files: &[PathBuf]) -> Vec<PathBuf> {
    vec![
        files[0].clone(),
        files[0].clone(),
        files[1].clone(),
        files[2].clone(),
        files[2].clone(),
    ]
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read the folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn settled_cleanly(events: &CollectorEventSink) {
    wait_until_async(WAIT, "the operation to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "the operation must succeed: {:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_whose_list_repeats_a_path_copies_it_once() {
    let engine = engine();
    let (_dir, files, dest) = mail("repeated_sources_copy");
    let events = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_copy(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            "root".into(),
            app_paths_of(repeated(&files)),
            "root".into(),
            dest.display().to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("a repeated path is one item, never two landing on one name");
    settled_cleanly(&events).await;
    assert_eq!(names_in(&dest), ["a.eml", "b.eml", "c.eml"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_list_repeats_a_path_moves_it_once() {
    let engine = engine();
    let (_dir, files, dest) = mail("repeated_sources_move");
    let events = Arc::new(CollectorEventSink::new());
    engine
        .move_files_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            app_paths_of(repeated(&files)),
            app_path_of(&dest),
            WriteOperationConfig::default(),
            vec![],
            None,
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("a repeated path is one item");
    settled_cleanly(&events).await;
    assert_eq!(names_in(&dest), ["a.eml", "b.eml", "c.eml"]);
    assert!(files.iter().all(|file| !file.exists()), "every original moved");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_whose_list_repeats_a_path_deletes_it_once() {
    let engine = engine();
    let (_dir, files, _dest) = mail("repeated_sources_delete");
    let events = Arc::new(CollectorEventSink::new());
    engine
        .delete_files_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            app_paths_of(repeated(&files)),
            WriteOperationConfig::default(),
            None,
            Initiator::User,
            None,
        )
        .await
        .expect("a repeated path is one item");
    settled_cleanly(&events).await;
    assert!(files.iter().all(|file| !file.exists()), "every file deleted");
}

/// The preview counts what the operation will do: three files, ❌ never five.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_counts_a_repeated_path_once() {
    let engine = engine();
    let (_dir, files, _dest) = mail("repeated_sources_preview");
    let sink = Arc::new(CollectorScanPreviewSink::new());
    let started = engine
        .start_scan_preview(
            Arc::clone(&sink) as Arc<dyn ScanPreviewEventSink>,
            app_paths_of(repeated(&files)),
            None,
            "root".into(),
            50,
            ScanPreviewPurpose::Transfer,
            cmdr_fs::os_junk_files::OsJunkFiles::Include,
        )
        .expect("the scan starts");
    wait_until_async(WAIT, "the scan's complete event", || {
        !sink.complete.lock().expect("collector mutex").is_empty()
    })
    .await;
    let totals = engine.get_scan_preview_totals(&started.preview_id).expect("the totals");
    assert_eq!(totals.files_total, 3);
    engine.cancel_scan_preview(&started.preview_id);
}

/// The conflict check reports a repeated item's one clash once: two rows for one
/// existing file asked the person about it twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_conflict_check_reports_a_repeated_item_once() {
    use super::conflict_preflight::SourceItemInput;
    let engine = engine();
    let (_dir, files, dest) = mail("repeated_sources_conflicts");
    std::fs::write(dest.join("a.eml"), b"already here").expect("an existing file");
    let item = |name: &str| SourceItemInput {
        name: name.to_string(),
        size: 0,
        modified: None,
        is_directory: false,
    };
    let conflicts = engine
        .scan_volume_for_conflicts_within(
            cmdr_fs::deadline::Deadline::new(WAIT),
            "root".into(),
            vec![
                item("a.eml"),
                item("a.eml"),
                item("b.eml"),
                item("c.eml"),
                item("c.eml"),
            ],
            dest.display().to_string(),
            Some("root".into()),
            Some(app_paths_of(repeated(&files))),
        )
        .await
        .expect("the check answers");
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
}
