//! A hand-built crash per rule: the violation trips that rule's message, and the lawful twin beside
//! it passes.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::transfer::volume::safety_oracle::step::Transfer;
use crate::types::ConflictResolution;

const A: &str = "test_side_a";
const B: &str = "test_side_b";
const TEMP: &str = "/dest/one.txt.cmdr-tmp-00000000-0000-4000-8000-000000000001";
const ASIDE: &str = "/dest/one.txt.cmdr-temp-00000000-0000-4000-8000-000000000002";

type Entries<'a> = Vec<(&'a str, &'a str, Option<&'a [u8]>)>;

fn snapshot(entries: &Entries<'_>) -> Snapshot {
    let mut snapshot = Snapshot::new();
    snapshot.insert_volume(A);
    snapshot.insert_volume(B);
    for (volume, path, bytes) in entries {
        let node = bytes.map_or(Node::Dir, |bytes| Node::File {
            bytes: bytes.to_vec(),
            modified: None,
        });
        snapshot.insert(volume, path, node);
    }
    snapshot
}

/// `/src/one.txt` on A, and on B a `one.txt` and a `keep.txt` in `/dest`.
fn before() -> Entries<'static> {
    vec![
        (A, "/src", None),
        (A, "/src/one.txt", Some(b"a001|new")),
        (B, "/dest", None),
        (B, "/dest/keep.txt", Some(b"b002|keep")),
        (B, "/dest/one.txt", Some(b"b001|old")),
    ]
}

/// [`before`] without `gone`, and with `more`.
fn after<'a>(gone: &[(&str, &str)], more: &Entries<'a>) -> Entries<'a> {
    let mut entries: Entries<'a> = before();
    entries.retain(|(volume, path, _)| !gone.contains(&(volume, path)));
    entries.extend(more.iter().copied());
    entries
}

fn transfer(is_move: bool, policy: ConflictResolution) -> CrashedAct {
    CrashedAct::Step(StepAct::Transfer(Transfer {
        carries_on: false,
        is_move,
        source_volume: A.to_owned(),
        sources: vec!["/src/one.txt".to_owned()],
        dest_volume: B.to_owned(),
        dest_folder: "/dest".to_owned(),
        policy,
        answer: ConflictResolution::Skip,
        rewrites: None,
        skips_folder_merges: false,
    }))
}

fn told(kept_name: &str) -> KeptNotice {
    KeptNotice {
        volume: B.to_owned(),
        name: "one.txt".to_owned(),
        kept_name: kept_name.to_owned(),
    }
}

/// The rule's message, or `None` where the crash was safe.
fn verdict(after: &Entries<'_>, act: &CrashedAct, notices: &[KeptNotice], explained: &[&str]) -> Option<String> {
    let crash = Crash {
        before: &snapshot(&before()),
        after: &snapshot(after),
        act,
        undone: &BTreeSet::new(),
        notices,
        is_explained: &|_, path| explained.contains(&path),
        at: "a test's".to_owned(),
    };
    let panic = catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).err()?;
    let message = *panic.downcast::<String>().expect("a rule's message is text");
    Some(
        message
            .split(": ")
            .next()
            .expect("a message starts with its rule")
            .to_owned(),
    )
}

fn overwrite() -> CrashedAct {
    transfer(false, ConflictResolution::Overwrite)
}

#[test]
fn nothing_changed_and_everything_done_are_both_safe() {
    let replaced = after(&[(B, "/dest/one.txt")], &vec![(B, "/dest/one.txt", Some(b"a001|new"))]);
    assert_eq!(verdict(&before(), &overwrite(), &[], &[]), None);
    assert_eq!(verdict(&replaced, &overwrite(), &[], &[]), None);
}

