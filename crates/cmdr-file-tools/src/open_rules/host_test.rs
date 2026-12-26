//! What the app asks of the rules, per role: a rule without an app for the role is no rule there,
//! and Settings' views have a place exactly where the rule has an app.

use std::path::PathBuf;

use super::host::{open_app_name_in, rule_open_in, views_by};
use super::rules::save_rule;
use super::store::RuleStore;
use super::test_rules::{roles, rule};
use super::{OpenRule, RuleApp, RuleAppPlace, RuleOpen, RuleRole};

fn store(rules: Vec<OpenRule>) -> RuleStore {
    let store = RuleStore::new();
    for rule in rules {
        store.edit("a save", |list| save_rule(list, None, rule)).expect("saves");
    }
    store
}

/// Every app but "gone" is where it was picked.
fn find(app: &RuleApp) -> Option<PathBuf> {
    (app.display_name != "gone").then(|| app.path.clone())
}

fn at(id: &str) -> RuleOpen {
    RuleOpen::App(format!("/Applications/{id}.app").into())
}

/// Enter, double-click, "Opening in …", and MCP's `open_under_cursor` all ask for Open: a rule meant
/// only for F4 or ⌥F3 must leave them their default app, found or gone.
#[test]
fn a_view_only_or_edit_only_rule_is_no_rule_for_open() {
    let store = store(vec![
        roles(&["md"], "", "viewer", ""),
        roles(&["txt"], "", "", "editor"),
        roles(&["log"], "", "gone", "gone"),
    ]);
    for file in ["/test_data/a.md", "/test_data/a.TXT", "/test_data/a.log"] {
        assert_eq!(
            rule_open_in(&store, file, RuleRole::Open, find),
            RuleOpen::NoRule,
            "{file}"
        );
    }
}

#[test]
fn each_role_finds_its_own_app() {
    let store = store(vec![
        roles(&["md"], "reader", "viewer", "editor"),
        rule(&["pdf"], "reader"),
    ]);
    let ask = |file: &str, role| rule_open_in(&store, file, role, find);
    assert_eq!(ask("/test_data/a.md", RuleRole::Open), at("reader"));
    assert_eq!(ask("/test_data/a.md", RuleRole::View), at("viewer"));
    assert_eq!(ask("/test_data/a.md", RuleRole::Edit), at("editor"));
    assert_eq!(ask("/test_data/a.pdf", RuleRole::View), RuleOpen::NoRule);
    assert_eq!(ask("/test_data/a.pdf", RuleRole::Edit), RuleOpen::NoRule);
    assert_eq!(ask("/test_data/README", RuleRole::Open), RuleOpen::NoRule);
}

/// Every role names its own missing app, and one that's gone leaves the others working.
#[test]
fn a_missing_app_is_missing_for_its_role_only() {
    let store = store(vec![roles(&["md"], "reader", "gone", "editor")]);
    assert_eq!(
        rule_open_in(&store, "/test_data/a.md", RuleRole::Open, find),
        at("reader")
    );
    assert_eq!(
        rule_open_in(&store, "/test_data/a.md", RuleRole::Edit, find),
        at("editor")
    );
    assert_eq!(
        rule_open_in(&store, "/test_data/a.md", RuleRole::View, find),
        RuleOpen::Missing {
            extension: "md".into(),
            app_name: "gone".into()
        }
    );
}

/// The archive right-click's "Open in {app}".
#[test]
fn the_context_menus_app_name_is_the_open_app() {
    let store = store(vec![
        roles(&["cbz"], "comics", "viewer", "editor"),
        roles(&["zip"], "", "viewer", "editor"),
    ]);
    assert_eq!(open_app_name_in(&store, "issue.cbz").as_deref(), Some("comics"));
    assert_eq!(open_app_name_in(&store, "bundle.zip"), None);
}

#[test]
fn a_view_has_a_place_exactly_where_the_rule_has_an_app() {
    let views = views_by(
        vec![roles(&["md"], "", "viewer", "gone"), rule(&["pdf"], "reader")],
        |app| RuleAppPlace {
            resolved_path: find(app),
            icon: None,
        },
    );
    let place = |id: &str| {
        Some(RuleAppPlace {
            resolved_path: Some(format!("/Applications/{id}.app").into()),
            icon: None,
        })
    };
    let gone = Some(RuleAppPlace {
        resolved_path: None,
        icon: None,
    });
    assert_eq!(
        (&views[0].open, &views[0].view, &views[0].edit),
        (&None, &place("viewer"), &gone)
    );
    assert_eq!(
        (&views[1].open, &views[1].view, &views[1].edit),
        (&place("reader"), &None, &None)
    );
}
