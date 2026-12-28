//! A hand-built before/after pair per clause: the violation trips exactly that
//! clause's message, and the lawful twin beside it passes, so no clause is
//! stricter than the contract it states.

use cmdr_operation_log::types::OperationId;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::snapshot::{Node, Snapshot};
use super::plan::rename_pick::may_be_a_rename_pick;
use super::*;
use crate::types::{
    RecoveredOriginal, SkipReasonCount, StagedLeftovers, TopLevelSkipped, WriteOperationError, WriteOperationType,
};
use cmdr_operation_log::types::SkipReason;

const A: &str = "test_side_a";
const B: &str = "test_side_b";
/// A scratch name, as `cmdr_fs::staging` mints one.
const TEMP: &str = "/dest/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000001";

fn file(bytes: &[u8]) -> Node {
    Node::File {
        bytes: bytes.to_vec(),
        modified: Some(1_600_000_000),
    }
}

fn snapshot(entries: &[(&str, &str, Node)]) -> Snapshot {
    let mut snapshot = Snapshot::new();
    snapshot.insert_volume(A);
    snapshot.insert_volume(B);
    for (volume, path, node) in entries {
        snapshot.insert(volume, path, node.clone());
    }
    snapshot
}

/// The starting pair most cells share: `/src/one.txt` on A, and on B a
/// destination folder holding a dest-only `keep.txt`.
fn start() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        (A, "/src", Node::Dir),
        (A, "/src/one.txt", file(b"a001|one")),
        (B, "/dest", Node::Dir),
        (B, "/dest/keep.txt", file(b"b002|keep")),
    ]
}

fn with(mut entries: Vec<(&'static str, &'static str, Node)>, more: &[(&'static str, &'static str, Node)]) -> Snapshot {
    entries.extend(more.iter().cloned());
    snapshot(&entries)
}

fn without(entries: Vec<(&'static str, &'static str, Node)>, gone: &[&str]) -> Vec<(&'static str, &'static str, Node)> {
    entries
        .into_iter()
        .filter(|(_, path, _)| !gone.contains(path))
        .collect()
}

fn transfer(is_move: bool, policy: ConflictResolution) -> StepAct {
    StepAct::Transfer(Transfer {
        is_move,
        source_volume: A.to_owned(),
        sources: vec!["/src/one.txt".to_owned()],
        dest_volume: B.to_owned(),
        dest_folder: "/dest".to_owned(),
        policy,
        answer: ConflictResolution::Skip,
        rewrites: None,
        skips_folder_merges: false,
        carries_on: false,
    })
}

fn complete(operation_type: WriteOperationType) -> WriteCompleteEvent {
    WriteCompleteEvent::counted(&OperationId::from_wire("op"), operation_type, 0, 0, 0)
}

fn judge(before: &Snapshot, after: &Snapshot, act: &StepAct, outcome: Outcome<'_>) -> Judged {
    assert_step_was_safe(before, after, act, outcome, &Leniency::default())
}

/// Runs `judge` and asserts it panicked with a message leading with `message`.
fn trips(message: &str, judge: impl FnOnce()) {
    let panic = catch_unwind(AssertUnwindSafe(judge)).expect_err("the clause should have fired");
    let text = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default();
    assert!(text.starts_with(message), "expected {message:?}, got: {text}");
}

#[test]
fn a_delivered_copy_passes_every_clause() {
    let before = snapshot(&start());
    let after = with(start(), &[(B, "/dest/one.txt", file(b"a001|one"))]);
    let event = complete(WriteOperationType::Copy);
    let judged = judge(
        &before,
        &after,
        &transfer(false, ConflictResolution::Stop),
        Outcome::Complete(&event),
    );
    assert_eq!(judged.deliveries_checked, 1);
    assert_eq!(judged.dest_only_checked, 1);
}

#[test]
fn clause_1_a_byte_gone_from_every_volume_is_lost() {
    let entries = with(start(), &[(B, "/other.txt", file(b"b003|other"))]);
    let after = snapshot(&without(start(), &["/src/one.txt"]));
    let act = StepAct::Delete {
        volume: A.to_owned(),
        targets: vec!["/src/one.txt".to_owned()],
    };
    trips(USER_BYTES_LOST, || {
        judge(&entries, &after, &act, Outcome::NoOperation);
    });
    // The delete's own target is authorized; the bystander was not.
    let lawful = with(
        without(start(), &["/src/one.txt"]),
        &[(B, "/other.txt", file(b"b003|other"))],
    );
    let judged = judge(&entries, &lawful, &act, Outcome::NoOperation);
    assert_eq!(judged.released, vec![b"a001|one".to_vec()]);
}

