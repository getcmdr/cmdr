//! The two halves of an item nobody can tell about, on their own. Through the engine:
//! `carry_on_unsure_tests.rs`.

use super::*;
use crate::testing::app_path_buf;

fn kept() -> NotSure {
    let mut not_sure = NotSure::default();
    not_sure.keep();
    not_sure
}

fn item(place: &str) -> NotSureItem {
    NotSureItem {
        path: format!("/from{place}"),
        is_folder: false,
        place: place.to_owned(),
    }
}

fn listed(not_sure: &NotSure) -> Vec<String> {
    not_sure.items().into_iter().map(|item| item.path).collect()
}

/// An item is listed for its own place only, however many are on their way at once.
#[test]
fn an_item_is_listed_only_when_its_own_step_went_unanswered() {
    let not_sure = kept();
    let mine = UntilSure::of(&not_sure, || item("/a"));
    let other = UntilSure::of(&not_sure, || item("/b"));
    not_sure.may_have_landed(|| "/a".to_owned());
    assert!(not_sure.is_unsure_of("/a") && !not_sure.is_unsure_of("/b"));
    drop(other);
    assert!(listed(&not_sure).is_empty());
    drop(mine);
    assert_eq!(listed(&not_sure), ["/from/a"]);
    assert!(not_sure.is_unsure_of("/b"), "❗ the operation is over");
}

/// One that rode out a drop has landed, and its mark goes with it.
#[test]
fn an_item_that_landed_after_all_isnt_listed() {
    let not_sure = kept();
    let mine = UntilSure::of(&not_sure, || item("/a")).expect("kept");
    not_sure.may_have_landed(|| "/a".to_owned());
    mine.landed();
    drop(UntilSure::of(&not_sure, || item("/a")));
    assert!(listed(&not_sure).is_empty() && !not_sure.is_unsure_of("/a"));
}

#[test]
fn a_request_marks_its_place_unless_its_answered() {
    let not_sure = kept();
    let place = app_path_buf("/a");
    InTheAir::to(&not_sure, Some(&place)).answered();
    drop(InTheAir::to(&not_sure, None));
    assert!(!not_sure.is_unsure_of("/a"));
    drop(InTheAir::to(&not_sure, Some(&place)));
    assert!(not_sure.is_unsure_of("/a"));
}

/// An operation that stops at its first failure keeps nothing.
#[test]
fn without_the_switch_nothing_is_kept() {
    let not_sure = NotSure::default();
    assert!(UntilSure::of(&not_sure, || unreachable!("nobody asks")).is_none());
    not_sure.may_have_landed(|| unreachable!("nobody asks"));
    not_sure.list(item("/a"));
    assert!(listed(&not_sure).is_empty() && !not_sure.is_unsure_of("/a"));
}

/// ❗ Over a lost connection what still shows at the old name proves nothing. A drive that answers is
/// believed, and a refusal is an answer.
#[test]
fn a_failed_rename_is_unanswered_by_its_code_and_a_look() {
    let dir = cmdr_fs::testing::TestDir::new("not-sure-rename");
    let (there, gone, to) = (dir.join("there"), dir.join("gone"), dir.join("to"));
    std::fs::write(&there, "there").expect("write");
    let cells = [
        (OsErrorClass::TimedOut, true, true),
        (OsErrorClass::NotConnected, true, true),
        (OsErrorClass::Io, false, true),
        (OsErrorClass::AccessDenied, false, false),
        (OsErrorClass::NotFound, false, false),
        (OsErrorClass::NoSpace, false, false),
    ];
    for (class, if_there, if_gone) in cells {
        for (from, expected) in [(&there, if_there), (&gone, if_gone)] {
            let not_sure = kept();
            let error = std::io::Error::from_raw_os_error(class.host_code().expect("a code"));
            note_unanswered_rename(&not_sure, &error, from, &to);
            list_local(&not_sure, from, false);
            assert_eq!(!listed(&not_sure).is_empty(), expected, "{class:?}, {from:?}");
        }
    }
}
