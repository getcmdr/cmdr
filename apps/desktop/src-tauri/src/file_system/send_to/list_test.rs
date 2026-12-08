//! The list rules: most recently used first, an app once, five at most.

use std::path::PathBuf;

use super::list::{MAX_APPS, note_used, remove, tidy_loaded};
use super::{SendToEntry, SendToRefusal};
use crate::file_system::open_rules::RuleApp;

fn app(id: &str) -> RuleApp {
    RuleApp {
        bundle_id: Some(format!("com.example.{id}")),
        path: format!("/Applications/{id}.app").into(),
        display_name: id.to_string(),
    }
}

fn entry(id: &str, last_used: u64) -> SendToEntry {
    SendToEntry {
        app: app(id),
        last_used,
    }
}

fn names(list: &[SendToEntry]) -> Vec<&str> {
    list.iter().map(|entry| entry.app.display_name.as_str()).collect()
}

#[test]
fn a_used_app_goes_first() {
    let mut list = Vec::new();
    note_used(&mut list, app("editor"), 10);
    note_used(&mut list, app("terminal"), 20);
    assert_eq!(names(&list), vec!["terminal", "editor"]);
    assert_eq!(list[0].last_used, 20);
}

/// The same app by bundle id, whatever its case, moves up rather than showing twice, and takes
/// the fresher path (an update moved it).
#[test]
fn an_app_used_again_moves_up_with_its_fresher_path() {
    let mut list = vec![entry("terminal", 20), entry("editor", 10)];
    let moved = RuleApp {
        bundle_id: Some("COM.EXAMPLE.EDITOR".to_string()),
        path: PathBuf::from("/Users/test_user_1/Applications/editor.app"),
        display_name: "editor".to_string(),
    };
    note_used(&mut list, moved.clone(), 30);
    assert_eq!(names(&list), vec!["editor", "terminal"]);
    assert_eq!(list[0].app, moved);
    assert_eq!(list[0].last_used, 30);
}

/// A bundle with no id is the same app only at the same path.
#[test]
fn apps_without_a_bundle_id_are_told_apart_by_path() {
    let bare = |bundle: &str| RuleApp {
        bundle_id: None,
        path: PathBuf::from(bundle),
        display_name: "Tool".to_string(),
    };
    let mut list = Vec::new();
    note_used(&mut list, bare("/Applications/Tool.app"), 1);
    note_used(&mut list, bare("/Users/test_user_1/Tool.app"), 2);
    note_used(&mut list, bare("/Applications/Tool.app"), 3);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].app.path, PathBuf::from("/Applications/Tool.app"));
}

#[test]
fn the_least_recently_used_falls_off_past_five() {
    let mut list = Vec::new();
    for (index, id) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
        note_used(&mut list, app(id), index as u64);
    }
    assert_eq!(list.len(), MAX_APPS);
    assert_eq!(names(&list), vec!["f", "e", "d", "c", "b"]);
}

#[test]
fn remove_takes_the_app_it_names() {
    let mut list = vec![entry("a", 3), entry("b", 2), entry("c", 1)];
    remove(&mut list, &app("b")).expect("listed");
    assert_eq!(names(&list), vec!["a", "c"]);
}

/// A double-click on Remove sends the same app twice: the second finds it gone and changes
/// nothing, where removing by index took the next app too.
#[test]
fn removing_an_app_twice_removes_only_that_app() {
    let mut list = vec![entry("a", 3), entry("b", 2), entry("c", 1)];
    remove(&mut list, &app("a")).expect("listed");
    assert_eq!(remove(&mut list, &app("a")), Err(SendToRefusal::NotListed));
    assert_eq!(names(&list), vec!["b", "c"]);
}

/// Settings named the app by what it read; a menu pick moved it since. The same app goes,
/// wherever it is now, matched like any other (bundle id, in any case).
#[test]
fn remove_finds_the_app_wherever_a_pick_moved_it() {
    let mut list = vec![entry("a", 3), entry("b", 2)];
    note_used(&mut list, app("b"), 4);
    let mut named = app("b");
    named.bundle_id = Some("COM.EXAMPLE.B".to_string());
    remove(&mut list, &named).expect("listed");
    assert_eq!(names(&list), vec!["a"]);
}

/// Two picks noted out of order (the second's write landing first) still end newest first.
#[test]
fn an_older_pick_noted_late_doesnt_go_above_a_newer_one() {
    let mut list = Vec::new();
    note_used(&mut list, app("b"), 20);
    note_used(&mut list, app("a"), 10);
    assert_eq!(names(&list), vec!["b", "a"]);
}

/// A hand-edited file: out of order, an app twice, too many. Tidied to the newest five, each app
/// once at its most recent use.
#[test]
fn a_loaded_list_is_put_back_in_shape() {
    let loaded = vec![
        entry("a", 1),
        entry("b", 7),
        entry("c", 3),
        entry("b", 2),
        entry("d", 4),
        entry("e", 5),
        entry("f", 6),
    ];
    let (tidy, dropped) = tidy_loaded(loaded);
    assert_eq!(names(&tidy), vec!["b", "f", "e", "d", "c"]);
    assert_eq!(tidy[0].last_used, 7);
    assert_eq!(dropped, 2);

    let (clean, dropped) = tidy_loaded(vec![entry("a", 2), entry("b", 1)]);
    assert_eq!(names(&clean), vec!["a", "b"]);
    assert_eq!(dropped, 0);
}
