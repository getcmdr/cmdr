use serde_json::json;

use super::*;
use crate::verbs::Verbs;

fn said(verb: &str, answer: &Value) -> String {
    let verbs = Verbs::read().expect("the embedded file reads");
    of(verbs.find(verb).expect("a verb"), answer, Units::Si).expect("a sentence")
}

/// A job of `kind` that ended with `outcome`.
fn settled(kind: &str, outcome: Value) -> Value {
    json!({ "operationId": "op-1", "state": "settled", "kind": kind, "outcome": outcome, "rollbackState": "rollbackable" })
}

fn all_of_it(files: u64, bytes: u64) -> Value {
    json!({
        "ending": "completed", "filesDone": files, "filesSkipped": 0, "bytesDone": bytes,
        "bytesDoneHuman": "for a model", "leftOut": { "total": 0, "items": [] },
    })
}

#[test]
fn a_job_that_did_all_of_it_is_one_sentence() {
    for (verb, kind, sentence) in [
        ("copy", "copy", "Copied 3 files, 2.93 MB."),
        ("extract", "copy", "Extracted 3 files, 2.93 MB."),
        ("move", "move", "Moved 3 files, 2.93 MB."),
        ("trash", "trash", "Moved 3 items to the trash."),
        ("rename", "rename", "Renamed 3 items."),
        ("compress", "compress", "Compressed 3 files, 2.93 MB."),
        ("job", "copy", "Copied 3 files, 2.93 MB."),
        ("job", "somethingNew", "Finished 3 items."),
    ] {
        assert_eq!(said(verb, &settled(kind, all_of_it(3, 2_930_000))), sentence);
    }
    assert_eq!(said("copy", &settled("copy", all_of_it(1, 0))), "Copied 1 file.");
    assert_eq!(
        said("copy", &settled("copy", all_of_it(1_234, 0))),
        "Copied 1,234 files."
    );
    assert_eq!(
        said("copy", &settled("copy", all_of_it(0, 0))),
        "Done, with no files in it."
    );
}

/// The verbs of the table that change something, all of them: a new one needs a sentence too.
#[test]
fn every_verb_that_changes_something_has_a_sentence() {
    let verbs = Verbs::read().expect("the embedded file reads");
    let changes = verbs
        .verbs
        .iter()
        .filter(|verb| verb.does == crate::verbs::Does::Changes);
    for verb in changes {
        let answer = match verb.tool.as_str() {
            "queue" => json!({ "action": "x", "operationIds": ["op-1"], "changed": ["op-1"] }),
            "eject" => json!({ "outcome": "unmounted", "volumeId": "v", "message": "It's safe to unplug." }),
            "connect_volume" => json!({ "outcome": "connected", "location": { "path": "/Volumes/test_drive" } }),
            "tag" => json!({ "tagged": 2, "action": "set", "colors": ["red"] }),
            _ => settled("copy", all_of_it(1, 1)),
        };
        let said = of(verb, &answer, Units::Si).unwrap_or_else(|| panic!("{} says nothing", verb.name));
        assert!(
            said.ends_with('.') && said.lines().count() == 1,
            "{}: {said}",
            verb.name
        );
        assert!(!said.contains("Changed 1 job"), "{} needs words of its own", verb.name);
    }
}

#[test]
fn what_stayed_follows_with_why() {
    let outcome = json!({
        "ending": "partlyDone", "filesDone": 1, "filesSkipped": 5, "bytesDone": 10,
        "leftOut": { "total": 3, "items": [
            { "path": "/a/b.txt", "reason": { "kind": "conflict", "destination": "file", "destinationSize": null } },
            { "path": "/a/keys", "reason": { "kind": "protected" }, "filesInside": 2 },
            { "path": "/a/pipe", "reason": { "kind": "specialFile" } },
        ]},
        "notTransferred": { "files": 1, "truncated": false, "notSure": [{ "path": "/a/c", "mayBeAt": "/b/c" }], "items": [
            { "path": "/a/d", "reason": "permissionDenied" },
        ]},
        "next": "1 item not copied. Tell the user.",
    });
    assert_eq!(
        said("copy", &settled("copy", outcome)),
        "Copied 1 file, 10 bytes.\n\
         Left out 3 items:\n  \
           /a/b.txt: something there has its name\n  \
           /a/keys, a folder with 2 files: it's protected, like keys, passwords, and Cmdr's own data\n  \
           /a/pipe: it's a pipe, a socket, or a device, with nothing in it to copy\n\
         Couldn't bring over 1 file:\n  \
           /a/d: no permission\n\
         Cmdr can't tell whether 1 item arrived:\n  \
           /a/c: look at /b/c\n\
         Skipped 1 item more."
    );
}

