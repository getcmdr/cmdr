//! Which suggested apps the pane's "Open with" menu lists.

use super::each_once;
use crate::file_system::open_rules::{OpenRuleAppChoice, RuleApp};

fn app(id: Option<&str>, name: &str) -> RuleApp {
    RuleApp {
        bundle_id: id.map(str::to_string),
        path: format!("/Applications/{name}.app").into(),
        display_name: name.to_string(),
    }
}

fn offered(app: RuleApp) -> OpenRuleAppChoice {
    OpenRuleAppChoice {
        app,
        icon: None,
        is_default: false,
    }
}

/// Two copies of an app are one row, matched like every app in the list (bundle id in any case,
/// else path), and the rest keep the OS's order.
#[test]
fn a_second_copy_of_an_app_isnt_listed() {
    let suggested = each_once(vec![
        offered(app(Some("com.example.viewer"), "Viewer")),
        offered(app(None, "Script")),
        offered(app(Some("com.example.Viewer"), "Viewer copy")),
        offered(app(Some("com.example.player"), "Player")),
        offered(app(None, "Script")),
    ]);
    let names: Vec<&str> = suggested
        .iter()
        .map(|choice| choice.app.display_name.as_str())
        .collect();
    assert_eq!(names, vec!["Viewer", "Script", "Player"]);
}
