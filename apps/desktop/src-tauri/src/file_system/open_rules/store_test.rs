//! The rules file: rules survive a restart, a no-op or refused edit writes nothing, a damaged
//! or newer-version file is handed back to be set aside, a version 1 file keeps every rule, and a
//! hand-edited file is tidied. That the app keeps the copy and tells the person is its
//! `tool_wiring/state_files_test.rs`'.

use super::rules::{save_rule, set_for_extension};
use super::store::{FILENAME, RuleStore};
use super::test_rules::{app, roles, rule};
use super::{OpenRuleRefusal, RuleRole};
use crate::file_system::state_files::testing::{PLAIN_FILES, kept};
use crate::test_support::TestDir;

fn attached(dir: &TestDir) -> RuleStore {
    let store = RuleStore::new();
    store.attach_at(dir.join(FILENAME), PLAIN_FILES);
    store
}

#[test]
fn rules_survive_a_restart_in_their_order() {
    let dir = TestDir::new("open_rules_restart");
    let writer = attached(&dir);
    writer
        .edit("a save", |rules| {
            save_rule(rules, None, rule(&["flac", "mp3"], "player"))
        })
        .expect("saves");
    writer
        .edit("a set", |rules| set_for_extension(rules, ".PDF", Some(app("reader"))))
        .expect("sets");

    writer
        .edit("a save", |rules| {
            save_rule(rules, None, roles(&["md"], "", "viewer", "editor"))
        })
        .expect("saves");

    let reader = attached(&dir);
    assert_eq!(
        reader.rules(),
        vec![
            rule(&["flac", "mp3"], "player"),
            rule(&["pdf"], "reader"),
            roles(&["md"], "", "viewer", "editor"),
        ]
    );
    assert_eq!(reader.app_for_extension("pdf", RuleRole::Open), Some(app("reader")));
    assert_eq!(reader.app_for_extension("pdf", RuleRole::Edit), None);
    assert_eq!(reader.app_for_extension("md", RuleRole::Edit), Some(app("editor")));
    assert_eq!(reader.app_for_extension("txt", RuleRole::Open), None);
}

#[test]
fn the_file_carries_a_version() {
    let dir = TestDir::new("open_rules_envelope");
    let store = attached(&dir);
    store
        .edit("a save", |rules| save_rule(rules, None, rule(&["flac"], "player")))
        .expect("saves");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(FILENAME)).expect("written")).expect("JSON");
    assert_eq!(json["version"], 2);
    assert_eq!(json["rules"][0]["extensions"][0], "flac");
    assert_eq!(json["rules"][0]["open"]["bundleId"], "com.example.player");
    assert!(json["rules"][0]["view"].is_null());
}

/// The file every Cmdr before the three roles wrote: each rule survives as an Open app, reading it
/// changes nothing on disk, and the next change writes version 2.
#[test]
fn a_version_1_file_keeps_every_rule() {
    let dir = TestDir::new("open_rules_v1");
    let file = br#"{
  "version": 1,
  "rules": [
    {
      "extensions": ["flac", "mp3"],
      "app": { "bundleId": "com.example.player", "path": "/Applications/player.app", "displayName": "player" }
    },
    {
      "extensions": ["pdf"],
      "app": { "bundleId": null, "path": "/Applications/reader.app", "displayName": "reader" }
    }
  ]
}"#;
    std::fs::write(dir.join(FILENAME), file).expect("write");
    let mut no_id = rule(&["pdf"], "reader");
    no_id.open.as_mut().expect("set").bundle_id = None;
    let all = vec![rule(&["flac", "mp3"], "player"), no_id];

    let store = attached(&dir);
    assert_eq!(store.rules(), all);
    assert_eq!(kept(&dir.join(FILENAME)), None, "an older file is no recovery");
    assert_eq!(
        std::fs::read(dir.join(FILENAME)).expect("still there"),
        file,
        "a read writes nothing"
    );

    store
        .edit("a save", |rules| {
            save_rule(rules, None, roles(&["md"], "", "", "editor"))
        })
        .expect("saves");
    let mut after = all;
    after.push(roles(&["md"], "", "", "editor"));
    assert_eq!(attached(&dir).rules(), after);
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(FILENAME)).expect("written")).expect("JSON");
    assert_eq!(json["version"], 2);
}