/// ❗ Everything that makes the exit code more than 0 is in the words too, a count this alone has included.
#[test]
fn nothing_that_stayed_goes_unsaid() {
    for (key, value, words) in [
        ("originalsKept", json!(2), "2 originals stay in the old place"),
        ("stayedInSource", json!(1), "1 item stayed in the old place"),
        ("archiveFilesLeftOut", json!(1), "1 file stays in the archive"),
        ("archiveLinksLeftOut", json!(3), "3 links stay in the archive"),
        ("swapsLeftOut", json!(2), "2 items keep their names"),
        ("notConfirmed", json!(true), "didn't confirm"),
        (
            "leftOut",
            Value::Null,
            "Cmdr doesn't know whether it left anything out.",
        ),
        ("filesSkipped", json!(2), "Skipped 2 items."),
    ] {
        let mut outcome = all_of_it(1, 0);
        outcome[key] = value;
        let said = said("copy", &settled("copy", outcome));
        assert_eq!(said.lines().next(), Some("Copied 1 file."));
        assert!(said.contains(words), "{key}: {said}");
    }
    let mut undone = settled("copy", all_of_it(1, 0));
    undone["rollbackState"] = json!("rolledBack");
    assert_eq!(said("copy", &undone), "Copied 1 file.\nAll of it was undone since.");
}

#[test]
fn a_long_list_is_cut_and_says_how_much_more_there_is() {
    let items: Vec<Value> = (0..100)
        .map(|at| json!({ "path": format!("/a/{at}"), "reason": { "kind": "conflict" } }))
        .collect();
    let mut outcome = all_of_it(1, 0);
    outcome["leftOut"] = json!({ "total": 1_250, "items": items });
    let said = said("copy", &settled("copy", outcome));
    assert_eq!(said.lines().count(), 1 + 1 + NAMED + 1, "{said}");
    assert!(said.ends_with("\n  and 1,240 more"), "{said}");
}

#[test]
fn one_that_stopped_says_what_it_did_by_then_and_why() {
    let outcome = json!({
        "ending": "failed", "filesDone": 2, "bytesDone": 2_000, "leftOut": { "total": 0, "items": [] },
        "error": { "type": "insufficient_space", "path": "/Volumes/test_drive" },
    });
    assert_eq!(
        said("copy", &settled("copy", outcome)),
        "It couldn't finish. Copied 2 files, 2.00 kB before it stopped.\nWhy: there isn't enough space (/Volumes/test_drive)."
    );
    let outcome =
        json!({ "ending": "failed", "error": { "type": "something_new" }, "leftOut": { "total": 0, "items": [] } });
    assert_eq!(
        said("copy", &settled("copy", outcome)),
        "It couldn't finish.\nWhy: something new."
    );
    let outcome = json!({ "ending": "cancelled", "filesDone": 2, "leftOut": { "total": 0, "items": [] } });
    assert_eq!(
        said("copy", &settled("copy", outcome)),
        "Canceled. Copied 2 files before that."
    );
}

#[test]
fn a_job_that_goes_on_says_how_far_it_is() {
    let progress = json!({ "filesDone": 3, "filesTotal": 1_000, "bytesDone": 2_900_000, "bytesTotal": 12_000_000 });
    let job = |state: &str| json!({ "operationId": "op-1", "state": state, "progress": progress });
    assert_eq!(
        said("job", &job("running")),
        "It's still going: 3 of 1,000 files, 2.9 MB of 12 MB."
    );
    assert_eq!(
        said("job", &job("paused")),
        "It's paused: 3 of 1,000 files, 2.9 MB of 12 MB."
    );
    let counting = json!({ "filesDone": 1, "filesTotal": null, "bytesDone": 0, "bytesTotal": null });
    assert_eq!(
        how_far(&counting, Units::Si).as_deref(),
        Some("1 file so far, 0 bytes so far")
    );
    let waiting = json!({ "operationId": "op-1", "state": "queued" });
    assert_eq!(said("job", &waiting), "It waits for its turn.");
}

