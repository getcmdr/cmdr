//! What the journal remembers of a job once the host's own record is gone: after more jobs, or a restart.

use super::*;

/// Every way a job can leave something out that no column of the journal has.
fn everything_a_job_can_leave_out() -> SettledOp {
    let folder = SkippedItem {
        path: "/src/.ssh".to_string(),
        reason: SkipCause::Protected,
        whole_folder: true,
        files_inside: Some(3),
    };
    let SkippedItems { mut items, .. } = left_out(&[("/src/pipe", SkipCause::SpecialFile)], 0);
    items.push(folder);
    SettledOp {
        files_skipped: Some(2),
        skipped: SkipList::Known(SkippedItems {
            items,
            total: 7,
            not_done: Some(7),
            archive_links_left_out: 1,
            swaps_left_out: 2,
        }),
        not_confirmed: true,
        stayed_in_source: 3,
        archive_files_left_out: 4,
        ..completed_copy()
    }
}

/// ❗ After 20 more jobs or a restart only the journal is left, and `cmdr job <id> && rm a` still has to hear
/// all of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_tells_what_a_job_left_out_as_the_record_did() {
    let engine = TestOperations::new();
    let ended = everything_a_job_can_leave_out();
    let done = (RollbackState::Rollbackable, None);
    let journal = FakeJournal::with_skipped("op-left", Some(ExecutionStatus::Done), done, Some(2));
    journal.note_left_out("op-left", ended.for_the_log().expect("its list is in"));

    let settled = FakeSettled::new();
    let after_a_restart = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-left" })).await;
    settled.settle("op-left", ended);
    let mut from_the_record = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-left" })).await;
    // The one thing the journal hasn't got.
    let outcome = from_the_record["outcome"].as_object_mut().expect("an outcome");
    outcome.remove("bytesDone");
    outcome.remove("bytesDoneHuman");

    assert_eq!(after_a_restart, from_the_record);
    let outcome = &after_a_restart["outcome"];
    assert_eq!(outcome["leftOut"]["total"], 7, "{outcome}");
    assert_eq!(outcome["archiveLinksLeftOut"], 1, "{outcome}");
    assert_eq!(outcome["swapsLeftOut"], 2, "{outcome}");
    assert_eq!(outcome["stayedInSource"], 3, "{outcome}");
    assert_eq!(outcome["archiveFilesLeftOut"], 4, "{outcome}");
    assert_eq!(outcome["notConfirmed"], true, "{outcome}");
}

/// The person may delete the originals a move kept long after it ended, and the journal counts those down.
#[test]
fn originals_deleted_since_are_not_said_to_have_stayed() {
    let ended = SettledOp {
        originals_kept: 4,
        ..moved(SettledEnding::Completed, 0, 4, Vec::new())
    };
    let record = ended.for_the_log().expect("its list is in");
    let now = SettledOp {
        originals_kept: 0,
        files_done: Some(4),
        files_skipped: Some(0),
        ..ended
    }
    .told_by_the_log(Some(&record));
    assert_eq!(now.left_behind(), None);
}

/// ❗ A row from before the journal kept it, one a crash cut short, and one a newer Cmdr wrote all say that
/// nobody knows, whatever their counts say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_with_no_record_it_can_read_says_that_nobody_knows() {
    let engine = TestOperations::new();
    for record in [None, Some(r#"{"filesSkipped":0,"fromTheFuture":1}"#)] {
        let done = (RollbackState::Rollbackable, None);
        let journal = FakeJournal::with_skipped("op-old", Some(ExecutionStatus::Done), done, Some(0));
        if let Some(record) = record {
            journal.note_left_out("op-old", record.to_string());
        }
        let host = host(&engine, &FakeSettled::new(), &journal);
        let answer = status_of(&host, json!({ "operationId": "op-old" })).await;
        assert_eq!(
            answer["outcome"].get("leftOut"),
            Some(&Value::Null),
            "{record:?}: {answer}"
        );
    }
}
