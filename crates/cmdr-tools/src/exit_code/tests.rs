use serde_json::{Value, json};

use super::ExitCode::{Done, NobodyKnows, NotOver, NotThere, PartlyDone, Refused};
use super::{ExitCode, of_answer};
use crate::{ToolId, refusal_tokens};

#[track_caller]
fn assert_code(tool: &str, answer: Value, expected: ExitCode) {
    assert_eq!(of_answer(tool, &answer), Some(expected), "{tool}: {answer}");
}

const STARTERS: [&str; 6] = ["copy", "move", "trash", "rename", "compress", "extract_archive"];

/// `cmdr copy a b && rm a` must not get to its `rm` while the copy still runs.
#[test]
fn a_change_that_only_started_is_never_done() {
    for tool in STARTERS {
        assert_code(
            tool,
            json!({ "started": "copy", "operationId": "op-1", "sources": 1 }),
            NotOver,
        );
    }
    // A folder made inside a zip is a job of its own.
    for tool in ["create_folder", "create_file"] {
        assert_code(tool, json!({ "started": "folder", "operationId": "op-1" }), NotOver);
    }
}

#[test]
fn a_change_that_is_over_when_it_answers_is_done() {
    assert_code(
        "create_folder",
        json!({ "created": "folder", "operationId": "op-1" }),
        Done,
    );
    assert_code("create_file", json!({ "created": "file", "operationId": "op-1" }), Done);
    assert_code("rename", json!({ "renamed": 1, "operationId": "op-1" }), Done);
    assert_code("tag", json!({ "tagged": 2, "operationId": "op-1" }), Done);
    assert_code("tag", json!({ "tagged": 0, "alreadyAsAsked": 2 }), Done);
    assert_code("copy", json!({ "dryRun": true, "wouldCopy": [] }), Done);
}

#[test]
fn a_change_with_an_end_nobody_can_place_is_a_miss() {
    assert_code("copy", json!({ "miss": "noVolumeAtPath", "side": "source" }), NotThere);
    assert_code("create_folder", json!({ "miss": "volumeNotConnected" }), NotThere);
}

#[test]
fn tags_that_left_a_file_alone_are_partly_done() {
    assert_code(
        "tag",
        json!({ "tagged": 1, "skipped": [], "skippedTotal": 1 }),
        PartlyDone,
    );
    assert_code(
        "tag",
        json!({ "tagged": 1, "stoppedAt": "/x/b.txt", "notTagged": 1 }),
        PartlyDone,
    );
}

#[test]
fn a_job_is_done_only_when_it_ended_and_left_nothing_out() {
    let job = |answer: Value, expected| assert_code("operation_status", answer, expected);
    let settled = |outcome: Value| json!({ "operationId": "op-1", "state": "settled", "outcome": outcome });

    for state in ["queued", "running", "paused"] {
        job(json!({ "state": state }), NotOver);
    }
    job(json!({ "state": "running", "pendingQuestion": "conflict" }), NotOver);
    job(json!({ "state": "unknown" }), NotThere);

    let clean =
        json!({ "ending": "completed", "filesDone": 2, "filesSkipped": 0, "leftOut": { "total": 0, "items": [] } });
    job(settled(clean), Done);
    job(settled(json!({ "ending": "completed", "filesDone": 2 })), Done);
    for ending in ["failed", "cancelled", "partlyDone", "a new one"] {
        job(settled(json!({ "ending": ending })), PartlyDone);
    }
    for left in [
        json!({ "ending": "completed", "filesSkipped": 1 }),
        json!({ "ending": "completed", "filesNotDone": 1, "leftOut": { "total": 0 } }),
        json!({ "ending": "completed", "leftOut": { "total": 1 } }),
        json!({ "ending": "completed", "originalsKept": 1 }),
        json!({ "ending": "completed", "leftOut": { "total": 0 }, "archiveLinksLeftOut": 1 }),
        json!({ "ending": "completed", "leftOut": { "total": 0 }, "swapsLeftOut": 1 }),
        json!({ "ending": "completed", "leftOut": null, "filesSkipped": 1 }),
        json!({ "ending": "completed", "notTransferred": { "files": 1 } }),
        json!({ "ending": "completed", "next": "Compare both places." }),
    ] {
        job(settled(left), PartlyDone);
    }
    // The list of what stayed is gone: a script about to delete the originals has to look first. ❗ Whatever the
    // count beside it says: it lacks a pipe, and what a move left in the old place.
    for forgotten in [
        json!({ "ending": "completed", "filesDone": 2, "leftOut": null }),
        json!({ "ending": "completed", "filesSkipped": 0, "leftOut": null }),
    ] {
        job(settled(forgotten), NobodyKnows);
    }
}