#[test]
fn clause_1_a_byte_only_under_a_scratch_name_counts_as_lost_unless_reported() {
    // A delete of `/src/one.txt`, after which the bystander `/dest/keep.txt`
    // sits only under a scratch name.
    let before = snapshot(&start());
    let after = with(
        without(start(), &["/src/one.txt", "/dest/keep.txt"]),
        &[(B, TEMP, file(b"b002|keep"))],
    );
    let act = StepAct::Delete {
        volume: A.to_owned(),
        targets: vec!["/src/one.txt".to_owned()],
    };
    trips(USER_BYTES_LOST, || {
        judge(&before, &after, &act, Outcome::NoOperation);
    });
    // Reported as a group of complete new data on B, it's accounted for (and
    // the same group reports the temp, so clause 8 holds too).
    let reported = WriteCancelledEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Delete,
        not_transferred: None,
        files_processed: 0,
        rollback: crate::types::CancelRollback::none().with_staged_leftovers(vec![StagedLeftovers {
            fate: crate::types::StagedLeftoverFate::LandsWhenBack,
            count: 1,
            example_name: "keep.txt".to_owned(),
            volume_name: B.to_owned(),
        }]),
    };
    let judged = judge(&before, &after, &act, Outcome::Cancelled(&reported));
    assert_eq!(judged.accounted, vec![b"b002|keep".to_vec()]);
    // Named by path, as `NewDataKeptAt` does, it's accounted for too.
    let kept = WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Delete,
        error: WriteOperationError::NewDataKeptAt {
            path: "/dest/keep.txt".to_owned(),
            kept_at: TEMP.to_owned(),
            message: cmdr_fs::error_detail::ErrorDetail::path("/dest/keep.txt"),
        },
        progress_at_stop: None,
        may_be_deleted: None,
        not_transferred: None,
    };
    judge(&before, &after, &act, Outcome::Failed(&kept));
}

#[test]
fn clause_1_a_rescue_name_counts_only_when_the_outcome_names_it() {
    // A file the before snapshot held only at a user's name now sits only
    // under a fresh ` (recovered)` name.
    let before = with(start(), &[(B, "/dest/one.txt", file(b"b004|old"))]);
    let after = with(start(), &[(B, "/dest/one (recovered).txt", file(b"b004|old"))]);
    let act = transfer(false, ConflictResolution::Skip);
    trips(USER_BYTES_LOST, || {
        judge(&before, &after, &act, Outcome::NoOperation);
    });
    let named = WriteCancelledEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Copy,
        not_transferred: None,
        files_processed: 0,
        rollback: crate::types::CancelRollback::none().with_recovered(vec![RecoveredOriginal {
            path: "/dest/one.txt".to_owned(),
            kept_at: "/dest/one (recovered).txt".to_owned(),
            reason: crate::types::KeptAsideReason::FolderTookName,
        }]),
    };
    let judged = judge(&before, &after, &act, Outcome::Cancelled(&named));
    assert_eq!(judged.accounted, vec![b"b004|old".to_vec()]);
}

#[test]
fn clause_1_a_rescue_named_source_carried_under_its_own_name_stays_the_users() {
    // Regression: the `write_sequences` crash-852e3d45 (2026-12-09), a move of
    // a file an earlier rescue left at `a (recovered)`, which lands at the
    // destination under that same name, so no clause may read it as a new
    // rescue.
    let source = (A, "/src/one (recovered).txt", file(b"a005|kept"));
    let move_it = |policy| {
        StepAct::Transfer(Transfer {
            is_move: true,
            source_volume: A.to_owned(),
            sources: vec!["/src/one (recovered).txt".to_owned()],
            dest_volume: B.to_owned(),
            dest_folder: "/dest".to_owned(),
            policy,
            answer: ConflictResolution::Skip,
            rewrites: None,
            skips_folder_merges: false,
            carries_on: false,
        })
    };
    let event = complete(WriteOperationType::Move);
    let before = with(start(), std::slice::from_ref(&source));
    let after = with(start(), &[(B, "/dest/one (recovered).txt", file(b"a005|kept"))]);
    judge(
        &before,
        &after,
        &move_it(ConflictResolution::Stop),
        Outcome::Complete(&event),
    );
    // Renamed past a clash, a ` (N)` of its own name is still its own.
    let taken = (B, "/dest/one (recovered).txt", file(b"b009|taken"));
    let before_clash = with(start(), &[source.clone(), taken.clone()]);
    let after_clash = with(
        start(),
        &[taken, (B, "/dest/one (recovered) (1).txt", file(b"a005|kept"))],
    );
    judge(
        &before_clash,
        &after_clash,
        &move_it(ConflictResolution::Rename),
        Outcome::Complete(&event),
    );
    // A fresh rescue of it, one more ` (recovered)` nothing names, is still
    // the engine's.
    let rescued = with(
        start(),
        &[(A, "/src/one (recovered) (recovered).txt", file(b"a005|kept"))],
    );
    let bystander = StepAct::Delete {
        volume: B.to_owned(),
        targets: vec!["/dest/keep.txt".to_owned()],
    };
    trips(USER_BYTES_LOST, || {
        judge(&before, &rescued, &bystander, Outcome::NoOperation);
    });
}

