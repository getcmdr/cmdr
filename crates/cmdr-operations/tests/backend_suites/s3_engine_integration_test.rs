//! What only S3 can get wrong in the engine: a cancel landing between the parts
//! of a multipart upload, an overwrite cut off before it publishes, a pause
//! between parts, a rollback of what a copy left on a bucket (finished, or
//! cancelled with rollback), and a delete past S3's 1,000-key batch. The requests
//! compared with the dialog's cost estimate are the app's cells
//! (`operations_host/backend_suites/s3_cost_integration_test.rs`).
//!
//! Every scenario takes an `S3Target`: the cells below run them on both Docker
//! fixtures (named for the `s3_integration_` lane), and `s3_live_engine_test.rs`
//! runs the same bodies against real accounts. Multipart cells cut 5 MiB parts
//! (`S3Volume::set_part_floor`), so a few megabytes make several parts.

use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::types::OperationId;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_s3::S3Volume;
use cmdr_s3::volume::testing::{
    GARAGE, S3Target, VERSITYGW, object, recorded_uploads_under, self_describing_bytes, take_sent_requests,
    wait_for_the_ledger_to_settle,
};

use super::network_gated_source_test_support::{gated_files, gated_upload};
use super::network_transfer_test_support::{budget, read_all, run_copy_on, sha256, start_copy};
use super::suite_host::SuiteVolumes;
use super::suite_host::suite_engine;
use super::suite_host::volumes;
use cmdr_operations::testing::{CollectorEventSink, Reversal, TestOperationLog};
use cmdr_operations::{ConflictResolution, OperationEventSink, Operations, VolumeCopyConfig, WriteOperationConfig};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_local::LocalVolume;
use cmdr_operation_log::rollback::{execute_rollback, rollback_operation};
use cmdr_operation_log::types::Initiator;

const MIB: usize = 1024 * 1024;

/// The part floor the multipart cells cut at: S3's own minimum.
const SMALL_PART: u64 = 5 * MIB as u64;

/// How many 64 KiB chunks of the gated source fill one [`SMALL_PART`].
const CHUNKS_PER_PART: usize = SMALL_PART as usize / (64 * 1024);

/// A bucket volume on `target` cutting 5 MiB parts, plus a fresh prefix and
/// its folder's app path.
async fn small_parts(target: &S3Target, label: &str) -> (Arc<S3Volume>, String, PathBuf) {
    let volume = target.connect(Some(target.bucket())).await;
    volume.set_part_floor(SMALL_PART);
    let prefix = target.prefix(label);
    let dir = cmdr_operations::testing::std_view(volume.root()).join(prefix.trim_end_matches('/'));
    (Arc::new(volume), prefix, dir)
}

/// The same volume registered with the suites' volumes under a fresh id,
/// for the entry points that take an id (a delete).
fn register(volume: &Arc<S3Volume>, label: &str) -> String {
    let volume_id = format!("{}-{label}", volume.volume_id());
    volumes().register(&test_volume_id(&volume_id), Arc::clone(volume) as Arc<dyn Volume>);
    volume_id
}

/// Every key left under `prefix`, folder markers included, except the
/// prefix's own marker: a copy into a folder that wasn't there makes it as its
/// destination, and a rollback rightly leaves the destination folder itself.
async fn leftovers(target: &S3Target, prefix: &str) -> Vec<String> {
    let mut keys = target.keys_under(target.bucket(), prefix).await;
    keys.retain(|key| key != prefix);
    keys
}

// ── A cancel between parts ───────────────────────────────────────────

