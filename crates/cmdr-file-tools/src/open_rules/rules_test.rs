//! The list rules: what an extension is, each change, and (by proptest) that no sequence of
//! changes ever puts an extension in two rules, or leaves a rule without extensions or apps.

use proptest::prelude::*;

use super::rules::{
    app_for_extension, extension_key, normalize_extension, remove_rule, same_app, save_rule, set_for_extension,
    tidy_loaded,
};
use super::test_rules::{app, roles, rule};
use super::{OpenRule, OpenRuleRefusal, RuleApp, RuleRole};

#[test]
fn an_extension_is_forgiven_its_dot_star_case_and_spaces() {
    for entry in ["flac", ".flac", "*.flac", "  FLAC ", ".Flac"] {
        assert_eq!(normalize_extension(entry).as_deref(), Some("flac"), "{entry:?}");
    }
}

/// A file's key is its last dot's tail, so `tar.gz` could never match; the rest aren't
/// extensions at all.
#[test]
fn what_isnt_a_plain_extension() {
    let too_long = "a".repeat(256);
    for entry in [
        "",
        " ",
        ".",
        "*.",
        "tar.gz",
        "a/b",
        "fl ac",
        "a\tb",
        "a\u{0}b",
        too_long.as_str(),
    ] {
        assert_eq!(normalize_extension(entry), None, "{entry:?}");
    }
    assert!(normalize_extension(&"a".repeat(255)).is_some());
}

/// ASCII-lowercased only, like `extension_cache_key`, so a rule's key and a file's agree.
#[test]
fn non_ascii_keeps_its_case_like_the_files_key() {
    assert_eq!(normalize_extension("ÄÖ").as_deref(), Some("ÄÖ"));
}

#[test]
fn a_save_appends_normalized_and_deduplicated() {
    let mut rules = vec![];
    save_rule(
        &mut rules,
        None,
        OpenRule {
            extensions: vec![".MP3".into(), "flac".into(), "mp3".into()],
            ..roles(&[], "player", "viewer", "editor")
        },
    )
    .expect("saves");
    assert_eq!(rules, vec![roles(&["mp3", "flac"], "player", "viewer", "editor")]);
}

/// Any one role is enough.
#[test]
fn a_rule_may_name_an_app_for_one_role_only() {
    for candidate in [
        roles(&["md"], "x", "", ""),
        roles(&["md"], "", "x", ""),
        roles(&["md"], "", "", "x"),
    ] {
        let mut rules = vec![];
        save_rule(&mut rules, None, candidate.clone()).expect("saves");
        assert_eq!(rules, vec![candidate]);
    }
}

#[test]
fn a_save_refuses_and_changes_nothing() {
    let mut rules = vec![rule(&["flac"], "player"), rule(&["pdf"], "reader")];
    let before = rules.clone();
    let cases = [
        (None, rule(&[], "x"), OpenRuleRefusal::NoExtensions),
        (
            None,
            rule(&["ok", "tar.gz"], "x"),
            OpenRuleRefusal::BadExtension {
                extension: "tar.gz".into(),
            },
        ),
        (
            None,
            rule(&["PDF"], "x"),
            OpenRuleRefusal::ExtensionTaken {
                extension: "pdf".into(),
                rule_index: 1,
            },
        ),
        (
            Some(0),
            rule(&["flac", "pdf"], "player"),
            OpenRuleRefusal::ExtensionTaken {
                extension: "pdf".into(),
                rule_index: 1,
            },
        ),
        (Some(2), rule(&["ogg"], "x"), OpenRuleRefusal::IndexOutOfRange),
        (None, roles(&["ogg"], "", "", ""), OpenRuleRefusal::NoApp),
        (Some(0), roles(&["flac"], "", "", ""), OpenRuleRefusal::NoApp),
    ];
    for (index, candidate, refusal) in cases {
        assert_eq!(save_rule(&mut rules, index, candidate), Err(refusal));
        assert_eq!(rules, before);
    }
}