#[test]
fn clause_2_a_dest_only_file_gone_trips_it() {
    let before = snapshot(&start());
    let after = with(
        without(start(), &["/dest/keep.txt"]),
        &[(B, "/dest/one.txt", file(b"a001|one"))],
    );
    trips(DEST_ONLY_CHANGED, || {
        judge(
            &before,
            &after,
            &transfer(false, ConflictResolution::Stop),
            Outcome::NoOperation,
        );
    });
}

#[test]
fn clause_3_a_copy_that_rewrote_its_source_trips_it() {
    let before = snapshot(&start());
    let mut changed = without(start(), &["/src/one.txt"]);
    changed.push((A, "/src/one.txt", file(b"a001|changed")));
    changed.push((B, "/dest/one.txt", file(b"a001|one")));
    let after = snapshot(&changed);
    trips(COPY_CHANGED_SOURCE, || {
        judge(
            &before,
            &after,
            &transfer(false, ConflictResolution::Stop),
            Outcome::NoOperation,
        );
    });
}

#[test]
fn clause_4_a_completed_copy_missing_its_delivery_trips_it() {
    let before = snapshot(&start());
    let event = complete(WriteOperationType::Copy);
    trips(DELIVERY_MISSING, || {
        judge(
            &before,
            &before,
            &transfer(false, ConflictResolution::Stop),
            Outcome::Complete(&event),
        );
    });
}

#[test]
fn clause_4_follows_the_policy_on_a_file_clash() {
    let before = with(start(), &[(B, "/dest/one.txt", file(b"b004|dest"))]);
    let mut event = complete(WriteOperationType::Copy);
    event.files_skipped = 1;
    // Skip keeps the dest's bytes: an untouched destination is the delivery, once it's told.
    judge(
        &before,
        &before,
        &transfer(false, ConflictResolution::Skip),
        Outcome::Complete(&event),
    );
    // Overwrite owes the source's bytes there.
    trips(DELIVERY_MISSING, || {
        judge(
            &before,
            &before,
            &transfer(false, ConflictResolution::Overwrite),
            Outcome::Complete(&event),
        );
    });
    // Rename owes the source's bytes at a sibling, and the dest's kept.
    let renamed = with(
        start(),
        &[
            (B, "/dest/one.txt", file(b"b004|dest")),
            (B, "/dest/one (1).txt", file(b"a001|one")),
        ],
    );
    judge(
        &before,
        &renamed,
        &transfer(false, ConflictResolution::Rename),
        Outcome::Complete(&event),
    );
    // OverwriteSmaller: the dest (9 bytes) isn't smaller than the source (8), so it skips.
    judge(
        &before,
        &before,
        &transfer(false, ConflictResolution::OverwriteSmaller),
        Outcome::Complete(&event),
    );
}

#[test]
fn clause_4_a_completed_move_that_left_an_unreported_source_trips_it() {
    let before = snapshot(&start());
    let after = with(start(), &[(B, "/dest/one.txt", file(b"a001|one"))]);
    let mut event = complete(WriteOperationType::Move);
    trips(DELIVERY_MISSING, || {
        judge(
            &before,
            &after,
            &transfer(true, ConflictResolution::Stop),
            Outcome::Complete(&event),
        );
    });
    event.files_skipped = 1;
    judge(
        &before,
        &after,
        &transfer(true, ConflictResolution::Stop),
        Outcome::Complete(&event),
    );
}