/// ❗ A cancel while a multipart upload is between parts publishes nothing,
/// leaves no unfinished upload on the server (parts are billed forever), and
/// no open record in the ledger.
///
/// The gated source lets one part and a half through, so the upload is past
/// its `CreateMultipartUpload` and its first part when the cancel lands.
pub(super) async fn a_cancel_mid_multipart_leaves_no_object_and_no_upload(target: &S3Target) {
    let (volume, prefix, dir) = small_parts(target, "cancel-multipart").await;
    let source = gated_upload(self_describing_bytes(3 * SMALL_PART as usize, "multipart-cancel")).await;
    let running = start_copy(
        "cancel-mid-multipart",
        Arc::clone(&source.volume),
        vec![PathBuf::from("/big.bin")],
        Arc::clone(&volume) as Arc<dyn Volume>,
        dir.clone(),
        VolumeCopyConfig::default(),
    )
    .await;

    let through = CHUNKS_PER_PART + CHUNKS_PER_PART / 2;
    source.gate.add_permits(through);
    cmdr_fs::testing::wait_until_async(
        budget(Duration::from_secs(6)),
        "the upload to record itself and take a part and a half",
        || {
            source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= through as u64
                && recorded_uploads_under(&volume, &prefix) > 0
        },
    )
    .await;
    suite_engine().cancel_write_operation(&running.operation_id, false);
    source.gate.add_permits(100_000);
    running.settle().await;

    assert!(
        running.events.complete.lock_ignore_poison().is_empty(),
        "the cancel must land mid-upload; the copy completed instead"
    );
    assert!(!running.events.cancelled.lock_ignore_poison().is_empty());
    assert!(
        !volume
            .exists(&cmdr_operations::testing::app_path_of(&dir.join("big.bin")))
            .await,
        "a cancelled multipart upload publishes nothing"
    );
    // The cancel answers once its first abort is sent; the confirming rounds run after it,
    // and only a confirmed abort clears the record. So wait for the record, THEN the server
    // listing is guaranteed clean (asserting the listing first races the rounds).
    wait_for_the_ledger_to_settle(&volume, &prefix).await;
    assert_eq!(
        target.unfinished_uploads(target.bucket(), &prefix).await,
        Vec::<(String, String)>::new(),
        "the cancel aborts the upload, so no part stays billed"
    );
}

// ── An overwrite cut off ─────────────────────────────────────────────

