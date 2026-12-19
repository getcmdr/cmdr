//! Operation-log tool schemas.

use serde_json::{Value, json};

pub fn operations_rollback_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "operationId": {
                "type": "string",
                "description": "The operation to reverse, finished or running. Same id as operations_list, a dialog_confirm response, or cmdr://state operations."
            }
        },
        "required": ["operationId"],
        "additionalProperties": false
    })
}
