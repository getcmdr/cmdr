//! Which suggested apps the pane's "Open with" menu lists beside the remembered ones.

use super::not_remembered;
use crate::file_system::open_rules::{OpenRuleAppChoice, RuleApp};
use crate::file_system::send_to::{SendToAppStatus, SendToList, SendToView};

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

/// No app shows twice: a remembered one leaves the suggestions, matched like every app in the
/// list (bundle id in any case, else path), a second copy of an app isn't listed, and the rest keep the OS's order.
#[test]
fn a_remembered_app_isnt_suggested_again() {
    let remembered = SendToList {
        revision: 1,
        seq: 1,
        apps: vec![
            SendToView {
                app: app(Some("com.example.Editor"), "Editor"),
                status: SendToAppStatus::NotFound,
                icon: None,
                letter: Some("E".to_string()),
            },
            SendToView {
                app: app(None, "Script"),
                status: SendToAppStatus::NotFound,
                icon: None,
                letter: None,
            },
        ],
    };
    let suggested = not_remembered(
        vec![
            offered(app(Some("com.example.viewer"), "Viewer")),
            offered(app(Some("COM.example.editor"), "Editor")),
            offered(app(None, "Script")),
            offered(app(Some("com.example.player"), "Player")),
            offered(app(Some("com.example.Viewer"), "Viewer copy")),
        ],
        &remembered,
    );
    let names: Vec<&str> = suggested
        .iter()
        .map(|choice| choice.app.display_name.as_str())
        .collect();
    assert_eq!(names, vec!["Viewer", "Player"]);
}