/// ❗ An Overwrite cancelled mid-body never loses the original: off the
/// `refuses_short_body` allowlist it goes as a multipart upload that publishes
/// only at its completion, and on the list as a PUT the provider refuses short.
pub(super) async fn a_cancelled_overwrite_keeps_the_original(target: &S3Target) {
    let (volume, prefix, dir) = small_parts(target, "cancel-overwrite").await;
    let original = self_describing_bytes(300_000, "the-original");
    target
        .seed(target.bucket(), &[object(&format!("{prefix}big.bin"), &original)])
        .await;
    let source = gated_upload(self_describing_bytes(2 * MIB, "the-replacement")).await;

    let running = start_copy(
        "cancel-overwrite",
        Arc::clone(&source.volume),
        vec![PathBuf::from("/big.bin")],
        Arc::clone(&volume) as Arc<dyn Volume>,
        dir.clone(),
        VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    source.gate.add_permits(4);
    cmdr_fs::testing::wait_until_async(
        budget(Duration::from_secs(6)),
        "the overwrite to take four chunks",
        || source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= 4,
    )
    .await;
    suite_engine().cancel_write_operation(&running.operation_id, false);
    source.gate.add_permits(100_000);
    running.settle().await;

    assert!(
        running.events.complete.lock_ignore_poison().is_empty(),
        "the cancel must land mid-body; the overwrite completed instead"
    );
    assert_eq!(
        sha256(&read_all(volume.as_ref(), &dir.join("big.bin")).await),
        sha256(&original),
        "a cut-off overwrite keeps the original whole"
    );
    wait_for_the_ledger_to_settle(&volume, &prefix).await;
    assert!(target.unfinished_uploads(target.bucket(), &prefix).await.is_empty());
}

// ── Pause between parts ──────────────────────────────────────────────

/// A paused multipart copy onto a bucket resumes and lands every byte, with
/// no upload left open.
pub(super) async fn a_paused_upload_resumes_and_lands(target: &S3Target) {
    let (volume, prefix, dir) = small_parts(target, "pause-upload").await;
    let bytes = self_describing_bytes(3 * SMALL_PART as usize + 123, "paused");
    let source = gated_upload(bytes.clone()).await;
    let running = start_copy(
        "pause-upload",
        Arc::clone(&source.volume),
        vec![PathBuf::from("/big.bin")],
        Arc::clone(&volume) as Arc<dyn Volume>,
        dir.clone(),
        VolumeCopyConfig::default(),
    )
    .await;
    // One part through, then the pause, then the rest of the bytes.
    source.gate.add_permits(CHUNKS_PER_PART);
    cmdr_fs::testing::wait_until_async(budget(Duration::from_secs(6)), "the first part to be read", || {
        source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= CHUNKS_PER_PART as u64
    })
    .await;
    assert!(
        cmdr_operations::testing::pause_write_operation(suite_engine(), &running.operation_id),
        "the upload is parked on the gate, so it's still running to pause"
    );
    source.gate.add_permits(100_000);
    assert!(
        running.events.complete.lock_ignore_poison().is_empty(),
        "a paused upload doesn't finish"
    );
    assert!(cmdr_operations::testing::resume_write_operation(
        suite_engine(),
        &running.operation_id
    ));
    running.settle().await;
    running.assert_no_errors();

    assert_eq!(
        sha256(&read_all(volume.as_ref(), &dir.join("big.bin")).await),
        sha256(&bytes)
    );
    assert!(target.unfinished_uploads(target.bucket(), &prefix).await.is_empty());
}

// ── Rollback ─────────────────────────────────────────────────────────

/// The journal a rollback reads, and an engine of the cell's own journaling
/// into it.
fn journaled() -> (Operations, TestOperationLog) {
    let log = TestOperationLog::new("s3-rollback-journal");
    (super::suite_host::engine_journaling_into(&log), log)
}

/// A local folder `tree/` of three files, as a volume.
struct LocalTree {
    _dir: TestDir,
    volume: Arc<dyn Volume>,
    files: Vec<(&'static str, Vec<u8>)>,
}

fn local_tree(label: &str) -> LocalTree {
    let dir = TestDir::new(label);
    std::fs::create_dir_all(dir.join("tree")).expect("making the local tree");
    let files: Vec<(&'static str, Vec<u8>)> = ["a.bin", "b.bin", "c.bin"]
        .into_iter()
        .map(|name| (name, self_describing_bytes(256 * 1024, name)))
        .collect();
    // ❗ Last saved days ago, like any real file: a copy stores that date on each
    // object while a listing shows the upload time, and a tree saved
    // milliseconds before its upload hid that the two differ (#651).
    let saved = std::time::SystemTime::now() - Duration::from_secs(3 * 86_400);
    for (name, bytes) in &files {
        let path = dir.join("tree").join(name);
        std::fs::write(&path, bytes).expect("seeding the local tree");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(saved))
            .expect("dating the local tree");
    }
    let volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "Local",
        &*dir,
        super::suite_host::volume_host(),
    ));
    LocalTree {
        _dir: dir,
        volume,
        files,
    }
}