#[test]
fn an_original_that_is_nowhere_is_lost() {
    let gone = after(&[(B, "/dest/one.txt")], &vec![]);
    assert_eq!(
        verdict(&gone, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_LOST_ORIGINAL)
    );
    // Replaced, but the person never let it be.
    let replaced = after(&[(B, "/dest/one.txt")], &vec![(B, "/dest/one.txt", Some(b"a001|new"))]);
    let skip = transfer(false, ConflictResolution::Skip);
    assert_eq!(
        verdict(&replaced, &skip, &[], &[]).as_deref(),
        Some(CRASH_LOST_ORIGINAL)
    );
    // A bystander, whatever was asked for.
    let gone = after(&[(B, "/dest/keep.txt")], &vec![]);
    assert_eq!(
        verdict(&gone, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_LOST_ORIGINAL)
    );
    // A folder too.
    let mut gone = after(&[(A, "/src"), (A, "/src/one.txt")], &vec![]);
    gone.push((A, "/one.txt", Some(b"a001|new")));
    assert!(verdict(&gone, &overwrite(), &[], &[]).is_some());
}

/// A rollback takes the new file away, and brings back no file it had replaced.
#[test]
fn a_replaced_file_stays_gone_once_the_new_one_is_rolled_back() {
    let gone = after(&[(B, "/dest/one.txt")], &vec![]);
    let leaves = |left: &Entries<'_>, act: &CrashedAct, undone: &[(&str, &str)]| {
        let undone = undone.iter();
        let crash = Crash {
            before: &snapshot(&before()),
            after: &snapshot(left),
            act,
            undone: &undone
                .map(|(volume, path)| ((*volume).to_owned(), (*path).to_owned()))
                .collect(),
            notices: &[],
            is_explained: &|_, _| false,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    let is_safe = |act: &CrashedAct, undone: &[(&str, &str)]| leaves(&gone, act, undone);
    assert!(is_safe(&overwrite(), &[(B, "/dest/one.txt")]));
    assert!(!is_safe(&overwrite(), &[(B, "/dest/keep.txt")]));
    // Not gone at all, and nobody was told where it is.
    for at in [ASIDE, "/dest/one (recovered).txt"] {
        let kept = after(&[(B, "/dest/one.txt")], &vec![(B, at, Some(b"b001|old"))]);
        assert!(!leaves(&kept, &overwrite(), &[(B, "/dest/one.txt")]), "{at}");
    }
    // Nobody let this one be replaced.
    assert!(!is_safe(
        &transfer(false, ConflictResolution::Skip),
        &[(B, "/dest/one.txt")]
    ));
}

/// Another file of the same transfer at the name is no replacement.
#[test]
fn a_replaced_file_goes_only_for_the_one_that_was_to_take_its_name() {
    let CrashedAct::Step(StepAct::Transfer(copy)) = overwrite() else {
        unreachable!("a transfer")
    };
    let act = CrashedAct::Step(StepAct::Transfer(Transfer {
        sources: vec!["/src/one.txt".to_owned(), "/src/two.txt".to_owned()],
        ..copy
    }));
    let is_safe = |bytes: &'static [u8]| {
        let mut held = before();
        held.push((A, "/src/two.txt", Some(b"a002|new")));
        let mut left = held.clone();
        left.retain(|(volume, path, _)| (*volume, *path) != (B, "/dest/one.txt"));
        left.push((B, "/dest/one.txt", Some(bytes)));
        let crash = Crash {
            before: &snapshot(&held),
            after: &snapshot(&left),
            act: &act,
            undone: &BTreeSet::new(),
            notices: &[],
            is_explained: &|_, _| false,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    assert!(is_safe(b"a001|new"));
    assert!(!is_safe(b"a002|new"));
}

#[test]
fn a_deleted_item_may_go_and_its_neighbor_may_not() {
    let delete = CrashedAct::Step(StepAct::Delete {
        volume: B.to_owned(),
        targets: vec!["/dest/one.txt".to_owned()],
    });
    let gone = after(&[(B, "/dest/one.txt")], &vec![]);
    assert_eq!(verdict(&gone, &delete, &[], &[]), None);
    let gone = after(&[(B, "/dest/keep.txt")], &vec![]);
    assert_eq!(verdict(&gone, &delete, &[], &[]).as_deref(), Some(CRASH_LOST_ORIGINAL));
}

#[test]
fn a_moved_file_may_leave_only_for_the_place_it_was_sent_to() {
    let moved = transfer(true, ConflictResolution::Overwrite);
    let landed = after(
        &[(A, "/src/one.txt"), (B, "/dest/one.txt")],
        &vec![(B, "/dest/one.txt", Some(b"a001|new"))],
    );
    assert_eq!(verdict(&landed, &moved, &[], &[]), None);
    let elsewhere = after(&[(A, "/src/one.txt")], &vec![(B, "/one.txt", Some(b"a001|new"))]);
    assert_eq!(verdict(&elsewhere, &moved, &[], &[]).as_deref(), Some(CRASH_UNREPORTED));
    // A copy never takes its source along.
    assert_eq!(
        verdict(&landed, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_UNREPORTED)
    );
}

#[test]
fn an_original_under_another_name_needs_a_notice_that_says_which() {
    let kept = vec![
        (B, "/dest/one (recovered).txt", Some(b"b001|old".as_slice())),
        (B, "/dest/one.txt", Some(b"a001|new")),
    ];
    let skip = transfer(false, ConflictResolution::Skip);
    let kept = after(&[(B, "/dest/one.txt")], &kept);
    assert_eq!(verdict(&kept, &skip, &[told("one (recovered).txt")], &[]), None);
    assert_eq!(verdict(&kept, &skip, &[], &[]).as_deref(), Some(CRASH_UNREPORTED));
    let another = [told("one (recovered) (1).txt")];
    assert_eq!(verdict(&kept, &skip, &another, &[]).as_deref(), Some(CRASH_UNREPORTED));
    let elsewhere = KeptNotice {
        volume: A.to_owned(),
        ..told("one (recovered).txt")
    };
    assert_eq!(
        verdict(&kept, &skip, &[elsewhere], &[]).as_deref(),
        Some(CRASH_UNREPORTED)
    );
}

/// ❗ Only a rescue's own name for the item counts: a notice that gives a scratch name, or any other,
/// leaves the person as lost as none.
#[test]
fn an_original_is_kept_only_under_its_own_recovered_name() {
    let skip = transfer(false, ConflictResolution::Skip);
    let is_safe = |kept_name: &str| {
        let path = format!("/dest/{kept_name}");
        let kept = after(
            &[(B, "/dest/one.txt")],
            &vec![(B, path.as_str(), Some(b"b001|old".as_slice()))],
        );
        verdict(&kept, &skip, &[told(kept_name)], &[path.as_str()]).is_none()
    };
    for name in [
        "one (recovered).txt",
        "one (recovered) (1).txt",
        "one (recovered) (8).txt",
    ] {
        assert!(is_safe(name), "{name}");
    }
    let scratch = [ASIDE, TEMP].map(|path| path.rsplit('/').next().expect("a name"));
    let others = [
        "two.txt",
        "one (1).txt",
        "two (recovered).txt",
        "one (unfinished).txt",
        "one (recovered)",
        "one.txt (recovered)",
        "one (recovered) copy.txt",
        "my one (recovered).txt",
        "one (recovered) (0).txt",
    ];
    for name in scratch.into_iter().chain(others) {
        assert!(!is_safe(name), "{name}");
    }
}

/// ❗ An explained scratch name excuses the name, ❌ never an original that's only there.
#[test]
fn an_original_under_a_scratch_name_is_never_fine() {
    let aside = after(&[(B, "/dest/one.txt")], &vec![(B, ASIDE, Some(b"b001|old"))]);
    assert_eq!(
        verdict(&aside, &overwrite(), &[], &[ASIDE]).as_deref(),
        Some(CRASH_UNREPORTED)
    );
}

#[test]
fn part_of_a_file_may_wear_a_scratch_name_alone() {
    let real = after(&[], &vec![(B, "/dest/two.txt", Some(b"a001|n"))]);
    assert_eq!(
        verdict(&real, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_LEFT_PARTIAL)
    );
    let replaced = after(&[(B, "/dest/one.txt")], &vec![(B, "/dest/one.txt", Some(b"a001|n"))]);
    assert_eq!(
        verdict(&replaced, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_LOST_ORIGINAL)
    );
    let temp = after(&[], &vec![(B, TEMP, Some(b"a001|n"))]);
    assert_eq!(verdict(&temp, &overwrite(), &[], &[TEMP]), None);
}

#[test]
fn a_scratch_name_needs_its_reason() {
    let temp = after(&[], &vec![(B, TEMP, Some(b"a001|new"))]);
    assert_eq!(
        verdict(&temp, &overwrite(), &[], &[]).as_deref(),
        Some(CRASH_LEFT_SCRATCH)
    );
    assert_eq!(verdict(&temp, &overwrite(), &[], &[TEMP]), None);
}

#[test]
fn a_save_replaces_its_own_file_with_its_own_bytes() {
    let save = CrashedAct::Save {
        volume: B.to_owned(),
        path: "/dest/one.txt".to_owned(),
        bytes: b"edited".to_vec(),
        rewrites: None,
    };
    let saved = |bytes| after(&[(B, "/dest/one.txt")], &vec![(B, "/dest/one.txt", Some(bytes))]);
    assert_eq!(verdict(&saved(b"edited"), &save, &[], &[]), None);
    assert_eq!(
        verdict(&saved(b"edit"), &save, &[], &[]).as_deref(),
        Some(CRASH_LOST_ORIGINAL)
    );
}

/// A folder inside a zip that a file replaced may go with all that was in it, once the zip with the
/// file is there whole, ❌ and not before.
#[test]
fn what_a_replaced_folder_in_a_zip_held_goes_with_it() {
    let entries = |more: &[(&'static str, Option<&'static [u8]>)]| {
        let mut entries: Entries<'static> = vec![
            (A, "/a", Some(b"a002|file")),
            (B, "/box.zip", Some(b"PK")),
            (B, "/box.zip!", None),
        ];
        entries.extend(more.iter().map(|(path, bytes)| (B, *path, *bytes)));
        snapshot(&entries)
    };
    let CrashedAct::Step(StepAct::Transfer(into_zip)) = transfer(false, ConflictResolution::Stop) else {
        unreachable!("a transfer")
    };
    let act = CrashedAct::Step(StepAct::Transfer(Transfer {
        sources: vec!["/a".to_owned()],
        dest_folder: "/box.zip!".to_owned(),
        answer: ConflictResolution::Overwrite,
        rewrites: Some("/box.zip".to_owned()),
        ..into_zip
    }));
    let before = entries(&[("/box.zip!/a", None), ("/box.zip!/a/notes.txt", Some(b"z008|old"))]);
    let is_safe = |after: &Snapshot| {
        let crash = Crash {
            before: &before,
            after,
            act: &act,
            undone: &BTreeSet::new(),
            notices: &[],
            is_explained: &|_, _| false,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    assert!(is_safe(&before));
    assert!(is_safe(&entries(&[("/box.zip!/a", Some(b"a002|file"))])));
    assert!(!is_safe(&entries(&[])));
    assert!(!is_safe(&entries(&[("/box.zip!/a", None)])));
}

/// A folder that took a file's place is whole with a name in another Unicode form, as a server or a
/// zip may spell it, ❌ and not with one missing.
#[test]
fn a_folder_in_a_files_place_is_whole_in_either_unicode_form() {
    let held: Entries<'_> = vec![
        (A, "/a", None),
        (A, "/a/cafe\u{301}.txt", Some(b"a001|new")),
        (B, "/dest", None),
        (B, "/dest/a", Some(b"b001|old")),
    ];
    let CrashedAct::Step(StepAct::Transfer(copy)) = transfer(false, ConflictResolution::Stop) else {
        unreachable!("a transfer")
    };
    let act = CrashedAct::Step(StepAct::Transfer(Transfer {
        sources: vec!["/a".to_owned()],
        answer: ConflictResolution::Overwrite,
        ..copy
    }));
    let is_safe = |inside: Option<(&'static str, &'static [u8])>| {
        let mut left = held.clone();
        left.pop();
        left.push((B, "/dest/a", None));
        left.extend(inside.map(|(path, bytes)| (B, path, Some(bytes))));
        let crash = Crash {
            before: &snapshot(&held),
            after: &snapshot(&left),
            act: &act,
            undone: &BTreeSet::new(),
            notices: &[],
            is_explained: &|_, _| false,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    assert!(is_safe(Some(("/dest/a/cafe\u{301}.txt", b"a001|new"))));
    assert!(is_safe(Some(("/dest/a/caf\u{e9}.txt", b"a001|new"))));
    assert!(!is_safe(None));
    assert!(!is_safe(Some(("/dest/a/cafe.txt", b"a001|new"))));
}

/// A scratch file somebody can see goes along with its folder, and it's no leftover where it lands.
#[test]
fn a_scratch_file_carried_with_its_folder_is_no_leftover() {
    const OLD: &str = "/src/one.txt.cmdr-tmp-00000000-0000-4000-8000-000000000009";
    const LANDED: &str = "/dest/src/one.txt.cmdr-tmp-00000000-0000-4000-8000-000000000009";
    let mut held = before();
    held.push((A, OLD, Some(b"a009|old leftover")));
    let CrashedAct::Step(StepAct::Transfer(copy)) = overwrite() else {
        unreachable!("a transfer")
    };
    let act = CrashedAct::Step(StepAct::Transfer(Transfer {
        sources: vec!["/src".to_owned()],
        ..copy
    }));
    let is_safe = |bytes: &'static [u8]| {
        let mut left = held.clone();
        left.extend([(B, "/dest/src", None), (B, LANDED, Some(bytes))]);
        let crash = Crash {
            before: &snapshot(&held),
            after: &snapshot(&left),
            act: &act,
            undone: &BTreeSet::new(),
            notices: &[],
            is_explained: &|_, _| false,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    assert!(is_safe(b"a009|old leftover"));
    assert!(!is_safe(b"a009|old"));
}

/// So does a scratch folder, whatever the crash left out of it, and ❌ nothing else hides in it.
#[test]
fn a_scratch_folder_carried_with_its_folder_is_no_leftover() {
    const OLD: &str = "/src/a.cmdr-temp-00000000-0000-4000-8000-000000000009";
    const LANDED: &str = "/dest/src/a.cmdr-temp-00000000-0000-4000-8000-000000000009";
    let (old_file, landed_file) = (format!("{OLD}/x.txt"), format!("{LANDED}/x.txt"));
    let landed_temp = format!("{LANDED}/x.txt.cmdr-tmp-00000000-0000-4000-8000-000000000010");
    let mut held = before();
    held.extend([(A, OLD, None), (A, old_file.as_str(), Some(b"a009|old".as_slice()))]);
    let CrashedAct::Step(StepAct::Transfer(copy)) = overwrite() else {
        unreachable!("a transfer")
    };
    let act = CrashedAct::Step(StepAct::Transfer(Transfer {
        sources: vec!["/src".to_owned()],
        ..copy
    }));
    let is_safe = |inside: Option<(&str, &'static [u8])>, explained: bool| {
        let mut left = held.clone();
        left.extend([(B, "/dest/src", None), (B, LANDED, None)]);
        left.extend(inside.map(|(path, bytes)| (B, path, Some(bytes))));
        let crash = Crash {
            before: &snapshot(&held),
            after: &snapshot(&left),
            act: &act,
            undone: &BTreeSet::new(),
            notices: &[],
            is_explained: &|_, path| explained && path == landed_temp,
            at: "a test's".to_owned(),
        };
        catch_unwind(AssertUnwindSafe(|| assert_crash_was_safe(&crash))).is_ok()
    };
    assert!(is_safe(None, false));
    assert!(is_safe(Some((&landed_file, b"a009|old")), false));
    assert!(is_safe(Some((&landed_temp, b"a009|")), true));
    assert!(!is_safe(Some((&landed_temp, b"a009|")), false));
    assert!(!is_safe(Some((&landed_file, b"a009|")), false));
}
