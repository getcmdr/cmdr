//! `ai_search`'s schema. (`search`'s is derived from its request type in `cmdr-agent-tools`.)
//!
//! ⚠️ **A schema is PREFIX**: every property description rides every turn of every
//! conversation, whether or not the turn searches, so each property gets ONE line and the
//! knowledge that would fill a paragraph is stated once in the tool's description in
//! `crates/cmdr-tools/src/table.rs`. ❌ Don't say it in both places.

use serde_json::{Value, json};

pub fn ai_search_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Natural language search query (for example, \"recent invoices marked acme\")"
            },
            "scope": {
                "type": "string",
                "description": "Scope string: comma-separated paths, ! for excludes (for example, \"~/projects, !node_modules\"). Merged with AI-inferred scope. A search covers ONE volume, so every include path must be on the same drive; omit to search the boot volume."
            },
            "limit": {
                "type": "integer",
                "description": "Max results to return. Default 30, max 200."
            },
            "maxWaitSeconds": {
                "type": "integer",
                "description": "How long to wait for the search, 1-120 (on top of the LLM translation, which runs first). Cmdr walks whatever the index hasn't covered yet, so a first search of a folder takes as long as reading it does. When the wait runs out you get what was found so far plus a note. Default: 20"
            }
        },
        "required": ["query"],
        "additionalProperties": false
    })
}