/// ❗ A finished copy onto a bucket rolls back through the operation log: the
/// reversal verifies each object it wrote and deletes it, leaving the prefix
/// as it found it.
pub(super) async fn a_finished_copy_onto_a_bucket_rolls_back(target: &S3Target) {
    let (engine, journal) = journaled();
    let (volume, prefix, dir) = small_parts(target, "rollback-finished").await;
    let tree = local_tree("s3_rollback_finished");
    let (local, files) = (Arc::clone(&tree.volume), &tree.files);
    let label = format!("s3-rollback-finished-{}", target.name());
    let vm = SuiteVolumes::new();
    vm.register(&test_volume_id(&format!("{label}-source")), Arc::clone(&local));
    vm.register(
        &test_volume_id(&format!("{label}-dest")),
        Arc::clone(&volume) as Arc<dyn Volume>,
    );

    let running = run_copy_on(
        &engine,
        &label,
        Arc::clone(&local),
        vec![PathBuf::from("tree")],
        Arc::clone(&volume) as Arc<dyn Volume>,
        dir.clone(),
    )
    .await;
    for (name, bytes) in files {
        assert_eq!(
            sha256(&read_all(volume.as_ref(), &dir.join("tree").join(name)).await),
            sha256(bytes)
        );
    }

    let writer = journal.writer();
    writer.flush_blocking().expect("the journal flushes");
    let plan = rollback_operation(
        &vm,
        writer,
        &OperationId::from_wire(running.operation_id.as_str()),
        |_plan| Ok(()),
    )
    .unwrap_or_else(|refusal| panic!("the finished copy must be reversible, got {refusal:?}"));
    let reversal = Reversal::on(&engine, "s3-rollback-finished");
    let report = execute_rollback(
        &vm,
        writer,
        &plan.original,
        &plan.inverse_op_id,
        Initiator::User,
        reversal.runner(),
    )
    .await;

    assert_eq!(report.skipped, 0, "every object it wrote is its to remove: {report:?}");
    assert_eq!(
        leftovers(target, &prefix).await,
        Vec::<String>::new(),
        "the rollback leaves the prefix as it found it"
    );
}

