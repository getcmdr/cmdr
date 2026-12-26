//! A list file that won't read goes through `state_recovery`: kept aside under its own name, the person
//! told once, and the list saving afresh after.

use super::*;
use crate::file_system::open_rules::RuleApp;
use crate::file_system::open_rules::rules::set_for_extension;
use crate::file_system::open_rules::store::{FILENAME as RULES_FILE, RuleStore};
use crate::file_system::send_to::list::note_used;
use crate::file_system::send_to::store::{FILENAME as SEND_TO_FILE, SendToStore};
use crate::state_recovery::testing;
use crate::test_support::TestDir;

fn app(id: &str) -> RuleApp {
    RuleApp {
        bundle_id: Some(format!("com.example.{id}")),
        path: format!("/Applications/{id}.app").into(),
        display_name: id.to_string(),
    }
}

/// The one recovery told, and the one copy kept, for the file at `path`.
fn assert_kept_and_told(path: &Path, notices: &testing::CaptureGuard, file: StateFile) {
    let kept = testing::kept_copies(path);
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read(&kept[0]).expect("kept"), b"{ not json");
    let recoveries = notices.recoveries();
    assert_eq!(recoveries.len(), 1);
    assert_eq!(recoveries[0].file, file);
}

#[test]
fn damaged_open_rules_are_kept_and_the_person_is_told() {
    let notices = testing::capture_recoveries();
    let dir = TestDir::new("state_files_open_rules");
    let path = dir.join(RULES_FILE);
    std::fs::write(&path, b"{ not json").expect("write");
    let attached = || {
        let store = RuleStore::new();
        store.attach_at(path.clone(), OPEN_RULES);
        store
    };
    let store = attached();
    assert!(store.rules().is_empty());
    assert_kept_and_told(&path, &notices, StateFile::OpenWithRules);

    store
        .edit("a set", |rules| set_for_extension(rules, "flac", Some(app("player"))))
        .expect("the fresh list saves");
    assert_eq!(attached().rules(), store.rules());
    assert_eq!(store.rules().len(), 1);
}

#[test]
fn damaged_send_to_apps_are_kept_and_the_person_is_told() {
    let notices = testing::capture_recoveries();
    let dir = TestDir::new("state_files_send_to");
    let path = dir.join(SEND_TO_FILE);
    std::fs::write(&path, b"{ not json").expect("write");
    let attached = || {
        let store = SendToStore::new();
        store.attach_at(path.clone(), SEND_TO);
        store
    };
    let store = attached();
    assert!(store.snapshot().1.is_empty());
    assert_kept_and_told(&path, &notices, StateFile::SendToApps);

    store
        .edit("a pick", |list| {
            note_used(list, app("editor"), 10);
            Ok(())
        })
        .expect("the fresh list saves");
    assert_eq!(attached().snapshot().1, store.snapshot().1);
    assert_eq!(store.snapshot().1.len(), 1);
}
