//! A local copy or cross-filesystem move that leaves OS junk files out
//! (#314, #1305): they never reach the destination or the totals, and a move
//! takes them with the folders that moved, so it never leaves a husk behind.

use super::cross_fs::move_with_staging;
use super::test_support::outcomes_for;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::types::WriteOperationConfig;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::{OsJunkFiles, SAMPLE_JUNK_NAMES};
use cmdr_operation_log::types::OperationId;
use std::fs;

/// Junk names from all three OSes, so each OS checks it skips another's junk too (#1416).
/// `JUNK[0]` is the `._*` prefix match, written in every folder.
const JUNK: [&str; 4] = SAMPLE_JUNK_NAMES;

/// `work/` with the OS's junk at every level, and one folder holding nothing else.
fn seed(src_root: &Path) -> PathBuf {
    let work = src_root.join("work");
    fs::create_dir_all(work.join("notes")).unwrap();
    fs::create_dir_all(work.join("only-metadata")).unwrap();
    for junk in JUNK {
        fs::write(work.join(junk), vec![0u8; 4_096]).unwrap();
    }
    fs::write(work.join("report.txt"), b"one").unwrap();
    fs::write(work.join("notes").join(JUNK[0]), vec![0u8; 6_148]).unwrap();
    fs::write(work.join("notes/todo.md"), b"two").unwrap();
    fs::write(work.join("only-metadata").join(JUNK[0]), vec![0u8; 6_148]).unwrap();
    work
}

fn state_leaving_out(engine: &TestOperations, os_junk: OsJunkFiles) -> Arc<WriteOperationState> {
    Arc::new(
        engine
            .new_operation_state(std::time::Duration::from_millis(0))
            .leaving_out(os_junk),
    )
}

fn assert_no_os_junk_files_under(root: &Path) {
    for entry in cmdr_fs::dir_read::walk(root) {
        let entry = entry.unwrap();
        assert!(
            !cmdr_fs::os_junk_files::is_os_junk_file_name(entry.file_name()),
            "{} reached the destination",
            entry.path().display()
        );
    }
}

#[test]
fn a_copy_that_skips_os_junk_files_writes_and_counts_none_of_them() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let work = seed(&tmp.path().join("src"));
    let dst = tmp.path().join("dst");
    fs::create_dir_all(&dst).unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = state_leaving_out(&engine, OsJunkFiles::Skip);
    copy_files_with_progress_inner(
        &*events,
        &OperationId::from_wire("op-copy-skip-mac"),
        &state,
        std::slice::from_ref(&work),
        &dst,
        &WriteOperationConfig::default(),
    )
    .expect("the copy");

    assert_eq!(fs::read(dst.join("work/report.txt")).unwrap(), b"one");
    assert_eq!(fs::read(dst.join("work/notes/todo.md")).unwrap(), b"two");
    assert!(
        dst.join("work/only-metadata").is_dir(),
        "the folder itself is the person's"
    );
    assert_no_os_junk_files_under(&dst);
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete[0].files_processed, 2, "the totals leave them out too");
    assert_eq!(complete[0].files_skipped, 0, "left out is not a skip to report");
    assert!(work.join(JUNK[0]).exists(), "a copy never touches the source");
}

#[test]
fn a_copy_that_includes_os_junk_files_writes_them_like_any_other() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let work = seed(&tmp.path().join("src"));
    let dst = tmp.path().join("dst");
    fs::create_dir_all(&dst).unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = state_leaving_out(&engine, OsJunkFiles::Include);
    copy_files_with_progress_inner(
        &*events,
        &OperationId::from_wire("op-copy-include-mac"),
        &state,
        std::slice::from_ref(&work),
        &dst,
        &WriteOperationConfig::default(),
    )
    .expect("the copy");

    for junk in JUNK {
        assert!(dst.join("work").join(junk).is_file(), "{junk}");
    }
    assert!(dst.join("work/only-metadata").join(JUNK[0]).is_file());
    assert_eq!(events.complete.lock_ignore_poison()[0].files_processed, 8);
}

/// The folders moved, so their junk files go with them: no husk of
/// junk-only folders stays in the source.
#[test]
fn a_cross_fs_move_that_skips_os_junk_files_leaves_no_husk_in_the_source() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let work = seed(&tmp.path().join("src"));
    let dst = tmp.path().join("dst");
    fs::create_dir_all(&dst).unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = state_leaving_out(&engine, OsJunkFiles::Skip);
    move_with_staging(
        &*events,
        &OperationId::from_wire("op-move-skip-mac"),
        &state,
        std::slice::from_ref(&work),
        &dst,
        &WriteOperationConfig::default(),
        0,
    )
    .expect("the move");

    assert!(!work.exists(), "the whole source went, metadata and all");
    assert_eq!(fs::read(dst.join("work/notes/todo.md")).unwrap(), b"two");
    assert!(dst.join("work/only-metadata").is_dir());
    assert_no_os_junk_files_under(&dst);
    assert_eq!(
        outcomes_for(&events, &work).last().copied(),
        Some(SourceItemOutcome::Done)
    );
    assert!(
        events.complete.lock_ignore_poison()[0].appeared_during_move.is_none(),
        "the metadata the move left out is no newcomer"
    );
}

