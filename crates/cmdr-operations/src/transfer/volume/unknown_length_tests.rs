//! A copy of a source whose exact length shows only at its end (a single
//! `.gz`), and what a known-length copy keeps doing beside it.
//!
//! The doubles: [`RecordingDest`] notes the length every write was declared
//! with; everything else is an ordinary `InMemoryVolume`.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{copy_volumes_with_progress, forward_volume_methods};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{VolumeCopyConfig, WriteOperationPhase, WriteProgressEvent};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    InMemoryVolume, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, VolumeReadStream, WriteMode,
};

/// A destination that notes the length each write was declared with.
struct RecordingDest {
    inner: Arc<InMemoryVolume>,
    declared: Mutex<Vec<StreamLength>>,
}

impl RecordingDest {
    fn over(inner: Arc<InMemoryVolume>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            declared: Mutex::new(Vec::new()),
        })
    }

    fn declared(&self) -> Vec<StreamLength> {
        self.declared.lock_ignore_poison().clone()
    }
}

impl Volume for RecordingDest {
    forward_volume_methods!(
        inner => name,
        root,
        lane_key,
        list_directory,
        get_metadata,
        exists,
        is_directory,
        create_file,
        create_directory,
        create_directory_all,
        delete,
        rename,
        get_space_info,
        local_path,
        supports_streaming,
        supports_unknown_length_writes,
        supports_export,
        supports_local_fs_access,
        operations_are_local,
        max_concurrent_ops,
        create_directory_errors_on_existing_dir,
        scan_for_copy,
        scan_for_copy_batch,
        scan_for_conflicts,
        open_read_stream,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        self.declared.lock_ignore_poison().push(length);
        self.inner.write_from_stream(dest, mode, length, stream, on_progress)
    }
}

const BYTES: &[u8] = b"a file whose length the source knows";

fn volume(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000))
}

/// Copies `/log.txt` from `source` into `dest`'s `/inbox`, and hands back the
/// progress events it sent.
async fn copy_log(source: Arc<dyn Volume>, dest: Arc<dyn Volume>) -> Vec<WriteProgressEvent> {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let events = Arc::new(CollectorEventSink::new());
    dest.create_directory(app_path!("/inbox")).await.unwrap();
    let paths = [PathBuf::from("/log.txt")];
    copy_volumes_with_progress(
        Arc::clone(&events) as Arc<dyn crate::event_sinks::OperationEventSink>,
        "op-unknown-len",
        &state,
        source,
        &crate::testing::app_paths_of(&paths),
        dest,
        &crate::testing::app_path_of(Path::new("/inbox")),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("the copy lands");
    events.progress.lock_ignore_poison().clone()
}

fn copying(events: &[WriteProgressEvent]) -> Vec<&WriteProgressEvent> {
    events
        .iter()
        .filter(|event| event.phase == WriteOperationPhase::Copying)
        .collect()
}

/// A source that knows its length declares exactly that to the destination,
/// which is what holds it to the length (`source_reads.rs`).
#[tokio::test]
async fn a_known_length_source_declares_its_exact_length() {
    let source = volume("Source");
    source.create_file(app_path!("/log.txt"), BYTES).await.unwrap();
    let dest = RecordingDest::over(volume("Dest"));

    copy_log(source, Arc::clone(&dest) as Arc<dyn Volume>).await;

    assert_eq!(dest.declared(), vec![StreamLength::Known(BYTES.len() as u64)]);
}

/// A known-length copy's bar fills against its exact total, never steps back,
/// and ends on it.
#[tokio::test]
async fn a_known_length_copy_reports_progress_against_its_exact_total() {
    let source = volume("Source");
    source.create_file(app_path!("/log.txt"), BYTES).await.unwrap();

    let events = copy_log(source, volume("Dest")).await;

    let copying = copying(&events);
    assert!(!copying.is_empty(), "a copy reports its progress");
    let total = BYTES.len() as u64;
    assert!(copying.iter().all(|event| event.bytes_total == total), "{copying:?}");
    assert!(
        copying.windows(2).all(|pair| pair[0].bytes_done <= pair[1].bytes_done),
        "the bar never steps back: {copying:?}"
    );
    assert_eq!(copying.last().map(|event| event.bytes_done), Some(total));
}