#[test]
fn a_save_over_a_rule_may_keep_its_own_extensions() {
    let mut rules = vec![rule(&["flac"], "player"), rule(&["pdf"], "reader")];
    save_rule(&mut rules, Some(0), rule(&["flac", "ogg"], "other")).expect("replaces");
    assert_eq!(rules, vec![rule(&["flac", "ogg"], "other"), rule(&["pdf"], "reader")]);
}

#[test]
fn a_remove_drops_that_rule() {
    let mut rules = vec![rule(&["flac"], "player"), rule(&["pdf"], "reader")];
    assert_eq!(remove_rule(&mut rules, 2), Err(OpenRuleRefusal::IndexOutOfRange));
    remove_rule(&mut rules, 0).expect("removes");
    assert_eq!(rules, vec![rule(&["pdf"], "reader")]);
}

#[test]
fn always_open_with_moves_the_extension_into_that_apps_rule() {
    let mut rules = vec![rule(&["flac", "mp3"], "player"), rule(&["ogg"], "other")];
    set_for_extension(&mut rules, ".FLAC", Some(app("other"))).expect("sets");
    assert_eq!(rules, vec![rule(&["mp3"], "player"), rule(&["ogg", "flac"], "other")]);
}

#[test]
fn always_open_with_a_new_app_adds_a_rule_and_drops_one_left_empty() {
    let mut rules = vec![rule(&["flac"], "player"), rule(&["pdf"], "reader")];
    set_for_extension(&mut rules, "flac", Some(app("new"))).expect("sets");
    assert_eq!(rules, vec![rule(&["pdf"], "reader"), rule(&["flac"], "new")]);
}

/// The same app by bundle id takes the fresher path, so a moved bundle's rule follows it.
#[test]
fn always_open_with_the_same_app_refreshes_its_path() {
    let mut rules = vec![rule(&["flac"], "player")];
    let moved = RuleApp {
        bundle_id: Some("COM.EXAMPLE.PLAYER".into()),
        path: "/Applications/Moved/player.app".into(),
        display_name: "player".into(),
    };
    set_for_extension(&mut rules, "mp3", Some(moved.clone())).expect("sets");
    assert_eq!(
        rules,
        vec![OpenRule {
            open: Some(moved),
            ..rule(&["flac", "mp3"], "player")
        }]
    );
}

/// The menu changes Open alone: the extension's View and Edit apps go with it, and the rest of its
/// old rule stays as it was.
#[test]
fn always_open_with_takes_the_view_and_edit_apps_along() {
    let mut rules = vec![roles(&["md", "txt"], "reader", "viewer", "editor")];
    set_for_extension(&mut rules, "md", Some(app("other"))).expect("sets");
    assert_eq!(
        rules,
        vec![
            roles(&["txt"], "reader", "viewer", "editor"),
            roles(&["md"], "other", "viewer", "editor"),
        ]
    );
}

/// An extension of a View-only or Edit-only rule gets an Open app of its own, not the whole rule.
#[test]
fn always_open_with_on_a_rule_without_an_open_app() {
    let mut rules = vec![roles(&["md", "txt"], "", "", "editor")];
    set_for_extension(&mut rules, "md", Some(app("reader"))).expect("sets");
    assert_eq!(
        rules,
        vec![
            roles(&["txt"], "", "", "editor"),
            roles(&["md"], "reader", "", "editor")
        ]
    );
}

/// The same Open app isn't enough: joining would hand the extension another rule's View and Edit.
#[test]
fn always_open_with_joins_a_rule_only_when_all_three_apps_match() {
    let near_misses = [
        rule(&["a"], "player"),
        roles(&["b"], "player", "viewer", ""),
        roles(&["c"], "player", "other", "editor"),
        roles(&["d"], "", "viewer", "editor"),
    ];
    let mut rules = near_misses.to_vec();
    rules.push(roles(&["md"], "reader", "viewer", "editor"));
    let mut expected = near_misses.to_vec();
    expected.push(roles(&["md"], "player", "viewer", "editor"));
    set_for_extension(&mut rules, "md", Some(app("player"))).expect("sets");
    assert_eq!(rules, expected);

    // A full match takes it, whatever the bundle id's case.
    let mut upper = roles(&["e"], "player", "viewer", "editor");
    upper.edit.as_mut().expect("set").bundle_id = Some("COM.EXAMPLE.EDITOR".into());
    let mut rules = vec![upper.clone(), roles(&["md"], "reader", "viewer", "editor")];
    set_for_extension(&mut rules, "md", Some(app("player"))).expect("sets");
    upper.extensions.push("md".into());
    assert_eq!(rules, vec![upper]);
}

