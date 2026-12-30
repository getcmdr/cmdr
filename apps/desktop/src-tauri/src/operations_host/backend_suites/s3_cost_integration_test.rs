//! The requests the engine sends to a bucket against what the transfer dialog
//! estimates (`s3_costs`), operation by operation: the estimate is the app's, so these
//! cells are too. The fixture cells are named for the `s3_integration_` lane; the
//! `s3_live_engine_` one runs the same body against real accounts
//! (`apps/desktop/test/s3-servers/live-engine.sh`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{ScannedFile, Volume};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{OperationEventSink, ScanCostFacts, VolumeCopyConfig, WriteOperationConfig};
use cmdr_s3::S3Volume;
use cmdr_s3::volume::testing::{GARAGE, S3Target, VERSITYGW, self_describing_bytes, take_sent_requests};

use super::network_transfer_test_support::{budget, run_copy};
use super::s3_live_matrix_test_support::{Matrix, Needs, live_flows, report};
use super::suite_host::{suite_engine, volume_host, volumes};
use crate::s3_costs::{CostedOperation, planned_workloads};
use crate::test_support::TestDir;

const MIB: usize = 1024 * 1024;

/// `volume` in the registry under a fresh id, for the entry points that take an id.
fn register(volume: &Arc<S3Volume>, label: &str) -> String {
    let volume_id = format!("{}-{label}", volume.volume_id());
    volumes().register(&test_volume_id(&volume_id), Arc::clone(volume) as Arc<dyn Volume>);
    volume_id
}

// ── What the engine sends against what the dialog estimates ──────────

/// One operation's requests: what the engine sent, what the estimate counts.
pub(super) struct RequestComparison {
    pub(super) operation: &'static str,
    pub(super) sent: BTreeMap<&'static str, u64>,
    pub(super) estimated: BTreeMap<&'static str, u64>,
}

impl RequestComparison {
    /// Every request kind where the two disagree, as `kind: sent N,
    /// estimated M`.
    pub(super) fn mismatches(&self) -> Vec<String> {
        let mut kinds: Vec<&&str> = self.sent.keys().chain(self.estimated.keys()).collect();
        kinds.sort();
        kinds.dedup();
        kinds
            .into_iter()
            .filter_map(|kind| {
                let (sent, estimated) = (
                    self.sent.get(*kind).copied().unwrap_or(0),
                    self.estimated.get(*kind).copied().unwrap_or(0),
                );
                (sent != estimated).then(|| format!("{kind}: sent {sent}, estimated {estimated}"))
            })
            .collect()
    }
}

/// The facts a settled scan preview hands the estimate: `files` sizes,
/// `dirs` folders in all, `selected_folders` of them selected, and the
/// selected files' sizes.
fn facts(files: &[usize], dirs: usize, selected_folders: usize, selected_files: &[usize]) -> ScanCostFacts {
    ScanCostFacts {
        files: files.len(),
        dirs,
        bytes: files.iter().map(|len| *len as u64).sum(),
        per_file: Some(
            files
                .iter()
                .map(|len| ScannedFile {
                    size: *len as u64,
                    modified_at: None,
                })
                .collect(),
        ),
        selected_folders,
        selected_file_sizes: selected_files.iter().map(|len| *len as u64).collect(),
    }
}

fn one_workload(mut workloads: Vec<cmdr_s3::cost::Workload>) -> BTreeMap<&'static str, u64> {
    assert_eq!(workloads.len(), 1, "one S3 end, one workload");
    workloads.remove(0).counted_requests()
}

