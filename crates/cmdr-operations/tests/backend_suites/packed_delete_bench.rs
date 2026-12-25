//! What "Move into the archive" costs on a server: the permanent delete of a folder of small
//! files, right after the compress that packed them. A measurement, run by hand, never asserting
//! a duration. The numbers and how they were taken: `docs/notes/packed-delete-last-look.md`.
//!
//! ```bash
//! apps/desktop/test/smb-servers/start.sh minimal   # and sftp-servers, webdav-servers
//! cargo test --release -p cmdr-operations --test backend_suites packed_delete_bench \
//!   -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `CMDR_BENCH_FILES` (default 2,000) and `CMDR_BENCH_REPS` (default 5) are optional.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{OperationEventSink, VolumeCopyConfig, WriteOperationConfig};

use super::network_safety_test_support::Registered;
use super::network_semantics_test_support::local_volume;
use super::network_transfer_test_support::{clean_deep, place_on};
use super::suite_host::suite_engine;

/// Bounds each operation, so a hang ends the run.
const DEADLINE: Duration = Duration::from_secs(600);
/// Longer than a file on a server must be old to be vouched for (`packed_originals.rs`).
const SETTLED: Duration = Duration::from_secs(12);

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(default)
}

async fn finished(events: &CollectorEventSink, what: &str) {
    wait_until_async(DEADLINE, what, || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "{what}: it failed");
}

/// Packs `files` small files off `remote` and times the delete of the originals.
async fn one_run(remote: &Arc<dyn Volume>, dir: &Path, files: usize) -> Duration {
    // allowed-std-join: a bench's scratch folder
    let docs = dir.join("docs");
    remote
        .create_directory(&place_on(&**remote, &docs))
        .await
        .expect("mkdir");
    for n in 0..files {
        // allowed-std-join: a bench's scratch folder
        let file = place_on(&**remote, &docs.join(format!("{n:05}.txt")));
        remote.create_file(&file, b"a small file").await.expect("seed");
    }
    // allowed-test-sleep: the files' age on the server's clock is what this hand-run measurement waits for
    tokio::time::sleep(SETTLED).await;

    let (_archives, local) = local_volume("packed-delete-bench");
    let (source, target) = (
        Registered::new(remote, "bench-server"),
        Registered::new(&local, "bench-local"),
    );
    let sources = vec![place_on(&**remote, &docs)];
    let events = Arc::new(CollectorEventSink::new());
    let packed_by = suite_engine()
        .start_volume_compress(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source.id.clone(),
            sources.clone(),
            target.id.clone(),
            place_on(&*local, Path::new("out.zip")).wire().into_owned(),
            VolumeCopyConfig {
                remember_originals: true,
                ..VolumeCopyConfig::default()
            },
            None,
            Initiator::User,
        )
        .await
        .expect("start the compress")
        .operation_id;
    finished(&events, "the compress").await;

    let events = Arc::new(CollectorEventSink::new());
    let started = Instant::now();
    suite_engine()
        .delete_files_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            sources,
            WriteOperationConfig {
                packed_by: Some(packed_by),
                ..WriteOperationConfig::default()
            },
            Some(source.id.clone()),
            Initiator::User,
            None,
        )
        .await
        .expect("start the delete");
    finished(&events, "the delete").await;
    let took = started.elapsed();
    assert_eq!(
        events.complete.lock_ignore_poison()[0].files_processed,
        files,
        "every original goes"
    );
    source.leave();
    target.leave();
    took
}

#[allow(clippy::print_stdout, reason = "a bench prints its numbers by design")]
async fn measure(server: &str, (remote, dir): (Arc<dyn Volume>, PathBuf)) {
    let (files, reps) = (setting("CMDR_BENCH_FILES", 2_000), setting("CMDR_BENCH_REPS", 5));
    let mut took = Vec::with_capacity(reps);
    for _ in 0..reps {
        took.push(one_run(&remote, &dir, files).await);
    }
    took.sort();
    println!(
        "{server}, files: {files}, runs: {reps}, median {:.2?}, from {:.2?} to {:.2?}",
        took[took.len() / 2],
        took[0],
        took[took.len() - 1]
    );
    clean_deep(remote.as_ref(), &dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
// allowed-out-of-lane-fixture-cell: a measurement that asserts no duration, run by hand
#[ignore = "a measurement, run by hand: needs apps/desktop/test/smb-servers/start.sh"]
async fn packed_delete_bench_smb() {
    measure("SMB", super::smb_test_support::fixture().await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
// allowed-out-of-lane-fixture-cell: a measurement that asserts no duration, run by hand
#[ignore = "a measurement, run by hand: needs apps/desktop/test/sftp-servers/start.sh"]
async fn packed_delete_bench_sftp() {
    measure("SFTP", super::sftp_test_support::fixture("packed-delete-bench").await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
// allowed-out-of-lane-fixture-cell: a measurement that asserts no duration, run by hand
#[ignore = "a measurement, run by hand: needs apps/desktop/test/webdav-servers/start.sh"]
async fn packed_delete_bench_webdav() {
    measure("WebDAV", super::webdav_test_support::fixture().await).await;
}
