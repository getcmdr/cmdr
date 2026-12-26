//! "Move into the archive" beside the undo of its compress. Each of the two deletes one of the
//! two copies there are, and each may run hours after the archive was made: the delete waits for
//! a person's yes, the undo for a press in the history. So whichever comes second must find the
//! other copy still there, or keep its own.

use std::sync::Arc;

use cmdr_operation_log::rollback::{RollbackReport, VolumeLookup, execute_rollback, rollback_operation};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId, RollbackState, SkipReason};

use super::packed_sweep_tests::{
    ActOn, Cell, LOCAL, REMOTE, WAIT, an_hour_ago, counts, posix, set_modified, went_and_kept,
};
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use cmdr_fs::app_path;
use cmdr_fs::testing::wait_until_async;

/// Undoes operation `op_id` the way the history's "Roll back" does: the gate, then the engine. The
/// operation's last event goes out before its history row is finished, and the gate reads that row.
pub(super) async fn undo(cell: &Cell, log: &TestOperationLog, op_id: &str) -> RollbackReport {
    let op_id = OperationId::from_wire(op_id.to_string());
    let db = log.db().to_path_buf();
    wait_until_async(WAIT, "the operation to be journaled", || {
        let row = open_read_connection(&db).and_then(|conn| read_operation(&conn, &op_id));
        row.is_ok_and(|row| row.is_some_and(|row| row.ended_at.is_some()))
    })
    .await;
    let volumes = &**cell.engine.volumes();
    let plan = rollback_operation(volumes, log.writer(), &op_id, |_plan| Ok(())).expect("the gate lets it through");
    let reversal = Reversal::on(&cell.engine, "undo");
    execute_rollback(
        volumes,
        log.writer(),
        &plan.original,
        &plan.inverse_op_id,
        Initiator::User,
        reversal.runner(),
    )
    .await
}

/// Undo the compress while Cmdr still asks about the originals, then say yes: the undo found
/// every original in place, so the archive is gone, and the originals are the only copy left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn originals_whose_compress_was_undone_stay() {
    let log = TestOperationLog::opened("packed-undone-first");
    let cell = Cell::on(TestOperations::journaling_into(&log));
    let file = cell.write("docs/a.txt", b"aaaa");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    let report = undo(&cell, &log, &packed_by).await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(
        !cell.local("out.zip").exists(),
        "precondition: the undo took the archive"
    );

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&file).expect("the only copy left"), b"aaaa");
    assert_eq!(went_and_kept(&done), (0, 1));
    let left = done.appeared_during_move.expect("what stayed is news");
    assert!(left.archive_unconfirmed, "it says the archive is why");
}

/// The other way round: the originals went, so the undo keeps the archive and names one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_undo_of_a_compress_whose_originals_went_keeps_the_archive() {
    let log = TestOperationLog::opened("packed-moved-first");
    let cell = Cell::on(TestOperations::journaling_into(&log));
    cell.write("docs/a.txt", b"aaaa");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    cell.delete(LOCAL, &sources, &packed_by).await;
    assert!(!cell.local("docs").exists(), "precondition: the originals went");
    let archive = std::fs::read(cell.local("out.zip")).expect("the archive");

    let report = undo(&cell, &log, &packed_by).await;

    assert_eq!(
        std::fs::read(cell.local("out.zip")).expect("the only copy left"),
        archive
    );
    assert_eq!((report.reversed, report.skipped), (0, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::OriginalGone);
}

/// Gone, or another file by now: neither is the archive the originals went into.
#[tokio::test]
async fn originals_stay_when_their_archive_is_gone_or_changed() {
    for (case, remote) in [("gone", false), ("changed", false), ("gone", true), ("changed", true)] {
        let cell = Cell::new();
        let (volume, sources) = if remote {
            cell.server(&[("/docs/a.txt", b"aaaa")]).await;
            (REMOTE, [posix("/docs")])
        } else {
            cell.write("docs/a.txt", b"aaaa");
            (LOCAL, [app_path_of(&cell.local("docs"))])
        };
        let packed_by = cell.compress(volume, &sources, &ActOn::quiet()).await;
        let archive = cell.local("out.zip");
        if case == "gone" {
            std::fs::remove_file(&archive).expect("rm");
        } else {
            std::fs::write(&archive, b"something else").expect("write");
        }

        let done = cell.delete(volume, &sources, &packed_by).await;

        let kept = if remote {
            let server = cell.engine.volumes().get(REMOTE).expect("registered");
            server.exists(app_path!("/docs/a.txt")).await
        } else {
            cell.local("docs/a.txt").exists()
        };
        assert!(kept, "{case}, remote: {remote}");
        assert_eq!(went_and_kept(&done), (0, 1), "{case}, remote: {remote}");
        let left = done.appeared_during_move.expect("what stayed is news");
        assert!(left.archive_unconfirmed, "{case}, remote: {remote}");
        assert_eq!(counts(Some(left)), (0, 0, 1), "{case}, remote: {remote}");
    }
}

/// An ejected archive drive says nothing about the archive on it.
#[tokio::test]
async fn originals_stay_when_the_archives_drive_left() {
    let cell = Cell::new();
    cell.server(&[("/docs/a.txt", b"aaaa")]).await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    cell.engine.volumes().unregister(LOCAL);

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    let server = cell.engine.volumes().get(REMOTE).expect("registered");
    assert!(server.exists(app_path!("/docs/a.txt")).await);
    assert!(done.appeared_during_move.is_some_and(|left| left.archive_unconfirmed));
}