#[test]
fn what_is_done_at_once_says_so_too() {
    let at = |path: &str| json!({ "volumeId": "root", "path": path });
    for (verb, answer, sentence) in [
        (
            "mkdir",
            json!({ "created": "folder", "location": at("/a/new") }),
            "Created the folder /a/new.",
        ),
        (
            "create-file",
            json!({ "created": "file", "location": at("/a/b") }),
            "Created the file /a/b.",
        ),
        (
            "rename",
            json!({ "renamed": 1, "from": at("/a/b.txt"), "to": at("/a/c.txt") }),
            "Renamed /a/b.txt to c.txt.",
        ),
        (
            "copy",
            json!({ "started": "copy", "operationId": "op-1", "sources": 2 }),
            "Started job op-1.",
        ),
        ("tag", json!({ "tagged": 1, "alreadyAsAsked": 2 }), "Tagged 1 file."),
        ("untag", json!({ "tagged": 2 }), "Took the tags off 2 files."),
        (
            "cancel",
            json!({ "action": "cancel", "operationIds": ["op-1", "typo"], "changed": ["op-1"] }),
            "Canceled 1 job. Cmdr has none going with the id typo.",
        ),
        (
            "pause",
            json!({ "action": "pause", "operationIds": ["op-1"], "changed": [] }),
            "That's how it was already.",
        ),
        (
            "pause-all",
            json!({ "action": "pauseAll", "operationIds": [], "changed": [] }),
            "No job is running, so there's nothing to pause.",
        ),
        (
            "tag",
            json!({ "tagged": 1, "skipped": [{ "path": "/a/b", "reason": "unreadable" }], "skippedTotal": 1, "stoppedAt": "/a/c", "notTagged": 2 }),
            "Tagged 1 file.\nLeft out 1 file:\n  /a/b: its tags can't be read\n2 files not reached: the drive stopped answering at /a/c.",
        ),
    ] {
        assert_eq!(said(verb, &answer), sentence);
    }
}

/// A read, a dry run, and an answer newer than this keep their table or their fields.
#[test]
fn what_no_sentence_fits_stays_as_it_is() {
    let verbs = Verbs::read().expect("the embedded file reads");
    for (verb, answer) in [
        ("list", json!({ "children": [] })),
        ("copy", json!({ "dryRun": true, "wouldCopy": [] })),
        ("copy", json!({ "miss": "notFound" })),
        ("copy", json!({ "somethingNew": 1 })),
        ("connect", json!({ "outcome": "needsApproval" })),
    ] {
        assert_eq!(of(verbs.find(verb).expect("a verb"), &answer, Units::Si), None);
    }
}

/// ❗ A name on a disk is anyone's text, here as in a table.
#[test]
fn a_name_can_neither_fake_a_line_nor_drive_the_terminal() {
    let evil = "a\nCopied 9 files.\u{1b}[2J";
    let mut outcome = all_of_it(1, 0);
    outcome["leftOut"] = json!({ "total": 1, "items": [{ "path": evil, "reason": { "kind": evil } }] });
    outcome["error"] = json!({ "type": evil, "path": evil });
    outcome["notTransferred"] = json!({ "files": 1, "items": [{ "path": evil, "reason": evil }], "notSure": [{ "path": evil, "mayBeAt": evil }] });
    let at = json!({ "path": evil });
    for (verb, answer) in [
        ("copy", settled("copy", outcome)),
        ("mkdir", json!({ "created": "folder", "location": at })),
        ("rename", json!({ "renamed": 1, "from": at, "to": at })),
        ("connect", json!({ "outcome": "connected", "location": at })),
        ("eject", json!({ "outcome": "unmounted", "message": evil })),
        (
            "cancel",
            json!({ "action": "cancel", "operationIds": [evil], "changed": [] }),
        ),
        (
            "tag",
            json!({ "tagged": 1, "stoppedAt": evil, "skippedTotal": 1, "skipped": [{ "path": evil, "reason": evil }] }),
        ),
        ("copy", json!({ "started": "copy", "operationId": evil })),
    ] {
        let said = said(verb, &answer);
        assert!(!said.lines().any(|line| line.starts_with("Copied 9")), "{verb}: {said}");
        assert_eq!(
            said.chars().find(|c| c.is_control() && *c != '\n'),
            None,
            "{verb}: {said:?}"
        );
    }
}
