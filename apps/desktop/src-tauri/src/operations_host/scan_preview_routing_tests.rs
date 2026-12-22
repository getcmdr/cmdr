//! The scan preview's volume pick, through the app's own answers: a source inside a real
//! `.zip` scans the archive's entries (the engine routes it, ❌ never the window's command),
//! and a volume nothing answers for is refused rather than walked on the Mac. The engine's
//! half on fakes is `cmdr-operations`' `scan_preview_routing_tests.rs`; what only the app
//! pins is that its archive route confirms a real file.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use crate::file_system::volume::manager::get_volume_manager;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::wait_until_async;
use cmdr_local::LocalVolume;
use cmdr_operations::testing::app_path_of;
use cmdr_operations::{
    ScanPreviewCancelledEvent, ScanPreviewCompleteEvent, ScanPreviewErrorEvent, ScanPreviewEventSink,
    ScanPreviewProgressEvent, ScanPreviewPurpose, ScanPreviewRefusal,
};

/// Keeps what ended the walk.
#[derive(Default)]
struct EndedSink {
    ended: std::sync::Mutex<bool>,
}

impl ScanPreviewEventSink for EndedSink {
    fn emit_progress(&self, _: ScanPreviewProgressEvent) {}
    fn emit_complete(&self, _: ScanPreviewCompleteEvent) {
        *self.ended.lock().expect("sink mutex") = true;
    }
    fn emit_error(&self, _: ScanPreviewErrorEvent) {
        *self.ended.lock().expect("sink mutex") = true;
    }
    fn emit_cancelled(&self, _: ScanPreviewCancelledEvent) {
        *self.ended.lock().expect("sink mutex") = true;
    }
}

fn register_boot_disk() {
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder("Root", "/", crate::volume_host::host())),
    );
}

/// A real zip holding `a.txt` and `b.txt`.
fn zip_with_two_files(path: &std::path::Path) {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for name in ["a.txt", "b.txt"] {
        writer.start_file(name, opts).expect("start file");
        writer.write_all(b"x").expect("write entry");
    }
    std::fs::write(path, writer.finish().expect("finish zip").into_inner()).expect("write zip");
}

async fn preview(
    volume_id: &str,
    sources: Vec<AppPathBuf>,
) -> (
    Result<String, ScanPreviewRefusal>,
    Option<usize>,
    cmdr_operations::Operations,
) {
    register_boot_disk();
    let engine = super::test_engine();
    let sink = Arc::new(EndedSink::default());
    let started = engine
        .start_scan_preview(
            Arc::clone(&sink) as Arc<dyn ScanPreviewEventSink>,
            uuid::Uuid::new_v4().to_string(),
            sources,
            volume_id.to_string(),
            50,
            ScanPreviewPurpose::Transfer,
            cmdr_fs::os_junk_files::OsJunkFiles::Include,
        )
        .await
        .map(|started| started.preview_id);
    let Ok(preview_id) = &started else {
        return (started, None, engine);
    };
    wait_until_async(Duration::from_secs(10), "the scan settles", || {
        *sink.ended.lock().expect("sink mutex")
    })
    .await;
    let counted = engine.get_scan_preview_totals(preview_id).map(|t| t.files_total);
    engine.cancel_scan_preview(preview_id);
    (started, counted, engine)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_inside_a_real_zip_scans_the_archives_entries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let zip = dir.path().join("bundle.zip");
    zip_with_two_files(&zip);

    let (_, counted, _) = preview("root", vec![app_path_of(&zip.join("a.txt"))]).await;
    assert_eq!(counted, Some(1), "the zip's entry, not the disk's nothing");

    // The `.zip` file itself is one plain file.
    let (_, counted, _) = preview("root", vec![app_path_of(&zip)]).await;
    assert_eq!(counted, Some(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_local_source_takes_the_local_walk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("plain.txt");
    std::fs::write(&file, b"x").expect("a file");

    let (_, counted, _) = preview("root", vec![app_path_of(&file)]).await;
    assert_eq!(counted, Some(1));
}

/// A phone unplugged under a search-results pane leaves an id no volume answers for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_nothing_answers_for_is_refused_never_walked_locally() {
    let source = cmdr_fs::app_path!("/sdcard/DCIM/Camera/a.jpg").to_owned();
    let (started, _, _) = preview("an-unplugged-phone", vec![source]).await;
    assert!(
        matches!(&started, Err(ScanPreviewRefusal::SourceNotConnected { volume_id }) if volume_id == "an-unplugged-phone"),
        "{started:?}"
    );
}
