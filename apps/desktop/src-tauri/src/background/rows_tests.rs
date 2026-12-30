//! The menu bar item's transfer rows: which exist, and what each says.

use super::*;
use cmdr_operations::WriteOperationPhase;
use cmdr_operations::testing::RollbackSupport;

fn snapshot(
    id: &str,
    operation_type: WriteOperationType,
    status: LifecycleStatus,
    to: Option<&str>,
) -> OperationSnapshot {
    OperationSnapshot {
        operation_id: id.to_string(),
        operation_type,
        status,
        source: Some("/src/test_dir".to_string()),
        destination: to.map(str::to_string),
        rollback_support: RollbackSupport::Supported,
        reverses: None,
        error: None,
        not_transferred: None,
        can_retry: false,
        items: None,
        conflict_policy: None,
        started_at: None,
    }
}

fn copy(id: &str, status: LifecycleStatus) -> OperationSnapshot {
    snapshot(id, WriteOperationType::Copy, status, Some("/Volumes/test_backup/"))
}

fn copying(id: &str, done: u64, total: u64) -> WriteProgressEvent {
    WriteProgressEvent {
        operation_id: id.to_string(),
        operation_type: WriteOperationType::Copy,
        phase: WriteOperationPhase::Copying,
        current_file: None,
        current_dir: None,
        files_done: 0,
        files_total: 1,
        bytes_done: done,
        bytes_total: total,
        dirs_done: 0,
        bytes_per_second: None,
        files_per_second: None,
        eta_seconds: None,
        bottleneck: None,
        expected_files_total: None,
        expected_bytes_total: None,
        activity: None,
        step: None,
        counted_before: false,
        outgrew_totals: false,
        files_left_behind: 0,
        size_estimate: None,
    }
}

/// English-shaped stand-in for `menu_t_with`: the key's last part, then each token.
fn t_with(key: &str, args: &[(&str, &str)]) -> String {
    let mut text = key.rsplit('.').next().unwrap_or(key).to_string();
    for (token, value) in args {
        text.push_str(&format!(" {token}={value}"));
    }
    text
}

#[test]
fn nothing_running_draws_no_transfer_rows() {
    assert_eq!(Transfers::default().rows(), TransferRows::default());
}

#[test]
fn a_running_copy_names_its_destination_folder_and_its_share_done() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[copy("op-1", LifecycleStatus::Running)]);
    transfers.note_progress(&copying("op-1", 42, 100));

    let rows = transfers.rows();

    assert_eq!(
        rows.shown,
        vec![TransferRow {
            label_key: "menu.tray.transfer.copyTo",
            destination: Some("test_backup".to_string()),
            detail: Detail::Percent(42),
        }]
    );
    assert_eq!(
        transfer_label(&rows.shown[0], &t_with),
        "transferProgress label=copyTo destination=test_backup percent=42"
    );
}

#[test]
fn a_row_never_reads_done_while_the_work_is_still_listed() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[copy("op-1", LifecycleStatus::Running)]);
    transfers.note_progress(&copying("op-1", 100, 100));
    assert_eq!(transfers.rows().shown[0].detail, Detail::Percent(99));
}

#[test]
fn progress_survives_the_next_snapshot() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[copy("op-1", LifecycleStatus::Running)]);
    transfers.note_progress(&copying("op-1", 1, 4));
    transfers.note_operations(&[copy("op-1", LifecycleStatus::Running)]);
    assert_eq!(transfers.rows().shown[0].detail, Detail::Percent(25));
}

#[test]
fn paused_and_queued_work_say_so_and_counting_work_says_nothing_yet() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[
        copy("paused", LifecycleStatus::Paused),
        copy("queued", LifecycleStatus::Queued),
        copy("counting", LifecycleStatus::Running),
    ]);
    let details: Vec<Detail> = transfers.rows().shown.iter().map(|row| row.detail).collect();
    assert_eq!(details, vec![Detail::Paused, Detail::Waiting, Detail::Counting]);
}

#[test]
fn a_delete_has_no_destination_to_name() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[snapshot(
        "op-1",
        WriteOperationType::Delete,
        LifecycleStatus::Running,
        None,
    )]);
    let row = &transfers.rows().shown[0];
    assert_eq!(row.label_key, "menu.tray.transfer.delete");
    assert_eq!(row.destination, None);
}

#[test]
fn a_copy_with_no_destination_falls_back_to_the_plain_label() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[snapshot(
        "op-1",
        WriteOperationType::Copy,
        LifecycleStatus::Running,
        None,
    )]);
    assert_eq!(transfers.rows().shown[0].label_key, "menu.tray.transfer.copy");
}

#[test]
fn instant_and_settled_operations_get_no_row() {
    let mut transfers = Transfers::default();
    transfers.note_operations(&[
        snapshot("rename", WriteOperationType::Rename, LifecycleStatus::Running, None),
        snapshot(
            "mkdir",
            WriteOperationType::CreateFolder,
            LifecycleStatus::Running,
            None,
        ),
        copy("done", LifecycleStatus::Done),
        copy("failed", LifecycleStatus::Failed),
    ]);
    assert_eq!(transfers.rows(), TransferRows::default());
}

#[test]
fn past_three_transfers_the_rest_are_counted() {
    let mut transfers = Transfers::default();
    let ops: Vec<OperationSnapshot> = (1..=5)
        .map(|n| copy(&format!("op-{n}"), LifecycleStatus::Running))
        .collect();
    transfers.note_operations(&ops);
    let rows = transfers.rows();
    assert_eq!(rows.shown.len(), MAX_TRANSFER_ROWS);
    assert_eq!(rows.more, 2);
}

#[test]
fn a_tick_for_an_unlisted_operation_is_dropped() {
    let mut transfers = Transfers::default();
    transfers.note_progress(&copying("ghost", 1, 2));
    assert_eq!(transfers.rows(), TransferRows::default());
}

#[test]
fn a_folder_name_comes_from_the_shape_of_the_path() {
    assert_eq!(folder_name("/Volumes/test_backup"), "test_backup");
    assert_eq!(folder_name("/Volumes/test_backup/"), "test_backup");
    assert_eq!(folder_name("smb://testnas.local/share/photos"), "photos");
    assert_eq!(folder_name("C:\\Users\\test_user_1\\Backups"), "Backups");
    assert_eq!(folder_name("/"), "/");
}
