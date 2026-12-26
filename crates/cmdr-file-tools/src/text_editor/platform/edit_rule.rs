//! An open rule's Edit app and F4 (`open_rules/`): the rule decides before the stored editor choice
//! is even read. Pure, so it's tested on every OS; only macOS has open rules until #729's O4.

use std::path::PathBuf;

use super::super::OpenInEditorError;
use crate::open_rules::RuleOpen;

/// The Edit app `rule` sends the file to, `None` with no rule for Edit, and the refusal when its app
/// is gone: the stored choice opening the file instead would break the rule silently.
pub(super) fn edit_rule_app(rule: RuleOpen) -> Result<Option<PathBuf>, OpenInEditorError> {
    match rule {
        RuleOpen::NoRule => Ok(None),
        RuleOpen::App(app) => Ok(Some(app)),
        RuleOpen::Missing { extension, app_name } => Err(OpenInEditorError::RuleAppMissing { extension, app_name }),
    }
}

#[cfg(test)]
#[path = "edit_rule_test.rs"]
mod tests;