/// An old trash from the journal, which didn't count what the Trash refused.
#[test]
fn a_job_that_doesnt_say_what_it_skipped_is_nobody_knows() {
    let job = |outcome: Value| json!({ "state": "settled", "kind": "trash", "outcome": outcome });
    let uncounted = json!({ "ending": "completed", "filesDone": 2 });
    assert_code("operation_status", job(uncounted), NobodyKnows);
    let counted = json!({ "ending": "completed", "filesDone": 2, "filesSkipped": 0 });
    assert_code("operation_status", job(counted), Done);
}

/// What `cmdr` waits for, and what it ends with then. ❗ A job that was started ends with its own code.
#[test]
fn an_answer_names_the_jobs_it_left_going() {
    let after = |tool: &str, answer: Value| {
        ToolId::from_wire_name(tool)
            .exit_code_after(&answer)
            .and_then(|(_, jobs)| jobs)
    };
    assert_eq!(
        after("copy", json!({ "started": "copy", "operationId": "op-1" })),
        Some(json!({ "operationIds": ["op-1"], "exit": null }))
    );
    let cancel = |asked: Value, changed: Value| {
        after(
            "queue",
            json!({ "action": "cancel", "operationIds": asked, "changed": changed }),
        )
    };
    assert_eq!(
        cancel(json!(["op-1", "op-2"]), json!(["op-1", "op-2"])),
        Some(json!({ "operationIds": ["op-1", "op-2"], "exit": 0 }))
    );
    assert_eq!(
        cancel(json!(["op-1", "op-typo"]), json!(["op-1"])),
        Some(json!({ "operationIds": ["op-1"], "exit": 9 }))
    );
    assert_eq!(cancel(json!(["op-typo"]), json!([])), None);
    for (tool, over) in [
        ("create_folder", json!({ "created": "folder", "operationId": "op-1" })),
        ("copy", json!({ "dryRun": true })),
        (
            "queue",
            json!({ "action": "pause", "operationIds": ["op-1"], "changed": ["op-1"] }),
        ),
        ("operation_status", json!({ "operationId": "op-1", "state": "running" })),
    ] {
        assert_eq!(after(tool, over.clone()), None, "{tool}: {over}");
    }
}

/// `cmdr job <copy> && rm a`, after someone undid that copy in Cmdr: the originals are the only ones left.
#[test]
fn a_job_that_was_rolled_back_isnt_done() {
    let job = |state: &str, nothing: bool, expected| {
        let mut answer = json!({
            "state": "settled",
            "outcome": { "ending": "completed", "filesSkipped": 0, "leftOut": { "total": 0, "items": [] } },
            "rollbackState": state,
        });
        if nothing {
            answer["nothingRolledBack"] = json!(true);
        }
        assert_code("operation_status", answer, expected);
    };
    for undone in ["rolledBack", "partiallyRolledBack", "rollingBack"] {
        job(undone, false, PartlyDone);
    }
    // A rollback that took nothing back left the work as it was.
    job("partiallyRolledBack", true, Done);
    for stands in ["rollbackable", "notRollbackable", "notJournaled", "pending"] {
        job(stands, false, Done);
    }
}

#[test]
fn a_cancel_isnt_over_until_what_it_cancelled_has_stopped() {
    let queue = |action: &str, ids: Value, changed: Value, expected| {
        assert_code(
            "queue",
            json!({ "action": action, "operationIds": ids, "changed": changed }),
            expected,
        );
    };
    queue("cancel", json!(["op-1"]), json!(["op-1"]), NotOver);
    queue("cancel", json!(["op-1", "op-2"]), json!(["op-1"]), NotOver);
    queue("cancel", json!(["op-nobody-has"]), json!([]), NotThere);
    queue("pause", json!(["op-1"]), json!([]), Done);
    queue("resume_all", json!([]), json!([]), Done);
}

#[test]
fn a_read_that_found_nothing_there_says_so() {
    assert_code("list_dir", json!({ "miss": "notFound" }), NotThere);
    assert_code("list_dir", json!({ "children": [], "truncated": true }), Done);
    assert_code("search", json!({ "miss": "volumeNotConnected" }), NotThere);
    assert_code("operations_get", json!({ "items": [] }), Done);

    let miss = json!({ "miss": "notFound" });
    let found = json!({ "kind": "file", "size": 3 });
    assert_code("folder_sizes", json!({ "rows": [miss, found] }), Done);
    assert_code("folder_sizes", json!({ "rows": [miss, miss] }), NotThere);

    let file = |status: &str| json!({ "status": status, "path": "/x" });
    assert_code("inspect_file", json!({ "files": [file("ok"), file("missing")] }), Done);
    assert_code("inspect_file", json!({ "files": [file("folder")] }), Done);
    assert_code(
        "inspect_file",
        json!({ "files": [file("missing"), file("protected")] }),
        NotThere,
    );
    assert_code("inspect_file", json!({ "files": [], "unanswered": ["/x"] }), NotThere);
}

