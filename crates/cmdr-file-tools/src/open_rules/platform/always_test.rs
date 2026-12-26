//! The "Cmdr rule for .ext files" submenu as data: who gets one, its rows in order, which app is
//! checked, and the pick an item ID names. And the rule changes its picks make.

use std::path::PathBuf;

use super::super::rules::{app_for_extension, save_rule, set_for_extension};
use super::super::store::RuleStore;
use super::super::test_rules::roles;
use super::super::{OpenRule, RuleApp, RuleRole};
use super::always::{
    ALWAYS_CURRENT_ID, ALWAYS_ID_PREFIX, ALWAYS_OTHER_ID, ALWAYS_STOP_ID, AlwaysOpenOffer, AlwaysPick, AlwaysRow,
    ListedApp, offer_in, parse_pick, rows, shared_extension, shared_extension_of_rows,
};

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| PathBuf::from(format!("/music/{name}")))
        .collect()
}

/// Owned facts for a candidate; `listed` borrows them.
struct Candidate {
    bundle_id: String,
    name: String,
    app_path: PathBuf,
}

fn candidate(id: &str, _is_default: bool) -> Candidate {
    Candidate {
        bundle_id: format!("com.example.{id}"),
        name: id.to_string(),
        app_path: format!("/Applications/{id}.app").into(),
    }
}

fn listed(candidates: &[Candidate]) -> Vec<ListedApp<'_>> {
    candidates
        .iter()
        .map(|c| ListedApp {
            bundle_id: &c.bundle_id,
            name: &c.name,
            app_path: &c.app_path,
        })
        .collect()
}

fn rule_app(id: &str) -> RuleApp {
    RuleApp {
        bundle_id: Some(format!("com.example.{id}")),
        path: format!("/Applications/{id}.app").into(),
        display_name: id.to_string(),
    }
}

#[test]
fn one_shared_extension_gets_an_offer_whatever_its_case() {
    assert_eq!(
        shared_extension(&paths(&["a.flac", "b.FLAC", "c.Flac"])),
        Some("flac".into())
    );
}

#[test]
fn no_offer_for_mixed_missing_or_no_files() {
    assert_eq!(shared_extension(&paths(&["a.flac", "b.mp3"])), None);
    assert_eq!(shared_extension(&paths(&["a.flac", "README"])), None);
    assert_eq!(shared_extension(&paths(&["README"])), None);
    assert_eq!(shared_extension(&[]), None);
}

#[test]
fn the_rows_text_gives_the_same_answer() {
    let rows_text = |names: &[&str]| names.iter().map(|n| format!("/music/{n}")).collect::<Vec<_>>();
    assert_eq!(
        shared_extension_of_rows(&rows_text(&["a.flac", "b.FLAC"])),
        Some("flac".into())
    );
    assert_eq!(shared_extension_of_rows(&rows_text(&["a.flac", "b.mp3"])), None);
    assert_eq!(shared_extension_of_rows(&rows_text(&[".bashrc"])), None);
}

#[test]
fn without_a_rule_the_rows_are_the_apps_then_other() {
    let offer = AlwaysOpenOffer {
        extension: "flac".into(),
        current: None,
    };
    let candidates = [candidate("player", true), candidate("editor", false)];
    assert_eq!(
        rows(&offer, &listed(&candidates)),
        vec![
            AlwaysRow::App {
                bundle_id: "com.example.player",
                name: "player",
                checked: false
            },
            AlwaysRow::App {
                bundle_id: "com.example.editor",
                name: "editor",
                checked: false
            },
            AlwaysRow::Separator,
            AlwaysRow::Other,
        ]
    );
}

#[test]
fn the_rules_app_is_checked_and_a_stop_row_names_it() {
    let offer = AlwaysOpenOffer {
        extension: "flac".into(),
        current: Some(rule_app("editor")),
    };
    let candidates = [candidate("player", true), candidate("editor", false)];
    assert_eq!(
        rows(&offer, &listed(&candidates)),
        vec![
            AlwaysRow::App {
                bundle_id: "com.example.player",
                name: "player",
                checked: false
            },
            AlwaysRow::App {
                bundle_id: "com.example.editor",
                name: "editor",
                checked: true
            },
            AlwaysRow::Separator,
            AlwaysRow::Other,
            AlwaysRow::Separator,
            AlwaysRow::Stop,
        ]
    );
}