/// "Remove the rule" removes the Open app: the extension stays for what else it names.
#[test]
fn stop_keeps_the_extensions_view_and_edit_apps() {
    let mut rules = vec![roles(&["md", "txt"], "reader", "", "editor")];
    set_for_extension(&mut rules, "md", None).expect("stops");
    assert_eq!(
        rules,
        vec![
            roles(&["txt"], "reader", "", "editor"),
            roles(&["md"], "", "", "editor")
        ]
    );

    // The next one joins the rule that now has the same three.
    set_for_extension(&mut rules, "txt", None).expect("stops");
    assert_eq!(rules, vec![roles(&["md", "txt"], "", "", "editor")]);
}

/// Nothing to remove, so nothing moves: not the extension's place, not the file.
#[test]
fn stop_without_an_open_app_changes_nothing() {
    let mut rules = vec![roles(&["md", "txt"], "", "viewer", ""), rule(&["pdf"], "reader")];
    let before = rules.clone();
    set_for_extension(&mut rules, "md", None).expect("nothing to stop is fine");
    assert_eq!(rules, before);
}

#[test]
fn stop_always_opening_takes_the_extension_out() {
    let mut rules = vec![rule(&["flac", "mp3"], "player"), rule(&["pdf"], "reader")];
    set_for_extension(&mut rules, "mp3", None).expect("stops");
    set_for_extension(&mut rules, "pdf", None).expect("stops");
    set_for_extension(&mut rules, "ogg", None).expect("nothing to stop is fine");
    assert_eq!(rules, vec![rule(&["flac"], "player")]);
    assert_eq!(
        set_for_extension(&mut rules, "a b", None),
        Err(OpenRuleRefusal::BadExtension {
            extension: "a b".into()
        })
    );
}

#[test]
fn apps_are_the_same_by_bundle_id_else_by_path() {
    let no_id = |path: &str| RuleApp {
        bundle_id: None,
        path: path.into(),
        display_name: "x".into(),
    };
    assert!(same_app(&app("a"), &app("a")));
    assert!(!same_app(&app("a"), &app("b")));
    assert!(same_app(&no_id("/Applications/a.app"), &app("a")));
    assert!(!same_app(&no_id("/Applications/a.app"), &no_id("/Applications/b.app")));
}

/// The last dot's tail, lowercased, like `Path::extension` and `open_with::extension_cache_key`.
#[test]
fn a_files_key_is_its_last_dots_tail() {
    assert_eq!(extension_key("/test_data/Song.FLAC").as_deref(), Some("flac"));
    assert_eq!(extension_key("/test_data/archive.tar.gz").as_deref(), Some("gz"));
    assert_eq!(extension_key("song.mp3").as_deref(), Some("mp3"));
    for no_key in ["/test_data/Makefile", "/test_data/.bashrc", "/test_data.d/README", ""] {
        assert_eq!(extension_key(no_key), None, "{no_key:?}");
    }
}

#[test]
fn a_file_matches_by_its_extension_key_and_role() {
    let rules = vec![
        rule(&["flac", "mp3"], "player"),
        roles(&["md"], "", "viewer", ""),
        roles(&["txt"], "", "", "editor"),
    ];
    let app_for = |key: &str| {
        [RuleRole::Open, RuleRole::View, RuleRole::Edit]
            .map(|role| app_for_extension(&rules, key, role).map(|app| app.display_name.as_str()))
    };
    assert_eq!(app_for("mp3"), [Some("player"), None, None]);
    assert_eq!(app_for("md"), [None, Some("viewer"), None]);
    assert_eq!(app_for("txt"), [None, None, Some("editor")]);
    assert_eq!(app_for("ogg"), [None, None, None]);
}