#[test]
fn a_connect_that_didnt_is_a_refusal() {
    assert_code("connect_volume", json!({ "outcome": "connected" }), Done);
    assert_code("connect_volume", json!({ "outcome": "alreadyConnected" }), Done);
    for outcome in [
        "needsCredentials",
        "stillReconnecting",
        "notSaved",
        "cancelled",
        "a new one",
    ] {
        assert_code("connect_volume", json!({ "outcome": outcome }), Refused);
    }
}

/// The contract's lists, token by token. A token that moves breaks every script that branches on it.
#[test]
fn each_token_has_the_code_the_contract_says() {
    let with = |code: u8| -> Vec<&str> {
        refusal_tokens::ALL
            .iter()
            .filter(|token| token.exit_code().code() == code)
            .map(|token| token.as_str())
            .collect()
    };
    assert_eq!(
        with(2),
        [
            "badDate",
            "badSize",
            "invalidParams",
            "invalidValue",
            "pathEmpty",
            "pathNotAPath",
            "pathOffRoot",
            "pathRelative",
            "queryRefused",
            "scopeSpansVolumes",
            "sourcesSpanVolumes",
        ]
    );
    assert_eq!(
        with(4),
        ["agentNotAllowed", "contentsNotGranted", "needsGrant", "outsideGrant"]
    );
    assert_eq!(
        with(5),
        [
            "cancelled",
            "changedWhileAsking",
            "declined",
            "dialogOpen",
            "expired",
            "needsPerson",
            "noWindow",
        ]
    );
    assert_eq!(
        with(6),
        [
            "notControllable",
            "parentNotFound",
            "sourceUnavailable",
            "unknownOperation",
            "volumeNotFound",
        ]
    );
    assert_eq!(with(7), ["toolRenamed", "unknownTool"]);
    // An eject that ran out of time wasn't cancelled, so it may still land.
    assert_eq!(with(11), ["timedOut"]);
    assert_eq!(with(0), Vec::<&str>::new());
}

/// ❗ `cmdr extract a.zip b && rm a.zip`: the call leaves links and unsafe names out before the job begins, so
/// the job itself ends with all of its own done.
#[test]
fn a_job_that_began_without_all_of_it_brings_a_code_in_place_of_its_zero() {
    let exit = |more: Value| {
        let mut answer = json!({ "started": "extract", "operationId": "op-1" });
        for (key, value) in more.as_object().expect("fields") {
            answer[key] = value.clone();
        }
        super::jobs_behind("extract_archive", &answer).expect("a job to wait for")["exit"].clone()
    };
    assert_eq!(exit(json!({ "archiveLinksLeftOut": 1 })), 9);
    assert_eq!(exit(json!({ "archiveEntriesRejected": 2 })), 9);
    assert_eq!(exit(json!({ "swapsLeftOut": 2 })), 9);
    assert_eq!(exit(json!({ "swapsLeftOut": 0 })), Value::Null);
}

/// ❗ Each of these ends "completed" with every count at its best.
#[test]
fn a_job_with_something_to_say_beside_its_counts_is_no_zero() {
    let ended = |more: Value| {
        let mut outcome = json!({ "ending": "completed", "filesDone": 1, "filesSkipped": 0, "filesNotDone": 0,
            "leftOut": { "total": 0, "items": [] }, "next": "Look first." });
        for (key, value) in more.as_object().expect("fields") {
            outcome[key] = value.clone();
        }
        json!({ "state": "settled", "kind": "copy", "outcome": outcome, "rollbackState": "rollbackable" })
    };
    assert_code("operation_status", ended(json!({ "stayedInSource": 1 })), PartlyDone);
    assert_code(
        "operation_status",
        ended(json!({ "archiveFilesLeftOut": 1 })),
        PartlyDone,
    );
    assert_code("operation_status", ended(json!({ "notConfirmed": true })), NobodyKnows);
    let both = json!({ "notConfirmed": true, "filesSkipped": 1 });
    assert_code("operation_status", ended(both), PartlyDone);
}