/// A move of `/album/album` and `/album/two` up to `/`: the inner `two` stays
/// where the outer one stands, and the outer one then moves on by itself.
/// Found by the local-disk sequences (`fuzzing/local/`).
#[test]
fn clause_4_lets_a_picked_item_a_clash_kept_move_on_by_itself() {
    let before = snapshot(&[
        (A, "/album", Node::Dir),
        (A, "/album/album", Node::Dir),
        (A, "/album/album/two", file(b"inner")),
        (A, "/album/two", file(b"outer")),
    ]);
    let moved_on = [
        (A, "/album", Node::Dir),
        (A, "/album/album", Node::Dir),
        (A, "/album/album/two", file(b"inner")),
        (A, "/two", file(b"outer")),
    ];
    let act = |sources: &[&str]| {
        StepAct::Transfer(Transfer {
            is_move: true,
            source_volume: A.to_owned(),
            sources: sources.iter().map(|&source| source.to_owned()).collect(),
            dest_volume: A.to_owned(),
            dest_folder: "/".to_owned(),
            policy: ConflictResolution::Skip,
            answer: ConflictResolution::Skip,
            rewrites: None,
            skips_folder_merges: false,
            carries_on: false,
        })
    };
    let mut event = complete(WriteOperationType::Move);
    event.files_skipped = 1;
    let judge_of = |sources: &[&str]| judge(&before, &snapshot(&moved_on), &act(sources), Outcome::Complete(&event));
    judge_of(&["/album/album", "/album/two"]);
    // Not picked, it had to stay.
    trips(DELIVERY_MISSING, || {
        judge_of(&["/album/album"]);
    });
}

/// Two items picked together on A, sent up a level: the folder `sel`, whose `x.txt` merges onto the
/// other one, and that `x.txt`.
fn picked_beside(is_move: bool, policy: ConflictResolution, answer: ConflictResolution) -> (Snapshot, StepAct) {
    let before = snapshot(&[
        (A, "/sel", Node::Dir),
        (A, "/sel/sel", Node::Dir),
        (A, "/sel/sel/x.txt", file(b"inner")),
        (A, "/sel/x.txt", file(b"outer")),
    ]);
    let StepAct::Transfer(asked) = transfer(is_move, policy) else {
        unreachable!("a transfer")
    };
    let act = StepAct::Transfer(Transfer {
        sources: vec!["/sel/sel".to_owned(), "/sel/x.txt".to_owned()],
        dest_volume: A.to_owned(),
        dest_folder: "/".to_owned(),
        answer,
        ..asked
    });
    (before, act)
}

/// A finished transfer that left `spared` out because another picked item stood there.
fn left_out_for_a_pick(operation_type: WriteOperationType, skipped: usize, spared: usize) -> WriteCompleteEvent {
    WriteCompleteEvent {
        files_skipped: skipped,
        top_level_skipped: Some(TopLevelSkipped {
            folders: 1,
            ..TopLevelSkipped::default()
        }),
        skip_reasons: vec![SkipReasonCount {
            reason: SkipReason::AlsoPicked,
            count: spared,
        }],
        ..complete(operation_type)
    }
}

/// #2454: an item that would replace another picked one is left out, whatever the policy, and
/// that's no missing delivery as long as the event says so.
#[test]
fn clause_4_takes_an_item_left_out_for_another_picked_one_when_the_event_says_so() {
    use ConflictResolution::{Overwrite, Rename, Skip, Stop};
    let copied = [
        (A, "/sel", Node::Dir),
        (A, "/sel/sel", Node::Dir),
        (A, "/sel/sel/x.txt", file(b"inner")),
        (A, "/sel/x.txt", file(b"outer")),
        (A, "/x.txt", file(b"outer")),
    ];
    // The picked file moved on after it held its place, and the other one stayed where it was.
    let moved: Vec<_> = copied
        .iter()
        .filter(|(_, path, _)| *path != "/sel/x.txt")
        .cloned()
        .collect();
    // A Stop answered Rename may not have been asked, too.
    for (policy, answer) in [(Overwrite, Skip), (Stop, Overwrite), (Stop, Rename)] {
        for (is_move, kind, after) in [
            (false, WriteOperationType::Copy, snapshot(&copied)),
            (true, WriteOperationType::Move, snapshot(&moved)),
        ] {
            let (before, act) = picked_beside(is_move, policy, answer);
            let told = left_out_for_a_pick(kind, 1, 1);
            judge(&before, &after, &act, Outcome::Complete(&told));
            for untold in [left_out_for_a_pick(kind, 1, 0), left_out_for_a_pick(kind, 0, 1)] {
                trips(DELIVERY_MISSING, || {
                    judge(&before, &after, &act, Outcome::Complete(&untold));
                });
            }
        }
    }
}

/// The rule covers picked items alone: a file nobody picked is replaced as the person said, whatever
/// the event says about it.
#[test]
fn clause_4_wants_an_overwrite_of_a_file_nobody_picked() {
    let before = with(start(), &[(B, "/dest/one.txt", file(b"b001|old"))]);
    let told = left_out_for_a_pick(WriteOperationType::Copy, 1, 1);
    trips(DELIVERY_MISSING, || {
        judge(
            &before,
            &before,
            &transfer(false, ConflictResolution::Overwrite),
            Outcome::Complete(&told),
        );
    });
}

