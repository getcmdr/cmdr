//! `find_copies`' schema. Each place is the location contract's pair, `path` + optional
//! `volumeId` (`crates/cmdr-tools/DETAILS.md` § The location contract). ⚠️ A schema is PREFIX: one line per
//! property, the rest lives in the table's `desc`.

use serde_json::{Value, json};

/// A list of places, each the pair every location-taking tool speaks.
fn places_schema(what: &str, description: &str) -> Value {
    json!({
        "type": "array",
        "description": description,
        "items": {
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": format!("Absolute {what} path (a leading ~ is this machine's home)")
                },
                "volumeId": {
                    "type": "string",
                    "description": "The volume's ID, from list_volumes or a location. Omit to find it from the path"
                }
            },
            "required": ["path"],
            "additionalProperties": false
        }
    })
}

pub fn find_copies_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "files": places_schema("file", "The files to find copies of, 1 to 20"),
            "scope": places_schema("folder", "Where to look. Default: every connected, indexed volume")
        },
        "required": ["files"],
        "additionalProperties": false
    })
}
