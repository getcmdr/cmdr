//! Rules for this module's tests: an app per id, and a rule from three of them.

use super::{OpenRule, RuleApp};

pub(super) fn app(id: &str) -> RuleApp {
    RuleApp {
        bundle_id: Some(format!("com.example.{id}")),
        path: format!("/Applications/{id}.app").into(),
        display_name: id.to_string(),
    }
}

/// A rule with only an Open app.
pub(super) fn rule(extensions: &[&str], open: &str) -> OpenRule {
    roles(extensions, open, "", "")
}

/// A rule with an app per role, `""` for none.
pub(super) fn roles(extensions: &[&str], open: &str, view: &str, edit: &str) -> OpenRule {
    let role = |id: &str| (!id.is_empty()).then(|| app(id));
    OpenRule {
        extensions: extensions.iter().map(|e| e.to_string()).collect(),
        open: role(open),
        view: role(view),
        edit: role(edit),
    }
}
