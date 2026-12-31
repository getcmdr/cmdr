//! Which of a tool's request fields are paths, read off the request TYPE.
//!
//! Every path field of a crate tool is declared by its type ([`ReadPathText`], [`WriteTargetText`],
//! [`WriteSourceText`]): a string on the wire, marked in the derived schema, so the host's path door
//! answers [`path_fields`] from the types and a tool can't name a path the door misses (#1993's
//! `destination` landmine). The mark rides the schema as `x-cmdr-path`, which the tidy pass strips
//! from the wire (`json::schema_of`); the walk here reads it from the raw schema.
//!
//! The app's `agent_path.rs` keeps its own list for the tools it still authors by hand; its
//! `PATH_SHAPED` net still catches a path-shaped name there.

use std::borrow::Cow;
use std::sync::OnceLock;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde_json::Value;

use crate::json::raw_schema_of;

/// The schema key that marks a path field. Never on the wire: the tidy pass drops it.
pub(crate) const MARK: &str = "x-cmdr-path";

/// How a tool uses the place a path names, as the path door checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathUse {
    /// Read, listed, or shown: links followed as the OS follows them.
    Read,
    /// A folder or archive a write lands IN: its physical place must stay on the volume its text
    /// names.
    WriteTarget,
    /// A source a write acts ON (moved, trashed, renamed, tagged): its folder's physical place must
    /// stay on its volume; its own last name is the item, a link included.
    WriteSource,
}

impl PathUse {
    fn from_mark(mark: &str) -> Option<Self> {
        match mark {
            "read" => Some(Self::Read),
            "writeTarget" => Some(Self::WriteTarget),
            "writeSource" => Some(Self::WriteSource),
            _ => None,
        }
    }
}

/// One path field of a tool's params: a JSON pointer into them (`*` stands for every array item)
/// and how the tool uses the place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathField {
    /// Where the field sits, as a JSON pointer: `/parent`, `/paths/*`.
    pub pointer: String,
    /// How the tool uses the place the field names.
    pub usage: PathUse,
}

/// The path fields of the crate's own tool `tool`, in the order its request declares them. Empty
/// for a tool the crate doesn't own and for one that takes no path.
pub fn path_fields(tool: &str) -> &'static [PathField] {
    static FIELDS: OnceLock<Vec<(&'static str, Vec<PathField>)>> = OnceLock::new();
    let table = FIELDS.get_or_init(|| {
        vec![
            ("create_folder", fields_of::<crate::write::CreateFolderRequest>()),
            ("create_file", fields_of::<crate::write::CreateFileRequest>()),
            ("tag", fields_of::<crate::write::TagItemsRequest>()),
            ("copy", fields_of::<crate::write::TransferRequest>()),
            ("rename", fields_of::<crate::write::RenameRequest>()),
            ("compress", fields_of::<crate::write::CompressRequest>()),
            ("move", fields_of::<crate::write::TransferRequest>()),
            ("trash", fields_of::<crate::write::TrashRequest>()),
            ("extract_archive", fields_of::<crate::write::ExtractRequest>()),
            ("folder_sizes", fields_of::<crate::read::FolderSizesRequest>()),
        ]
    });
    table
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or(&[], |(_, fields)| fields.as_slice())
}

/// The path fields a request type declares.
pub(crate) fn fields_of<R: JsonSchema>() -> Vec<PathField> {
    let mut out = Vec::new();
    collect(&raw_schema_of::<R>(), String::new(), &mut out);
    out
}

/// Every path mark in a raw schema, wherever it sits: what [`collect`] must find all of.
#[cfg(test)]
pub(crate) fn marks_in(node: &Value) -> usize {
    match node {
        Value::Object(object) => usize::from(object.contains_key(MARK)) + object.values().map(marks_in).sum::<usize>(),
        Value::Array(items) => items.iter().map(marks_in).sum(),
        _ => 0,
    }
}

fn collect(node: &Value, pointer: String, out: &mut Vec<PathField>) {
    let Some(object) = node.as_object() else { return };
    if let Some(usage) = object.get(MARK).and_then(Value::as_str).and_then(PathUse::from_mark) {
        out.push(PathField { pointer, usage });
        return;
    }
    if let Some(Value::Object(properties)) = object.get("properties") {
        for (name, property) in properties {
            collect(property, format!("{pointer}/{name}"), out);
        }
    }
    if let Some(items) = object.get("items") {
        collect(items, format!("{pointer}/*"), out);
    }
    // A map's values (`additionalProperties`) name no key the door could declare, so they read as
    // `*` like an array's items: a path type held in a map still crosses the door.
    if let Some(values @ Value::Object(_)) = object.get("additionalProperties") {
        collect(values, format!("{pointer}/*"), out);
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(branches)) = object.get(key) {
            for branch in branches {
                collect(branch, pointer.clone(), out);
            }
        }
    }
}

macro_rules! path_text {
    ($(#[$doc:meta])* $name:ident, $mark:literal) => {
        $(#[$doc])*
        #[derive(Deserialize, Debug)]
        #[serde(transparent)]
        pub(crate) struct $name(pub(crate) String);

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }

            fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
                json_schema!({ "type": "string", "x-cmdr-path": $mark })
            }
        }
    };
}

path_text!(
    /// A file or folder a read looks at.
    ReadPathText,
    "read"
);
path_text!(
    /// A folder or archive a write lands in.
    WriteTargetText,
    "writeTarget"
);
path_text!(
    /// An item a write acts on.
    WriteSourceText,
    "writeSource"
);

#[cfg(test)]
mod tests;