/// A folder that stays for a real reason keeps its metadata: it still
/// describes that folder, and only a folder that GOES takes it along.
#[test]
fn a_source_folder_kept_by_a_newcomer_keeps_its_os_junk_files() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let work = seed(&tmp.path().join("src"));
    let dst = tmp.path().join("dst");
    fs::create_dir_all(&dst).unwrap();
    // A preview walked before `late.txt` arrived, so the move never carries it.
    let previews = engine.stores().previews();
    let state = state_leaving_out(&engine, OsJunkFiles::Skip);
    let scan = crate::scan::scan_sources(
        std::slice::from_ref(&work),
        None,
        &state,
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-scan"),
        WriteOperationType::Move,
    )
    .unwrap();
    fs::write(work.join("notes/late.txt"), b"late").unwrap();
    previews.insert_scan_result(
        "preview-os-junk".into(),
        crate::state::CachedScanResult::from_local_walk(
            crate::types::ScanPreviewPurpose::Transfer,
            vec![work.clone()],
            scan.files,
            scan.dirs,
            scan.total_bytes,
            scan.dedup_bytes,
            vec![(
                work.clone(),
                cmdr_fs::volume::CopyScanResult {
                    file_count: 2,
                    dir_count: 2,
                    total_bytes: 6,
                    dedup_bytes: 6,
                    top_level_is_directory: true,
                    top_level_modified_at: None,
                    top_level_created_at: None,
                },
            )],
        )
        .leaving_out(OsJunkFiles::Skip),
    );

    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        preview_id: Some("preview-os-junk".into()),
        ..WriteOperationConfig::default()
    };
    move_with_staging(
        &*events,
        &OperationId::from_wire("op-move-kept"),
        &state,
        std::slice::from_ref(&work),
        &dst,
        &config,
        0,
    )
    .expect("the move");

    assert!(work.join("notes/late.txt").is_file(), "the newcomer stays");
    assert!(
        work.join("notes").join(JUNK[0]).is_file(),
        "and so does its folder's metadata"
    );
    assert!(
        !work.join("only-metadata").exists(),
        "a folder that went took its metadata"
    );
    let complete = events.complete.lock_ignore_poison();
    let appeared = complete[0]
        .appeared_during_move
        .as_ref()
        .expect("the newcomer is reported");
    assert_eq!(appeared.item_count, 1, "only the newcomer is news, never the metadata");
}

/// A folder holding only junk, the first of which the OS won't let go of, and
/// the sweep's husk step run over it with that refusal (`code`).
fn sweep_husk_refusing(code: i32) -> (tempfile::TempDir, PathBuf, std::io::Result<()>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("only-junk");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(JUNK[0]), b"held").unwrap();
    fs::write(dir.join(JUNK[1]), b"free").unwrap();
    let result = source_sweep::remove_husk_with(&dir, OsJunkFiles::Skip, |path| {
        if path.file_name() == Some(std::ffi::OsStr::new(JUNK[0])) {
            Err(std::io::Error::from_raw_os_error(code))
        } else {
            fs::remove_file(path)
        }
    });
    (tmp, dir, result)
}

/// A junk file the OS holds (Explorer's `Thumbs.db`, an open `.nfs*` on Linux)
/// keeps its folder, with no error: it's junk the person asked to skip (#1305).
#[test]
fn a_junk_file_the_os_holds_keeps_its_folder_without_an_error() {
    use cmdr_fs::os_error::OsErrorClass;

    let refusals: Vec<i32> = [
        OsErrorClass::AccessDenied,
        OsErrorClass::NotPermitted,
        OsErrorClass::Busy,
        OsErrorClass::InUseByAnotherApp,
    ]
    .into_iter()
    .filter_map(OsErrorClass::host_code)
    .collect();
    assert!(!refusals.is_empty(), "this OS names at least one refusal");
    for code in refusals {
        let (_tmp, dir, result) = sweep_husk_refusing(code);
        assert!(result.is_ok(), "code {code}: a held junk file is no error");
        assert!(dir.join(JUNK[0]).is_file(), "code {code}: the held file stays");
        assert!(dir.is_dir(), "code {code}: and so does its folder");
    }
}

/// Anything but a refusal (a failing disk) still stops the sweep.
#[test]
fn a_junk_file_that_fails_otherwise_still_stops_the_sweep() {
    let io = cmdr_fs::os_error::OsErrorClass::Io
        .host_code()
        .expect("every OS has an I/O error code");
    let (_tmp, _dir, result) = sweep_husk_refusing(io);
    assert!(result.is_err());
}