/// Waits out an operation started with `events`, insisting it reported
/// nothing.
async fn settled(events: &CollectorEventSink, what: &str) {
    cmdr_fs::testing::wait_until_async(budget(Duration::from_secs(6)), what, || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let errors: Vec<String> = events
        .errors
        .lock_ignore_poison()
        .iter()
        .map(|e| format!("{:?}", e.error))
        .collect();
    assert!(errors.is_empty(), "{what}: {errors:?}");
}

/// Runs every operation the dialogs price through the engine on `target`, one
/// after another on one folder tree (`batch/` holding a 200 KB file, a 70 MiB
/// one past the part floor, and `sub/` with a third), and answers, for each,
/// the requests the bucket volume sent beside what `s3_costs` estimates:
/// upload, download, a same-bucket copy, a move within the bucket, a rename,
/// a move off the bucket, a delete, and the same for two selected files.
/// The caller decides what to assert: the fixture cells pin every count, the
/// live run reports them.
pub(super) async fn requests_sent_against_the_estimate(target: &S3Target) -> Vec<RequestComparison> {
    let volume = Arc::new(target.connect(Some(target.bucket())).await);
    let prefix = target.prefix("cost");
    let dir = cmdr_operations::testing::std_view(volume.root()).join(prefix.trim_end_matches('/'));
    let remote = Arc::clone(&volume) as Arc<dyn Volume>;
    let volume_id = register(&volume, &format!("cost-{}-{}", target.name(), std::process::id()));
    let local_dir = TestDir::new("s3_cost_compare");
    let sizes = [200_000_usize, 70 * MIB, 1_000];
    std::fs::create_dir_all(local_dir.join("batch/sub")).expect("making the local folder");
    for (relative, len) in [
        ("batch/f0.bin", sizes[0]),
        ("batch/f1.bin", sizes[1]),
        ("batch/sub/f2.bin", sizes[2]),
    ] {
        std::fs::write(local_dir.join(relative), self_describing_bytes(len, relative)).expect("seeding a local file");
    }
    let top_files = [3_000_usize, 4_000];
    for (name, len) in [("t0.bin", top_files[0]), ("t1.bin", top_files[1])] {
        std::fs::write(local_dir.join(name), self_describing_bytes(len, name)).expect("seeding a local file");
    }
    let local: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Local", &*local_dir, volume_host()));
    let local_id = format!("cost-local-{}-{}", target.name(), std::process::id());
    volumes().register(&test_volume_id(&local_id), Arc::clone(&local));
    // Destinations the person already has, as the dialogs' are.
    for folder in ["", "copied", "moved", "files"] {
        volume
            .create_directory_all(&cmdr_operations::testing::app_path_of(&dir.join(folder)))
            .await
            .expect("making a destination folder");
    }
    let tree = facts(&sizes, 2, 1, &[]);
    let plan = |operation, source: bool, destination: bool, facts: &ScanCostFacts| {
        one_workload(planned_workloads(
            operation,
            source.then_some(volume.as_ref()),
            destination.then_some(volume.as_ref()),
            facts,
            None,
        ))
    };
    let mut out = Vec::new();
    take_sent_requests(&volume).await;

    run_copy(
        "cost-upload",
        Arc::clone(&local),
        vec![PathBuf::from("batch")],
        Arc::clone(&remote),
        dir.clone(),
    )
    .await;
    out.push(RequestComparison {
        operation: "upload a folder",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Copy, false, true, &tree),
    });

    let back_dir = TestDir::new("s3_cost_download");
    let back: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Local", &*back_dir, volume_host()));
    run_copy(
        "cost-download",
        Arc::clone(&remote),
        vec![dir.join("batch")],
        back,
        PathBuf::from(""),
    )
    .await;
    out.push(RequestComparison {
        operation: "download a folder",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Copy, true, false, &tree),
    });

    run_copy(
        "cost-server-copy",
        Arc::clone(&remote),
        vec![dir.join("batch")],
        Arc::clone(&remote),
        dir.join("copied"),
    )
    .await;
    out.push(RequestComparison {
        operation: "copy a folder within the bucket",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Copy, true, true, &tree),
    });

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .start_volume_move(
            events.clone() as Arc<dyn OperationEventSink>,
            test_volume_id(&volume_id),
            vec![cmdr_operations::testing::app_path_of(&dir.join("copied/batch"))],
            test_volume_id(&volume_id),
            dir.join("moved").display().to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("the move starts");
    settled(&events, "the move within the bucket").await;
    out.push(RequestComparison {
        operation: "move a folder within the bucket",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Move, true, true, &tree),
    });

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .start_rename_by_move(
            events.clone() as Arc<dyn OperationEventSink>,
            test_volume_id(&volume_id),
            vec![(
                cmdr_operations::testing::app_path_of(&dir.join("moved/batch")),
                "renamed".to_string(),
            )],
            dir.join("moved").display().to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await
        .expect("the rename starts");
    settled(&events, "the rename").await;
    out.push(RequestComparison {
        operation: "rename a folder",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Move, true, true, &tree),
    });

    let off_dir = TestDir::new("s3_cost_move_off");
    let off: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Local", &*off_dir, volume_host()));
    let off_id = format!("cost-off-{}-{}", target.name(), std::process::id());
    volumes().register(&test_volume_id(&off_id), Arc::clone(&off));
    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .start_volume_move(
            events.clone() as Arc<dyn OperationEventSink>,
            test_volume_id(&volume_id),
            vec![cmdr_operations::testing::app_path_of(&dir.join("moved/renamed"))],
            test_volume_id(&off_id),
            off_dir.display().to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("the move off starts");
    settled(&events, "the move off the bucket").await;
    out.push(RequestComparison {
        operation: "move a folder off the bucket",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Move, true, false, &tree),
    });

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .delete_files_start(
            events.clone() as Arc<dyn OperationEventSink>,
            vec![cmdr_operations::testing::app_path_of(&dir.join("batch"))],
            WriteOperationConfig::default(),
            Some(test_volume_id(&volume_id)),
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    settled(&events, "the delete").await;
    out.push(RequestComparison {
        operation: "delete a folder",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Delete, true, false, &tree),
    });

    let selected = facts(&top_files, 0, 0, &top_files);
    run_copy(
        "cost-upload-files",
        Arc::clone(&local),
        vec![PathBuf::from("t0.bin"), PathBuf::from("t1.bin")],
        Arc::clone(&remote),
        dir.join("files"),
    )
    .await;
    out.push(RequestComparison {
        operation: "upload two files",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Copy, false, true, &selected),
    });

    run_copy(
        "cost-copy-files",
        Arc::clone(&remote),
        vec![dir.join("files/t0.bin"), dir.join("files/t1.bin")],
        Arc::clone(&remote),
        dir.join("copied"),
    )
    .await;
    out.push(RequestComparison {
        operation: "copy two files within the bucket",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Copy, true, true, &selected),
    });

    let events = Arc::new(CollectorEventSink::new());
    suite_engine()
        .delete_files_start(
            events.clone() as Arc<dyn OperationEventSink>,
            vec![
                cmdr_operations::testing::app_path_of(&dir.join("files/t0.bin")),
                cmdr_operations::testing::app_path_of(&dir.join("files/t1.bin")),
            ],
            WriteOperationConfig::default(),
            Some(test_volume_id(&volume_id)),
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    settled(&events, "the delete of two files").await;
    out.push(RequestComparison {
        operation: "delete two files",
        sent: take_sent_requests(&volume).await,
        estimated: plan(CostedOperation::Delete, true, false, &selected),
    });
    out
}

