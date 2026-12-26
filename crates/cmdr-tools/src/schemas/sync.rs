//! Synchronize folders' tool schemas (`compare_folders`, `propose_sync`). Each place is the
//! location contract's pair, `path` + optional `volumeId` (`crates/cmdr-tools/DETAILS.md` § The location
//! contract). ⚠️ A schema is PREFIX: one line per property, the rest lives in the table's `desc`.

use serde_json::{Value, json};

/// One side's place: the pair every location-taking tool speaks.
fn place_schema(side: &str) -> Value {
    json!({
        "type": "object",
        "description": format!("The {side} folder"),
        "properties": {
            "path": {
                "type": "string",
                "description": "Absolute folder path (a leading ~ is this machine's home)"
            },
            "volumeId": {
                "type": "string",
                "description": "The volume's ID, from list_volumes or a location. Omit to find it from the path"
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

/// The name filter both tools take: Total Commander style patterns.
fn filter_schema() -> Value {
    json!({
        "type": "object",
        "description": "Which names take part: patterns with * and ?",
        "properties": {
            "include": {
                "type": "array",
                "items": { "type": "string" },
                "description": "A name must match one of these. Empty takes every name"
            },
            "exclude": {
                "type": "array",
                "items": { "type": "string" },
                "description": "A name matching any of these is left out; wins over include"
            }
        },
        "additionalProperties": false
    })
}

pub fn compare_folders_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "left": place_schema("left"),
            "right": place_schema("right"),
            "compareBy": {
                "type": "string",
                "enum": ["dateAndSize", "sizeOnly"],
                "description": "What makes two files equal. Default: dateAndSize"
            },
            "subfolders": {
                "type": "boolean",
                "description": "Compare the whole trees; false compares the two folders' own entries only. Default: true"
            },
            "includeHidden": {
                "type": "boolean",
                "description": "Include hidden entries. Default: false"
            },
            "filter": filter_schema(),
            "verdicts": {
                "type": "array",
                "items": {
                    "type": "string",
                    "enum": [
                        "leftOnly", "rightOnly", "equal", "leftNewer", "rightNewer",
                        "differs", "typeConflict", "unknown"
                    ]
                },
                "description": "Which rows to list. Default: everything but equal"
            },
            "limit": {
                "type": "integer",
                "description": "Rows per page, 1 to 500. Default: 50"
            },
            "offset": {
                "type": "integer",
                "description": "Rows to skip, to read the next page. Default: 0"
            }
        },
        "required": ["left", "right"],
        "additionalProperties": false
    })
}

pub fn propose_sync_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "left": place_schema("left"),
            "right": place_schema("right"),
            "mode": {
                "type": "string",
                "enum": ["compareOnly", "bothWays", "updateRight", "mirrorRight"],
                "description": "The direction to open the dialog in. Default: compareOnly"
            },
            "compareBy": {
                "type": "string",
                "enum": ["dateAndSize", "sizeOnly"],
                "description": "What makes two files equal. Default: the dialog's own"
            },
            "subfolders": {
                "type": "boolean",
                "description": "Compare the whole trees. Default: the dialog's own"
            },
            "includeHidden": {
                "type": "boolean",
                "description": "Include hidden entries. Default: the dialog's own"
            },
            "filter": filter_schema()
        },
        "required": ["left", "right"],
        "additionalProperties": false
    })
}