/// Entries inside a zip go by an edit of that zip, which asks the same question.
#[tokio::test]
async fn entries_of_a_zip_stay_when_the_archive_made_from_them_is_gone() {
    let cell = Cell::new();
    let zip = cell.local("box.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).expect("create"));
    writer
        .start_file("a.txt", zip::write::SimpleFileOptions::default())
        .expect("entry");
    std::io::Write::write_all(&mut writer, b"aaaa").expect("bytes");
    writer.finish().expect("finish");
    set_modified(&zip, an_hour_ago());
    let zip_app = app_path_of(&zip);
    let inside = cmdr_archive::ArchiveVolume::new_at(
        crate::local_disk::folder_volume("disk", "/", crate::host::testing::pane_order_host()),
        zip_app.clone(),
        cmdr_archive::ArchiveFormat::Zip,
        crate::host::testing::pane_order_host(),
    );
    cell.engine
        .volumes()
        .route(&zip_app, cmdr_fs::volume::RoutedKind::Archive, Arc::new(inside));
    let sources = [app_path_of(&zip.join("a.txt"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::remove_file(cell.local("out.zip")).expect("rm");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    let mut read = zip::ZipArchive::new(std::fs::File::open(&zip).expect("open")).expect("zip");
    assert!(read.by_name("a.txt").is_ok());
    assert_eq!(went_and_kept(&done), (0, 1), "as on a disk or a server");
    assert!(done.appeared_during_move.is_some_and(|left| left.archive_unconfirmed));
}

/// What the history sums the delete up with: (planned, done).
async fn history_counts(log: &TestOperationLog, op_id: &str) -> (u64, u64) {
    let db = log.db().to_path_buf();
    let read = || {
        let conn = open_read_connection(&db).ok()?;
        read_operation(&conn, &OperationId::from_wire(op_id))
            .ok()
            .flatten()
            .filter(|row| row.execution_status == ExecutionStatus::Done)
    };
    wait_until_async(WAIT, "the delete to be journaled", || read().is_some()).await;
    let row = read().expect("just seen");
    (row.item_count, row.items_done)
}

/// "Deleted 2 items" over files that are all still there would be a lie, so the history counts
/// what went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_history_counts_only_the_originals_that_went() {
    for (case, went) in [("one saved since", 1), ("the archive gone", 0), ("nothing touched", 2)] {
        let log = TestOperationLog::opened("packed-history");
        let cell = Cell::on(TestOperations::journaling_into(&log));
        cell.write("docs/a.txt", b"aaaa");
        let b = cell.write("docs/b.txt", b"bbbb");
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
        match case {
            "one saved since" => std::fs::write(&b, b"BBBB").expect("save"),
            "the archive gone" => std::fs::remove_file(cell.local("out.zip")).expect("rm"),
            _ => {}
        }

        let events = ActOn::quiet();
        let op_id = cell.start_delete(LOCAL, &sources, &packed_by, &events).await;
        events.completed().await;

        assert_eq!(history_counts(&log, &op_id).await, (went, went), "{case}");
    }
}

/// The archive's NAS dropped while Cmdr asked: the delete waits for it, as for any dropped
/// share, and goes on only once it has seen the archive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_delete_waits_for_the_archives_server_to_come_back() {
    use crate::transfer::outage_volume_test_support::OutageVolume;
    use crate::types::VolumeCopyConfig;
    use cmdr_fs::volume::{InMemoryVolume, Volume};

    for archive_survived in [true, false] {
        let cell = Cell::new();
        let inner = Arc::new(InMemoryVolume::new("Testnas"));
        let nas = OutageVolume::wrap(Arc::clone(&inner), "test-server-lane");
        cell.engine.volumes().register(REMOTE, inner.clone());
        let file = cell.write("docs/a.txt", b"aaaa");
        let sources = [app_path_of(&cell.local("docs"))];
        let packing = ActOn::quiet();
        let packed_by = cell
            .engine
            .start_volume_compress(
                packing.clone(),
                LOCAL.to_string(),
                sources.to_vec(),
                REMOTE.to_string(),
                "/out.zip".to_string(),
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
        packing.completed().await;
        // The double that can drop takes no writes of its own, so it steps in once the archive is there.
        cell.engine.volumes().register(REMOTE, nas.clone());
        nas.go_away();

        let events = ActOn::quiet();
        let id = OperationId::from_wire(cell.start_delete(LOCAL, &sources, &packed_by, &events).await);
        wait_until_async(WAIT, "the delete to wait for the server", || {
            let state = cell.engine.registry().get(&id);
            state.is_some_and(|state| state.outage.waiting_for().is_some())
        })
        .await;
        assert!(file.exists(), "nothing goes while the archive can't be seen");
        if !archive_survived {
            inner.delete(app_path!("/out.zip")).await.expect("rm");
        }
        nas.become_reachable();
        let done = events.completed().await;

        assert_eq!(file.exists(), !archive_survived);
        assert_eq!(done.appeared_during_move.is_some(), !archive_survived);
    }
}