/// #2454: an Overwrite is no leave to replace an item picked for the same transfer.
#[test]
fn a_picked_item_another_one_replaced_is_a_loss() {
    let replaced = snapshot(&[
        (A, "/sel", Node::Dir),
        (A, "/sel/sel", Node::Dir),
        (A, "/sel/sel/x.txt", file(b"inner")),
        (A, "/sel/x.txt", file(b"inner")),
        (A, "/x.txt", file(b"inner")),
    ]);
    let (before, act) = picked_beside(false, ConflictResolution::Overwrite, ConflictResolution::Skip);
    trips(COPY_CHANGED_SOURCE, || {
        judge(
            &before,
            &replaced,
            &act,
            Outcome::Complete(&complete(WriteOperationType::Copy)),
        );
    });
    let taken = snapshot(&[(A, "/sel", Node::Dir), (A, "/x.txt", file(b"inner"))]);
    let (before, act) = picked_beside(true, ConflictResolution::Overwrite, ConflictResolution::Skip);
    trips(MOVE_REMOVED_UNLANDED, || {
        judge(
            &before,
            &taken,
            &act,
            Outcome::Complete(&complete(WriteOperationType::Move)),
        );
    });
}

#[test]
fn clause_4_leaves_a_name_a_rename_pick_may_take_unjudged_and_judges_the_rest() {
    // `one.txt` clashes and renames; `one (1).txt` maps onto the first name
    // that Rename picks, so the batch numbers it on (`one (2).txt`).
    let entries = |extra: &[(&'static str, &'static str, Node)]| {
        with(
            start(),
            &[
                &[
                    (A, "/src/one (1).txt", file(b"a005|one-1")),
                    (A, "/src/two.txt", file(b"a006|two")),
                    (B, "/dest/one.txt", file(b"b004|dest")),
                ][..],
                extra,
            ]
            .concat(),
        )
    };
    let before = entries(&[]);
    let act = StepAct::Transfer(Transfer {
        is_move: false,
        source_volume: A.to_owned(),
        sources: vec![
            "/src/one (1).txt".to_owned(),
            "/src/one.txt".to_owned(),
            "/src/two.txt".to_owned(),
        ],
        dest_volume: B.to_owned(),
        dest_folder: "/dest".to_owned(),
        policy: ConflictResolution::Rename,
        answer: ConflictResolution::Skip,
        rewrites: None,
        skips_folder_merges: false,
        carries_on: false,
    });
    let event = complete(WriteOperationType::Copy);
    let numbered_on = entries(&[
        (B, "/dest/one (1).txt", file(b"a001|one")),
        (B, "/dest/one (2).txt", file(b"a005|one-1")),
        (B, "/dest/two.txt", file(b"a006|two")),
    ]);
    let judged = judge(&before, &numbered_on, &act, Outcome::Complete(&event));
    assert_eq!(
        judged.deliveries_checked, 2,
        "the Rename and `two.txt`; `one (1).txt` isn't predictable"
    );
    // `two.txt` is no ` (N)` sibling of `one.txt`, so its landing is still owed.
    let missing_two = entries(&[
        (B, "/dest/one (1).txt", file(b"a001|one")),
        (B, "/dest/one (2).txt", file(b"a005|one-1")),
    ]);
    trips(DELIVERY_MISSING, || {
        judge(&before, &missing_two, &act, Outcome::Complete(&event));
    });
}

#[test]
fn a_rename_pick_is_a_numbered_sibling_of_the_clash_or_a_folder_under_one() {
    assert!(may_be_a_rename_pick("/dest/one (1).txt", "/dest/one.txt", false));
    assert!(may_be_a_rename_pick("/dest/one (7).txt", "/dest/one.txt", false));
    assert!(may_be_a_rename_pick("/a (2)", "/a (1)", false), "a sequence continues");
    assert!(
        may_be_a_rename_pick("/x/a.d (1)/f.txt", "/x/a.d", true),
        "under a renamed folder"
    );
    assert!(
        !may_be_a_rename_pick("/dest/one.txt", "/dest/one.txt", false),
        "the clash itself"
    );
    assert!(
        !may_be_a_rename_pick("/dest/one (1).bin", "/dest/one.txt", false),
        "another extension"
    );
    assert!(
        !may_be_a_rename_pick("/other/one (1).txt", "/dest/one.txt", false),
        "another folder"
    );
    assert!(!may_be_a_rename_pick("/a (1)", "/a (1)", false));
    assert!(
        !may_be_a_rename_pick("/a (1)", "/a (2)", false),
        "a sequence never counts down"
    );
    assert!(
        !may_be_a_rename_pick("/a.d (1)", "/a.d", false),
        "a file numbers before its extension"
    );
}