/// ❗ A cancel with rollback mid-tree takes back the files that already
/// landed, and the one cut off publishes nothing.
pub(super) async fn a_cancel_with_rollback_takes_back_what_landed(target: &S3Target) {
    let (volume, prefix, dir) = small_parts(target, "rollback-cancelled").await;
    let chunks_each = 4;
    let files: Vec<(String, Vec<u8>)> = ["a.bin", "b.bin", "c.bin"]
        .into_iter()
        .map(|name| {
            (
                format!("/tree/{name}"),
                self_describing_bytes(chunks_each * 64 * 1024, name),
            )
        })
        .collect();
    let source = gated_files(files).await;
    let running = start_copy(
        "rollback-cancelled",
        Arc::clone(&source.volume),
        vec![PathBuf::from("/tree")],
        Arc::clone(&volume) as Arc<dyn Volume>,
        dir.clone(),
        VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    // All but one chunk: at least two files land whole, one is held mid-body.
    let through = 3 * chunks_each - 1;
    source.gate.add_permits(through);
    cmdr_fs::testing::wait_until_async(
        budget(Duration::from_secs(6)),
        "two files to land and the third to be held",
        || {
            let landed = running
                .events
                .progress
                .lock_ignore_poison()
                .iter()
                .map(|event| event.files_done)
                .max()
                .unwrap_or(0);
            landed >= 2 && source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= through as u64
        },
    )
    .await;
    suite_engine().cancel_write_operation(&running.operation_id, true);
    source.gate.add_permits(100_000);
    running.settle().await;

    assert!(
        running.events.complete.lock_ignore_poison().is_empty(),
        "the cancel must land mid-tree; the copy completed instead"
    );
    assert_eq!(
        leftovers(target, &prefix).await,
        Vec::<String>::new(),
        "a rollback takes back every file that landed, and its folder"
    );
    wait_for_the_ledger_to_settle(&volume, &prefix).await;
    assert!(target.unfinished_uploads(target.bucket(), &prefix).await.is_empty());
}

// ── A delete past one batch ──────────────────────────────────────────

/// Objects under the delete cell's folder: one past S3's 1,000-key batch.
const DELETE_COUNT: usize = 1_005;

/// ❗ A folder of 1,005 objects deletes through the app's delete entry point,
/// every object gone and the folder with them.
pub(super) async fn a_folder_of_1005_objects_deletes(target: &S3Target) {
    let (volume, prefix, dir) = small_parts(target, "delete-1005").await;
    let volume_id = register(&volume, &format!("delete-1005-{}", target.name()));
    let keys: Vec<String> = (0..DELETE_COUNT)
        .map(|n| format!("{prefix}folder/f{n:04}.txt"))
        .collect();
    let seeds: Vec<_> = keys.iter().map(|key| object(key, b"x")).collect();
    target.seed(target.bucket(), &seeds).await;
    take_sent_requests(&volume).await;

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .delete_files_start(
            events.clone() as Arc<dyn OperationEventSink>,
            vec![cmdr_operations::testing::app_path_of(&dir.join("folder"))],
            WriteOperationConfig::default(),
            Some(volume_id),
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    cmdr_fs::testing::wait_until_async(budget(Duration::from_secs(60)), "the delete to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let errors: Vec<String> = events
        .errors
        .lock_ignore_poison()
        .iter()
        .map(|e| format!("{:?}", e.error))
        .collect();
    assert!(errors.is_empty(), "the delete reported {errors:?}");

    // ❗ The files go a thousand to a `DeleteObjects` (`Volume::delete_batch_size`),
    // ❌ never a stat, a listing, and a delete per object (3,021 requests for
    // this folder once). What's left: the top-level "is it a folder?" probe (a
    // capped listing and a HEAD; the dialog's preview answers it in the app),
    // the scan's two listing pages, two batches, and the emptied folder's own
    // removal (a capped listing, then a HEAD, since it has no marker). A
    // marker-less folder answers its removal with "not found", so the delete
    // asks once more whether anything is there before counting it as gone
    // (`entry_kind`, one more capped listing: `delete/already_gone.rs`).
    let sent = take_sent_requests(&volume).await;
    let count = |kind: &str| sent.get(kind).copied().unwrap_or(0);
    assert_eq!(count("DeleteObjects"), 2, "{sent:?}");
    assert_eq!(count("DeleteObject"), 0, "{sent:?}");
    assert!(count("HeadObject") <= 2, "{sent:?}");
    assert!(count("ListObjectsV2") <= 5, "{sent:?}");

    assert!(matches!(
        volume
            .list_directory(&cmdr_operations::testing::app_path_of(&dir.join("folder")), None)
            .await,
        Err(VolumeError::NotFound(_))
    ));
    assert_eq!(leftovers(target, &prefix).await, Vec::<String>::new());
}

// ── Cells ────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancel_mid_multipart_leaves_no_object_and_no_upload_on_versitygw() {
    a_cancel_mid_multipart_leaves_no_object_and_no_upload(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancel_mid_multipart_leaves_no_object_and_no_upload_on_garage() {
    a_cancel_mid_multipart_leaves_no_object_and_no_upload(&S3Target::Fixture(GARAGE)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancelled_overwrite_keeps_the_original_on_versitygw() {
    a_cancelled_overwrite_keeps_the_original(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancelled_overwrite_keeps_the_original_on_garage() {
    a_cancelled_overwrite_keeps_the_original(&S3Target::Fixture(GARAGE)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_paused_upload_resumes_and_lands_on_versitygw() {
    a_paused_upload_resumes_and_lands(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_paused_upload_resumes_and_lands_on_garage() {
    a_paused_upload_resumes_and_lands(&S3Target::Fixture(GARAGE)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_finished_copy_onto_a_bucket_rolls_back_on_versitygw() {
    a_finished_copy_onto_a_bucket_rolls_back(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_finished_copy_onto_a_bucket_rolls_back_on_garage() {
    a_finished_copy_onto_a_bucket_rolls_back(&S3Target::Fixture(GARAGE)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancel_with_rollback_takes_back_what_landed_on_versitygw() {
    a_cancel_with_rollback_takes_back_what_landed(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancel_with_rollback_takes_back_what_landed_on_garage() {
    a_cancel_with_rollback_takes_back_what_landed(&S3Target::Fixture(GARAGE)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_folder_of_1005_objects_deletes_on_versitygw() {
    a_folder_of_1005_objects_deletes(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_folder_of_1005_objects_deletes_on_garage() {
    a_folder_of_1005_objects_deletes(&S3Target::Fixture(GARAGE)).await;
}