/// The fixture form: for every operation, the estimate counts exactly the
/// requests the engine sent, LISTs and HEADs included
/// (`crates/cmdr-s3/CLAUDE.md`: a request more or less updates `Workload`).
async fn the_engine_sends_what_the_estimate_counts(target: &S3Target) {
    let comparisons = requests_sent_against_the_estimate(target).await;
    let mismatches: Vec<String> = comparisons
        .iter()
        .flat_map(|c| c.mismatches().into_iter().map(move |m| format!("{}: {m}", c.operation)))
        .collect();
    assert!(
        mismatches.is_empty(),
        "the cost estimate must count the requests the engine sends (`crates/cmdr-s3/CLAUDE.md`):\n{}",
        mismatches.join("\n")
    );
}

// ── Cells ────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_the_engine_sends_what_the_estimate_counts_on_versitygw() {
    the_engine_sends_what_the_estimate_counts(&S3Target::Fixture(VERSITYGW)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_the_engine_sends_what_the_estimate_counts_on_garage() {
    the_engine_sends_what_the_estimate_counts(&S3Target::Fixture(GARAGE)).await;
}

// ── Requests against the estimate ────────────────────────────────────

/// Reports, per provider and operation, every request kind the engine sent
/// beside what the dialog estimates, and fails where any disagrees: the same
/// bar as the fixture cell (`the_engine_sends_what_the_estimate_counts`), on
/// each provider's own no-overwrite and pin rules.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s3_live_engine_sends_what_the_estimate_counts() {
    live_flows! {
        "requests sent against the estimate", Needs::Nothing, |t| async move {
            let comparisons = requests_sent_against_the_estimate(&t).await;
            let mut mismatches = Vec::new();
            for comparison in &comparisons {
                report(t.name(), comparison.operation, format!("sent {:?}, estimated {:?}", comparison.sent, comparison.estimated));
                mismatches.extend(comparison.mismatches().into_iter().map(|m| format!("{}: {m}", comparison.operation)));
            }
            assert!(mismatches.is_empty(), "{}", mismatches.join("; "));
        };
    }
}
