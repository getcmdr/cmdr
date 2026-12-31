//! The tools' old names, so a call that still uses one hears the new one and nothing runs. ❌ Never an alias:
//! five of these names belong to another tool now.

use std::borrow::Cow;

use serde_json::Value;

use crate::params::ParamViolation;
use crate::{ToolError, refusal_tokens};

/// Each name a tool had, and the one it has now. `copy`, `move`, `compress`, `rename`, and `tag` stand on both
/// sides: they used to act on a pane, and take paths now.
pub(crate) const RENAMED: [(&str, &str); 15] = [
    ("copy", "initiate_copy"),
    ("move", "initiate_move"),
    ("compress", "initiate_compress"),
    ("rename", "initiate_rename"),
    ("delete", "initiate_delete"),
    ("change_attributes", "initiate_change_attributes"),
    ("tag", "tag_in_pane"),
    ("mkdir", "create_folder_in_pane"),
    ("mkfile", "create_file_in_pane"),
    ("copy_items", "copy"),
    ("move_items", "move"),
    ("compress_items", "compress"),
    ("rename_items", "rename"),
    ("tag_items", "tag"),
    ("trash_items", "trash"),
];

/// What the tool once called `name` is called now, whoever has `name` today.
fn renamed_to(name: &str) -> Option<&'static str> {
    RENAMED.iter().find(|(old, _)| *old == name).map(|(_, new)| *new)
}

/// The new name of a tool whose old name means nothing any more. `None` when `name` is a tool's today, and when
/// this OS doesn't have the tool: its new name would be unknown too.
pub(crate) fn gone_name(name: &str) -> Option<&'static str> {
    renamed_to(name).filter(|new| crate::tool_access(name).is_none() && crate::table::tool_offered(new))
}

/// Refuses a name that means nothing any more, with the new one.
pub(crate) fn refuse_a_gone_name(name: &str) -> Result<(), ToolError> {
    match gone_name(name) {
        None => Ok(()),
        Some(new) => Err(ToolError::refused(
            refusal_tokens::TOOL_RENAMED,
            format!("`{name}` is called `{new}` now, so nothing happened. Call it by that name."),
        )
        .fact("renamedTo", new)),
    }
}

/// The pane tool a refused call to `tool` was meant for: `tool` was its name, and the call has the `pane` that
/// only it takes.
pub(crate) fn meant_the_pane_tool(tool: &str, violations: &[ParamViolation]) -> Option<&'static str> {
    violations
        .contains(&ParamViolation::Unknown("pane".to_string()))
        .then(|| renamed_to(tool))
        .flatten()
}

/// A tool's name as a sentence has it: in backticks where it would read as a plain word (`copy`).
pub(crate) fn in_a_sentence(name: &str) -> Cow<'_, str> {
    match name.contains('_') {
        true => Cow::Borrowed(name),
        false => Cow::Owned(format!("`{name}`")),
    }
}

/// `details` with the new name of each tool asked for by one that's gone, for `tool_details`.
pub(crate) fn note_gone_names(details: &mut Value, asked: &[&str]) {
    let renamed: Vec<Value> = asked
        .iter()
        .filter_map(|name| Some(serde_json::json!({ "name": name, "renamedTo": gone_name(name)? })))
        .collect();
    if !renamed.is_empty() {
        details["renamed"] = Value::Array(renamed);
    }
}

#[cfg(test)]
#[path = "renamed_tests.rs"]
mod tests;