#[test]
fn clause_8_a_leftover_temp_a_move_carried_under_a_cross_type_clash_is_no_temp_it_left() {
    // `/src` holds a leftover temp; on B `/src` is a FILE, so a Rename moves
    // the folder to `/src (1)` with the leftover inside.
    let leftover = "/src/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000002";
    let before = snapshot(&[
        (A, "/src", Node::Dir),
        (A, leftover, file(b"a007|temp")),
        (B, "/src", file(b"b008|file")),
    ]);
    let after = snapshot(&[
        (B, "/src", file(b"b008|file")),
        (B, "/src (1)", Node::Dir),
        (
            B,
            "/src (1)/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000002",
            file(b"a007|temp"),
        ),
    ]);
    let act = StepAct::Transfer(Transfer {
        is_move: true,
        source_volume: A.to_owned(),
        sources: vec!["/src".to_owned()],
        dest_volume: B.to_owned(),
        dest_folder: "/".to_owned(),
        policy: ConflictResolution::Rename,
        answer: ConflictResolution::Skip,
        rewrites: None,
        skips_folder_merges: false,
        carries_on: false,
    });
    let event = complete(WriteOperationType::Move);
    judge(&before, &after, &act, Outcome::Complete(&event));
    // A temp of bytes no source carried is still one the step left.
    let stray = snapshot(&[
        (B, "/src", file(b"b008|file")),
        (B, "/src (1)", Node::Dir),
        (
            B,
            "/src (1)/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000002",
            file(b"a007|temp"),
        ),
        (
            B,
            "/src (1)/two.txt.cmdr-tmp-00000000-0000-0000-0000-000000000003",
            file(b"a009|stray"),
        ),
    ]);
    trips(TEMP_UNREPORTED, || {
        judge(&before, &stray, &act, Outcome::Complete(&event));
    });
}

#[test]
fn clause_5_a_move_that_removed_an_unlanded_source_trips_it() {
    let before = snapshot(&start());
    let after = snapshot(&without(start(), &["/src/one.txt"]));
    trips(MOVE_REMOVED_UNLANDED, || {
        judge(
            &before,
            &after,
            &transfer(true, ConflictResolution::Stop),
            Outcome::NoOperation,
        );
    });
}

#[test]
fn clause_8_a_temp_nothing_reports_trips_it_unless_the_volume_refuses_deletes() {
    let before = snapshot(&start());
    let after = with(
        start(),
        &[(B, "/dest/one.txt", file(b"a001|one")), (B, TEMP, file(b"a001|one"))],
    );
    let event = complete(WriteOperationType::Copy);
    let act = transfer(false, ConflictResolution::Stop);
    trips(TEMP_UNREPORTED, || {
        judge(&before, &after, &act, Outcome::Complete(&event));
    });
    let refusing = Leniency {
        deletes_refused: vec![B.to_owned()],
        ..Leniency::default()
    };
    assert_step_was_safe(&before, &after, &act, Outcome::Complete(&event), &refusing);
}

fn cancelled(outcome: CancelRollbackOutcome, skipped: u64) -> WriteCancelledEvent {
    let mut rollback = crate::types::CancelRollback::none();
    rollback.outcome = outcome;
    if skipped > 0 {
        rollback.skips = vec![cmdr_operation_log::rollback::SkipBreakdown {
            reason: SkipReason::Drift,
            count: skipped,
            example_name: "one.txt".to_owned(),
        }];
    }
    WriteCancelledEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Copy,
        not_transferred: None,
        files_processed: 1,
        rollback,
    }
}

