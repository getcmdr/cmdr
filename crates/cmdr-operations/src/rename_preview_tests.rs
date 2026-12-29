//! A local move that renames in place never waits on the scan preview it was handed
//! (#1949): the same-filesystem engine builds its tree from the sources, so the walk
//! was pure delay (19 s for 200,000 files). A move the probe can't prove a rename keeps
//! waiting, as before. Driven through the real `local_move_start` and manager.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::OperationEventSink;
use super::event_sinks::CollectorEventSink;
use super::scan_cache::{PreviewClaim, ScanOutcome, ScanPreviewState};
use super::testing::TestOperations;
use super::types::WriteOperationConfig;

const WAIT: Duration = Duration::from_secs(5);

fn unique(label: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("rename-preview-{label}-{n}-{:?}", std::thread::current().id())
}

/// A preview still walking, the state a dialog leaves when the person confirms early.
fn register_in_flight(engine: &TestOperations, preview_id: &str) {
    engine.stores().previews().register_preview(
        preview_id.to_string(),
        Arc::new(ScanPreviewState {
            cancelled: std::sync::atomic::AtomicBool::new(false),
            progress_interval: Duration::from_millis(50),
            leaves_out: cmdr_fs::volume::LeftOutFiles::default(),
        }),
    );
}

/// `src/a.bin` and an empty `dst/`, both in one scratch folder (one filesystem).
fn fixture(label: &str) -> (TestDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = TestDir::new(label);
    let (src, dst) = (dir.join("src"), dir.join("dst"));
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::create_dir_all(&dst).expect("create dst");
    std::fs::write(src.join("a.bin"), b"a").expect("write a");
    (dir, src, dst)
}

async fn start_move(
    engine: &TestOperations,
    events: &Arc<CollectorEventSink>,
    src: &std::path::Path,
    dst: &std::path::Path,
    preview_id: &str,
) -> OperationId {
    let start = engine
        .local_move_start(
            crate::StartClock::new("move start"),
            Arc::clone(events) as Arc<dyn OperationEventSink>,
            vec![src.join("a.bin")],
            dst.to_path_buf(),
            WriteOperationConfig {
                preview_id: Some(preview_id.to_string()),
                ..WriteOperationConfig::default()
            },
            vec![test_volume_id(&unique("vol"))],
            None,
            Initiator::User,
            None,
            None,
        )
        .await
        .expect("move starts");
    OperationId::from_wire(start.operation_id)
}

/// The preview never settles here, so a move that waited on it would never finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_frees_its_preview_and_moves_without_waiting() {
    let engine = TestOperations::new();
    let (_dir, src, dst) = fixture("rename-preview-frees");
    let preview_id = unique("preview");
    register_in_flight(&engine, &preview_id);

    let events = Arc::new(CollectorEventSink::new());
    let op_id = start_move(&engine, &events, &src, &dst, &preview_id).await;

    assert!(
        !engine.manager().is_in_scan_wait(&op_id),
        "a rename must not park on a walk it never reads"
    );
    wait_until_async(WAIT, "the move to complete with its preview still walking", || {
        !events.complete.lock().expect("collector mutex").is_empty()
    })
    .await;
    assert!(dst.join("a.bin").exists(), "the file must land");
    assert!(!src.join("a.bin").exists(), "a move leaves no source behind");
    assert!(
        matches!(
            engine
                .stores()
                .previews()
                .claim_preview(&preview_id, &OperationId::from_wire(unique("anyone"))),
            PreviewClaim::Unknown
        ),
        "the preview must be freed, not left walking for nobody"
    );
}

/// A move the probe can't prove a rename (here a folder with no identity, the
/// Windows-without-id case) keeps waiting on its preview, exactly as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_cant_prove_a_rename_still_waits_on_its_preview() {
    let engine = TestOperations::new();
    let (_dir, src, dst) = fixture("rename-preview-waits");
    let preview_id = unique("preview");
    register_in_flight(&engine, &preview_id);
    let hidden = cmdr_fs::testing::hide_identity_of(&[&src]);

    let events = Arc::new(CollectorEventSink::new());
    let op_id = start_move(&engine, &events, &src, &dst, &preview_id).await;
    drop(hidden);

    assert!(
        engine.manager().is_in_scan_wait(&op_id),
        "without proof of a rename, the move must wait on the walk"
    );
    engine
        .stores()
        .previews()
        .settle_preview(&preview_id, ScanOutcome::Complete, None);
    wait_until_async(WAIT, "the move to complete", || {
        !events.complete.lock().expect("collector mutex").is_empty()
    })
    .await;
    assert!(dst.join("a.bin").exists(), "the file must land once the walk settles");
}