/// Regression: a rule for `.ini` naming Zed, which LaunchServices doesn't list as an `.ini` app,
/// showed no checked app at all, so the submenu didn't say which app the rule had.
#[test]
fn a_rule_app_outside_the_candidates_is_listed_first_and_checked() {
    let offer = AlwaysOpenOffer {
        extension: "ini".into(),
        current: Some(rule_app("zed")),
    };
    let candidates = [candidate("cursor", true), candidate("code", false)];
    let rows = rows(&offer, &listed(&candidates));
    assert_eq!(rows[0], AlwaysRow::Current { name: "zed" });
    assert!(
        rows.iter()
            .all(|row| !matches!(row, AlwaysRow::App { checked: true, .. }))
    );
    assert_eq!(rows.last(), Some(&AlwaysRow::Stop));
}

#[test]
fn a_listed_rule_app_gets_no_extra_row() {
    let offer = AlwaysOpenOffer {
        extension: "py".into(),
        current: Some(rule_app("zed")),
    };
    let candidates = [candidate("zed", false)];
    let rows = rows(&offer, &listed(&candidates));
    assert!(rows.iter().all(|row| !matches!(row, AlwaysRow::Current { .. })));
}

#[test]
fn an_unlisted_rule_app_with_no_candidates_still_shows() {
    let offer = AlwaysOpenOffer {
        extension: "prof".into(),
        current: Some(rule_app("zed")),
    };
    assert_eq!(
        rows(&offer, &[]),
        vec![
            AlwaysRow::Current { name: "zed" },
            AlwaysRow::Separator,
            AlwaysRow::Other,
            AlwaysRow::Separator,
            AlwaysRow::Stop
        ]
    );
}

#[test]
fn no_candidates_leaves_other_alone_without_a_leading_separator() {
    let offer = AlwaysOpenOffer {
        extension: "xyz".into(),
        current: None,
    };
    assert_eq!(rows(&offer, &[]), vec![AlwaysRow::Other]);
}

#[test]
fn a_bundle_id_matches_whatever_its_case() {
    let mut current = rule_app("player");
    current.bundle_id = Some("COM.EXAMPLE.PLAYER".into());
    let offer = AlwaysOpenOffer {
        extension: "flac".into(),
        current: Some(current),
    };
    let candidates = [candidate("player", true)];
    let rows = rows(&offer, &listed(&candidates));
    assert!(matches!(rows[0], AlwaysRow::App { checked: true, .. }));
}

#[test]
fn item_ids_name_their_pick() {
    assert_eq!(parse_pick(ALWAYS_OTHER_ID), Some(AlwaysPick::Other));
    assert_eq!(parse_pick(ALWAYS_STOP_ID), Some(AlwaysPick::Stop));
    assert_eq!(parse_pick(ALWAYS_CURRENT_ID), Some(AlwaysPick::Current));
    assert_eq!(
        parse_pick(&format!("{ALWAYS_ID_PREFIX}com.example.player")),
        Some(AlwaysPick::App("com.example.player"))
    );
    // The plain "Open with" family is not this one.
    assert_eq!(parse_pick("open-with:com.example.player"), None);
    assert_eq!(parse_pick("open-with-other"), None);
}

/// The checkmark and "Remove the rule" are about Open: a rule with only View and Edit apps shows
/// neither, or the person would "remove" an app that never opened the file.
#[test]
fn a_rule_without_an_open_app_checks_nothing_and_offers_no_stop() {
    let store = RuleStore::new();
    store
        .edit("a save", |list| {
            save_rule(list, None, roles(&["md"], "", "viewer", "editor"))
        })
        .expect("saves");
    let offer = offer_in(&store, &paths(&["a.md"])).expect("one extension");
    assert_eq!(offer.current, None);

    store
        .edit("a pick", |list| set_for_extension(list, "md", Some(rule_app("reader"))))
        .expect("sets");
    let offer = offer_in(&store, &paths(&["a.md"])).expect("one extension");
    assert_eq!(offer.current, Some(rule_app("reader")));
}

/// What a pick does to the list: an app pick saves the rule, a stop removes it.
#[test]
fn a_pick_saves_the_rule_and_a_stop_removes_it() {
    let mut rules: Vec<OpenRule> = Vec::new();
    set_for_extension(&mut rules, "flac", Some(rule_app("player"))).expect("saves");
    assert_eq!(
        app_for_extension(&rules, "flac", RuleRole::Open).map(|app| app.display_name.as_str()),
        Some("player")
    );

    set_for_extension(&mut rules, "flac", Some(rule_app("editor"))).expect("switches");
    assert_eq!(
        app_for_extension(&rules, "flac", RuleRole::Open).map(|app| app.display_name.as_str()),
        Some("editor")
    );
    assert_eq!(rules.len(), 1);

    set_for_extension(&mut rules, "flac", None).expect("stops");
    assert!(rules.is_empty());
}