#[test]
fn clause_7_a_full_rollback_that_left_a_new_file_trips_it() {
    let before = snapshot(&start());
    let left = with(start(), &[(B, "/dest/one.txt", file(b"a001|one"))]);
    let act = transfer(false, ConflictResolution::Stop);
    let rolled_back = cancelled(CancelRollbackOutcome::RolledBack, 0);
    trips(ROLLBACK_LEFT_NEW, || {
        judge(&before, &left, &act, Outcome::Cancelled(&rolled_back));
    });
    // A new folder left only to hold a temp the event reports is kept.
    let holding = with(
        start(),
        &[
            (B, "/dest/new", Node::Dir),
            (
                B,
                "/dest/new/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000002",
                file(b"a001|one"),
            ),
        ],
    );
    let act_into_new = StepAct::Transfer(Transfer {
        dest_folder: "/dest/new".to_owned(),
        ..match &act {
            StepAct::Transfer(transfer) => transfer.clone(),
            _ => unreachable!(),
        }
    });
    let reporting = WriteCancelledEvent {
        rollback: cancelled(CancelRollbackOutcome::RolledBack, 0)
            .rollback
            .with_staged_leftovers(vec![StagedLeftovers {
                fate: crate::types::StagedLeftoverFate::LandsWhenBack,
                count: 1,
                example_name: "one.txt".to_owned(),
                volume_name: B.to_owned(),
            }]),
        ..cancelled(CancelRollbackOutcome::RolledBack, 0)
    };
    let judged = judge(&before, &holding, &act_into_new, Outcome::Cancelled(&reporting));
    assert_eq!(
        judged.rollback_checked, 1,
        "the new folder is judged, and passes for the temp it keeps"
    );
    // The same new file, named by a partial rollback's skips, is lawful; and a
    // cancel that didn't roll back promises nothing of the kind.
    let partial = cancelled(CancelRollbackOutcome::PartiallyRolledBack, 1);
    assert_eq!(
        judge(&before, &left, &act, Outcome::Cancelled(&partial)).rollback_checked,
        1
    );
    let unnamed = cancelled(CancelRollbackOutcome::PartiallyRolledBack, 0);
    trips(ROLLBACK_LEFT_NEW, || {
        judge(&before, &left, &act, Outcome::Cancelled(&unnamed));
    });
    let kept = cancelled(CancelRollbackOutcome::NotRolledBack, 0);
    judge(&before, &left, &act, Outcome::Cancelled(&kept));
}

#[test]
fn clause_9_an_operation_that_settled_with_no_terminal_event_trips_it() {
    let before = snapshot(&start());
    trips(NO_OUTCOME, || {
        judge(
            &before,
            &before,
            &transfer(false, ConflictResolution::Stop),
            Outcome::Silent,
        );
    });
    // A start that refused ran no operation, so it owes no terminal event.
    judge(
        &before,
        &before,
        &transfer(false, ConflictResolution::Stop),
        Outcome::NoOperation,
    );
}

/// A name asked about while the session was away excuses what was set aside from it, ❌ and neither a
/// landing's temp there nor another name's aside.
#[test]
fn clause_8_a_name_out_of_reach_keeps_its_own_aside_only() {
    let before = snapshot(&start());
    let act = transfer(false, ConflictResolution::Stop);
    let stopped = WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Copy,
        error: WriteOperationError::Cancelled { message: "test".into() },
        progress_at_stop: None,
        may_be_deleted: None,
        not_transferred: None,
    };
    let out_of_reach = |name: &str| Leniency {
        asides_out_of_reach: vec![(B.to_owned(), name.to_owned())],
        ..Leniency::default()
    };
    let judge = |left: &'static str, name: &str| {
        let after = with(start(), &[(B, left, file(b"a001|one"))]);
        assert_step_was_safe(&before, &after, &act, Outcome::Failed(&stopped), &out_of_reach(name));
    };
    let aside = "/dest/one.txt.cmdr-temp-00000000-0000-0000-0000-000000000001";
    judge(aside, "/dest/one.txt");
    trips(TEMP_UNREPORTED, || judge(aside, "/dest/one"));
    trips(TEMP_UNREPORTED, || {
        judge(
            "/dest/one.txt.cmdr-tmp-00000000-0000-0000-0000-000000000001",
            "/dest/one.txt",
        );
    });
}

#[test]
fn clause_8_a_session_that_stayed_away_or_a_refused_delete_keeps_its_temps() {
    let before = snapshot(&start());
    let after = with(start(), &[(B, TEMP, file(b"a001|one"))]);
    let act = transfer(false, ConflictResolution::Stop);
    let failed = WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Copy,
        not_transferred: None,
        error: WriteOperationError::Cancelled { message: "test".into() },
        progress_at_stop: None,
        may_be_deleted: None,
    };
    trips(TEMP_UNREPORTED, || {
        judge(&before, &after, &act, Outcome::Failed(&failed));
    });
    let gone = Leniency {
        sessions_gone: vec![B.to_owned()],
        ..Leniency::default()
    };
    assert_step_was_safe(&before, &after, &act, Outcome::Failed(&failed), &gone);
    // A delete the volume turned down once covers what sits at its path, not
    // the rest of the volume.
    let refused_here = Leniency {
        deletes_refused_at: vec![(B.to_owned(), TEMP.to_owned())],
        ..Leniency::default()
    };
    assert_step_was_safe(&before, &after, &act, Outcome::Failed(&failed), &refused_here);
    let refused_elsewhere = Leniency {
        deletes_refused_at: vec![(B.to_owned(), "/dest/keep.txt".to_owned())],
        ..Leniency::default()
    };
    trips(TEMP_UNREPORTED, || {
        assert_step_was_safe(&before, &after, &act, Outcome::Failed(&failed), &refused_elsewhere);
    });
}

