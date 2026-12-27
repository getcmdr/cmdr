//! The list's file: apps survive a restart in their order, a refused or no-op edit writes
//! nothing, a damaged or other-version file is handed back to be set aside, and a hand-edited one
//! is tidied. That the app keeps the copy and tells the person is its
//! `tool_wiring/state_files_test.rs`'.

use super::list::{note_used, remove, set_letter};
use super::store::{FILENAME, SendToStore};
use super::{SendToEntry, SendToRefusal};
use crate::open_rules::RuleApp;
use crate::state_files::testing::{PLAIN_FILES, kept};
use cmdr_fs::testing::TestDir;

fn app(id: &str) -> RuleApp {
    RuleApp {
        bundle_id: Some(format!("com.example.{id}")),
        path: format!("/Applications/{id}.app").into(),
        display_name: id.to_string(),
    }
}

fn attached(dir: &TestDir) -> SendToStore {
    let store = SendToStore::new();
    store.attach_at(dir.join(FILENAME), PLAIN_FILES);
    store
}

fn names(list: &[SendToEntry]) -> Vec<&str> {
    list.iter().map(|entry| entry.app.display_name.as_str()).collect()
}

#[test]
fn apps_survive_a_restart_most_recent_first() {
    let dir = TestDir::new("send_to_restart");
    let writer = attached(&dir);
    for (now, id) in [(10, "editor"), (20, "terminal")] {
        writer
            .edit("a pick", |list| {
                note_used(list, app(id), now);
                Ok(())
            })
            .expect("notes");
    }
    assert_eq!(names(&attached(&dir).snapshot().1), vec!["terminal", "editor"]);
}

#[test]
fn the_file_carries_a_version() {
    let dir = TestDir::new("send_to_envelope");
    attached(&dir)
        .edit("a pick", |list| {
            note_used(list, app("editor"), 10);
            Ok(())
        })
        .expect("notes");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(FILENAME)).expect("written")).expect("JSON");
    assert_eq!(json["version"], 1);
    assert_eq!(json["apps"][0]["app"]["bundleId"], "com.example.editor");
    assert_eq!(json["apps"][0]["lastUsed"], 10);
}

#[test]
fn a_refused_or_unchanged_edit_writes_nothing() {
    let dir = TestDir::new("send_to_no_write");
    let store = attached(&dir);
    assert_eq!(
        store.edit("a remove", |list| remove(list, &app("editor"))),
        Err(SendToRefusal::NotListed)
    );
    let unchanged = store.edit("nothing", |_| Ok(())).expect("a no-op is fine");
    assert!(!unchanged.changed);
    assert!(!dir.join(FILENAME).exists(), "nothing was written");
}

#[test]
fn a_damaged_file_is_set_aside_and_the_list_starts_empty() {
    let dir = TestDir::new("send_to_damaged");
    std::fs::write(dir.join(FILENAME), b"{ not json").expect("write");
    let store = attached(&dir);
    assert!(store.snapshot().1.is_empty());
    assert_eq!(kept(&dir.join(FILENAME)).as_deref(), Some(b"{ not json".as_slice()));
}

/// A file from a newer Cmdr could mean something this one can't read, so it's kept, not
/// overwritten.
#[test]
fn another_version_is_set_aside() {
    let dir = TestDir::new("send_to_version");
    std::fs::write(dir.join(FILENAME), br#"{"version": 2, "apps": []}"#).expect("write");
    assert!(attached(&dir).snapshot().1.is_empty());
    assert!(kept(&dir.join(FILENAME)).is_some());
}

/// A hand edit that repeats an app reads tidied, not set aside: a value out of shape isn't a
/// recovery.
#[test]
fn a_hand_edited_file_is_tidied_on_read() {
    let dir = TestDir::new("send_to_tidy");
    let file = serde_json::json!({
        "version": 1,
        "apps": [
            { "app": app("editor"), "lastUsed": 5 },
            { "app": app("terminal"), "lastUsed": 9 },
            { "app": app("editor"), "lastUsed": 1 },
        ],
    });
    std::fs::write(dir.join(FILENAME), file.to_string()).expect("write");
    assert_eq!(names(&attached(&dir).snapshot().1), vec!["terminal", "editor"]);
    assert_eq!(kept(&dir.join(FILENAME)), None);
}

/// Every change gets the next revision, read together with the list; a no-op or a refusal
/// keeps it, so a window can tell a newer list from an older one.
#[test]
fn each_change_bumps_the_revision() {
    let store = SendToStore::new();
    assert_eq!(store.snapshot().0, 0);
    let noted = store
        .edit("a pick", |list| {
            note_used(list, app("editor"), 10);
            Ok(())
        })
        .expect("notes");
    assert_eq!(noted.revision, 1);
    let unchanged = store.edit("nothing", |_| Ok(())).expect("a no-op is fine");
    assert_eq!(unchanged.revision, 1);
    assert!(store.edit("a remove", |list| remove(list, &app("terminal"))).is_err());
    let (revision, apps) = store.snapshot();
    assert_eq!(revision, 1);
    assert_eq!(names(&apps), vec!["editor"]);
}

/// A file written before letters carries none, and loads as it is: nothing set aside, nothing lost.
#[test]
fn a_file_from_before_letters_loads_as_it_is() {
    let dir = TestDir::new("send_to_no_letters");
    let before = br#"{"version": 1, "apps": [
        {"app": {"bundleId": "com.example.editor", "path": "/Applications/editor.app", "displayName": "editor"}, "lastUsed": 9},
        {"app": {"bundleId": null, "path": "/Applications/tool.app", "displayName": "tool"}, "lastUsed": 5}
    ]}"#;
    std::fs::write(dir.join(FILENAME), before).expect("write");
    let apps = attached(&dir).snapshot().1;
    assert_eq!(names(&apps), vec!["editor", "tool"]);
    assert!(apps.iter().all(|entry| entry.letter.is_none()));
    assert_eq!(kept(&dir.join(FILENAME)), None);
    assert_eq!(std::fs::read(dir.join(FILENAME)).expect("still there"), before);
}

#[test]
fn letters_survive_a_restart_with_their_apps_past_the_five() {
    let dir = TestDir::new("send_to_letters");
    let store = attached(&dir);
    store
        .edit("a letter", |list| set_letter(list, app("kept"), Some("K")))
        .expect("a letter");
    for now in 1..=6 {
        store
            .edit("a pick", |list| {
                note_used(list, app(&format!("app{now}")), now);
                Ok(())
            })
            .expect("notes");
    }
    let apps = attached(&dir).snapshot().1;
    assert_eq!(names(&apps), vec!["app6", "app5", "app4", "app3", "app2", "kept"]);
    assert_eq!(apps[5].letter.as_deref(), Some("K"));
}