#[test]
fn a_refused_or_unchanged_edit_writes_nothing() {
    let dir = TestDir::new("open_rules_no_write");
    let store = attached(&dir);
    let refused = store.edit("a save", |rules| save_rule(rules, None, rule(&[], "player")));
    assert_eq!(refused, Err(OpenRuleRefusal::NoExtensions));
    let unchanged = store
        .edit("a stop", |rules| set_for_extension(rules, "flac", None))
        .expect("nothing to stop is fine");
    assert!(!unchanged.changed);
    assert!(!dir.join(FILENAME).exists(), "nothing was written");
}

#[test]
fn a_damaged_file_is_set_aside_and_the_list_starts_empty() {
    let dir = TestDir::new("open_rules_damaged");
    std::fs::write(dir.join(FILENAME), b"{ not json").expect("write");
    let store = attached(&dir);
    assert!(store.rules().is_empty());
    assert_eq!(kept(&dir.join(FILENAME)).as_deref(), Some(b"{ not json".as_slice()));

    store
        .edit("a save", |rules| save_rule(rules, None, rule(&["flac"], "player")))
        .expect("the fresh list saves");
    assert_eq!(attached(&dir).rules(), vec![rule(&["flac"], "player")]);
}

/// A write that stopped halfway, or one broken rule, in either version: the bytes are kept as they
/// were, so no rule is lost for good.
#[test]
fn a_half_written_file_of_either_version_is_kept_whole() {
    let whole_v1 = r#"{"version": 1, "rules": [{"extensions": ["flac"], "app": {"bundleId": null, "path": "/Applications/player.app", "displayName": "player"}}]}"#;
    let whole_v2 = r#"{"version": 2, "rules": [{"extensions": ["flac"], "open": null, "view": null, "edit": {"bundleId": null, "path": "/Applications/editor.app", "displayName": "editor"}}]}"#;
    let broken = [
        &whole_v1[..whole_v1.len() - 3],
        &whole_v2[..whole_v2.len() - 3],
        // Nothing past the version.
        r#"{"version": 1"#,
        // Version 2's shape under version 1's number.
        r#"{"version": 1, "rules": [{"extensions": ["flac"], "open": null}]}"#,
        r#"{"rules": []}"#,
        "",
    ];
    for file in broken {
        let dir = TestDir::new("open_rules_half_written");
        std::fs::write(dir.join(FILENAME), file).expect("write");
        assert!(attached(&dir).rules().is_empty(), "{file}");
        assert_eq!(kept(&dir.join(FILENAME)).as_deref(), Some(file.as_bytes()), "{file}");
    }
}

/// A file from a newer Cmdr could mean something this one can't read, so it's kept, not
/// overwritten.
#[test]
fn a_newer_version_is_set_aside() {
    let dir = TestDir::new("open_rules_version");
    std::fs::write(dir.join(FILENAME), br#"{"version": 3, "rules": []}"#).expect("write");
    assert!(attached(&dir).rules().is_empty());
    assert!(kept(&dir.join(FILENAME)).is_some());
}

/// A hand-edited file that breaks the invariant reads tidied, not set aside: a single bad value
/// isn't a recovery.
#[test]
fn a_hand_edited_file_is_tidied_on_read() {
    let dir = TestDir::new("open_rules_tidy");
    let file = serde_json::json!({
        "version": 2,
        "rules": [
            { "extensions": [".FLAC", "mp3", "bad ext"], "open": app("player") },
            { "extensions": ["mp3"], "open": app("other") },
            { "extensions": ["pdf"] },
            { "extensions": ["pdf"], "edit": app("reader") },
        ],
    });
    std::fs::write(dir.join(FILENAME), file.to_string()).expect("write");
    assert_eq!(
        attached(&dir).rules(),
        vec![rule(&["flac", "mp3"], "player"), roles(&["pdf"], "", "", "reader")]
    );
    assert_eq!(kept(&dir.join(FILENAME)), None);
}

#[test]
fn a_store_with_no_file_keeps_rules_in_memory() {
    let store = RuleStore::new();
    store
        .edit("a save", |rules| save_rule(rules, None, rule(&["flac"], "player")))
        .expect("saves");
    assert_eq!(store.rules(), vec![rule(&["flac"], "player")]);
}