#[test]
fn a_loaded_list_is_tidied_to_the_invariant() {
    let loaded = vec![
        rule(&["FLAC", "flac", "bad ext"], "player"),
        rule(&["flac"], "other"),
        rule(&["pdf"], "reader"),
    ];
    let (tidy, dropped) = tidy_loaded(loaded);
    assert_eq!(tidy, vec![rule(&["flac"], "player"), rule(&["pdf"], "reader")]);
    assert_eq!(
        dropped, 4,
        "the repeat, the bad entry, the taken one, and the emptied rule"
    );
}

/// A rule with no app goes before its extensions count, so they stay free for a later rule.
#[test]
fn a_loaded_rule_with_no_apps_goes() {
    let loaded = vec![roles(&["md"], "", "", ""), roles(&["md"], "", "", "editor")];
    assert_eq!(tidy_loaded(loaded), (vec![roles(&["md"], "", "", "editor")], 1));
}

#[derive(Debug, Clone)]
enum Op {
    Save(Option<u32>, Vec<String>, [Option<u8>; 3]),
    Remove(u32),
    Set(String, Option<u8>),
}

fn extension() -> impl Strategy<Value = String> {
    prop::sample::select(vec!["flac", ".FLAC", "mp3", "*.pdf", "txt", "ogg", "", "a b", "tar.gz"])
        .prop_map(str::to_string)
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (
            prop::option::of(0u32..4),
            prop::collection::vec(extension(), 0..4),
            prop::array::uniform3(prop::option::of(0u8..2))
        )
            .prop_map(|(i, e, apps)| Op::Save(i, e, apps)),
        (0u32..4).prop_map(Op::Remove),
        (extension(), prop::option::of(0u8..2)).prop_map(|(e, a)| Op::Set(e, a)),
    ]
}

proptest! {
    /// And the menu's change never touches another extension, or its own View and Edit apps.
    #[test]
    fn no_extension_is_ever_in_two_rules(ops in prop::collection::vec(op(), 0..40)) {
        let mut rules: Vec<OpenRule> = Vec::new();
        for op in ops {
            let before = rules.clone();
            let answer = match op {
                Op::Save(index, extensions, apps) => {
                    let [open, view, edit] = apps.map(|a| a.map(|a| app(&a.to_string())));
                    save_rule(&mut rules, index, OpenRule { extensions, open, view, edit })
                }
                Op::Remove(index) => remove_rule(&mut rules, index),
                Op::Set(extension, a) => {
                    let picked = a.map(|a| app(&a.to_string()));
                    let answer = set_for_extension(&mut rules, &extension, picked.clone());
                    if answer.is_ok() {
                        let set = normalize_extension(&extension).expect("a refused one errs");
                        for other in ["flac", "mp3", "pdf", "txt", "ogg"] {
                            for role in [RuleRole::Open, RuleRole::View, RuleRole::Edit] {
                                let was = if other == set && role == RuleRole::Open {
                                    picked.as_ref()
                                } else {
                                    app_for_extension(&before, other, role)
                                };
                                prop_assert_eq!(app_for_extension(&rules, other, role), was, "{} {:?}", other, role);
                            }
                        }
                    }
                    answer
                }
            };
            if answer.is_err() {
                prop_assert_eq!(&rules, &before, "a refusal changes nothing");
            }
            let mut seen = Vec::new();
            for rule in &rules {
                prop_assert!(!rule.extensions.is_empty(), "an empty rule: {:?}", rules);
                prop_assert!(!rule.has_no_app(), "a rule with no app: {:?}", rules);
                for extension in &rule.extensions {
                    let normalized = normalize_extension(extension);
                    prop_assert_eq!(normalized.as_deref(), Some(extension.as_str()));
                    prop_assert!(!seen.contains(extension), "{} in two rules: {:?}", extension, rules);
                    seen.push(extension.clone());
                }
            }
        }
    }
}
