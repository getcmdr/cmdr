//! F4 and an open rule's Edit app: the rule decides before the stored editor does, and a missing
//! app is its own refusal, never the stored editor's.

use super::super::super::EditorOpenOutcome;
use super::*;

#[test]
fn a_rules_edit_app_gets_the_file() {
    assert_eq!(
        edit_rule_app(RuleOpen::App("/Applications/editor.app".into())),
        Ok(Some("/Applications/editor.app".into()))
    );
}

#[test]
fn without_an_edit_rule_the_stored_choice_decides() {
    assert_eq!(edit_rule_app(RuleOpen::NoRule), Ok(None));
}

/// The frontend resets `behavior.textEditorApp` on `ChosenAppMissingOpenedDefaultInstead`. A rule's
/// missing app must never read as that: it's a refusal, with no report and no outcome at all.
#[test]
fn a_missing_edit_app_is_a_refusal_not_a_missing_chosen_editor() {
    let refusal = edit_rule_app(RuleOpen::Missing {
        extension: "md".into(),
        app_name: "editor".into(),
    })
    .expect_err("nothing opens");
    assert_eq!(
        serde_json::to_value(&refusal).expect("serializes"),
        serde_json::json!({ "type": "ruleAppMissing", "extension": "md", "appName": "editor" })
    );
}

/// The wire word the frontend tells "the rule's app opened it" from "the chosen one did" by.
#[test]
fn a_rules_open_has_its_own_outcome() {
    assert_eq!(
        serde_json::to_value(EditorOpenOutcome::OpenedInRuleApp).expect("serializes"),
        serde_json::json!("opened_in_rule_app")
    );
}