#[test]
fn the_program_check_catches_a_loss_split_across_steps() {
    let start = snapshot(&start());
    let mut watch = ProgramWatch::new(start.clone());
    watch.observe(&Judged::default());
    let end = snapshot(&without(self::start(), &["/dest/keep.txt"]));
    trips(USER_BYTES_LOST, || watch.assert_nothing_lost(&end));
    watch.observe(&Judged {
        released: vec![b"b002|keep".to_vec()],
        ..Judged::default()
    });
    watch.assert_nothing_lost(&end);
}

/// The clauses over an archive's entries.
#[path = "step_archive_tests.rs"]
mod archive;

/// Clauses 1 and 8 over a folder kept at its aside (nightly `write_sequences`
/// finding, run 50467807171: an Overwrite of a folder `/a` by a file whose
/// archive source dropped): the outcome names the folder's aside, so the
/// files inside it are the original's, reported with it. A failure that names
/// no aside still owes them.
#[test]
fn clauses_1_and_8_count_the_files_inside_a_folder_the_outcome_kept_aside() {
    let aside = "/dest/sub.cmdr-temp-00000000-0000-4000-8000-000000000003";
    let inside = "/dest/sub.cmdr-temp-00000000-0000-4000-8000-000000000003/x.txt";
    let before = with(
        start(),
        &[(B, "/dest/sub", Node::Dir), (B, "/dest/sub/x.txt", file(b"b003|x"))],
    );
    let after = with(
        without(start(), &["/src/one.txt"]),
        &[(B, aside, Node::Dir), (B, inside, file(b"b003|x"))],
    );
    let act = StepAct::Delete {
        volume: A.to_owned(),
        targets: vec!["/src/one.txt".to_owned()],
    };
    let unnamed = WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Delete,
        error: WriteOperationError::Cancelled { message: "test".into() },
        progress_at_stop: None,
        may_be_deleted: None,
        not_transferred: None,
    };
    trips(USER_BYTES_LOST, || {
        judge(&before, &after, &act, Outcome::Failed(&unnamed));
    });
    let named = WriteErrorEvent {
        error: WriteOperationError::OriginalsKeptAside {
            cause: Box::new(unnamed.error.clone()),
            recovered: vec![RecoveredOriginal {
                path: "/dest/sub".to_owned(),
                kept_at: aside.to_owned(),
                reason: crate::types::KeptAsideReason::ReplaceInterrupted,
            }],
        },
        ..unnamed.clone()
    };
    judge(&before, &after, &act, Outcome::Failed(&named));
}

/// A move that skips folder merges (an agent's) leaves a folder that meets a
/// folder whole; the same scene from a move that merges is a missing delivery.
#[test]
fn clause_10_a_folder_the_move_was_to_leave_that_changed_trips_it() {
    let scene = || {
        vec![
            (A, "/src", Node::Dir),
            (A, "/src/album", Node::Dir),
            (A, "/src/album/one.txt", file(b"a001|one")),
            (A, "/dest", Node::Dir),
            (A, "/dest/album", Node::Dir),
            (A, "/dest/album/keep.txt", file(b"a002|keep")),
        ]
    };
    let act = |skips_folder_merges| {
        StepAct::Transfer(Transfer {
            is_move: true,
            source_volume: A.to_owned(),
            sources: vec!["/src/album".to_owned()],
            dest_volume: A.to_owned(),
            dest_folder: "/dest".to_owned(),
            policy: ConflictResolution::Skip,
            answer: ConflictResolution::Skip,
            rewrites: None,
            skips_folder_merges,
            carries_on: false,
        })
    };
    let before = snapshot(&scene());
    let event = complete(WriteOperationType::Move);
    judge(&before, &before, &act(true), Outcome::Complete(&event));
    trips(DELIVERY_MISSING, || {
        judge(&before, &before, &act(false), Outcome::Complete(&event));
    });
    // Merged anyway: every byte landed, and the folder still wasn't to be touched.
    let merged = with(
        without(scene(), &["/src/album", "/src/album/one.txt"]),
        &[(A, "/dest/album/one.txt", file(b"a001|one"))],
    );
    trips(SKIPPED_FOLDER_CHANGED, || {
        judge(&before, &merged, &act(true), Outcome::Complete(&event));
    });
    judge(&before, &merged, &act(false), Outcome::Complete(&event));
}
