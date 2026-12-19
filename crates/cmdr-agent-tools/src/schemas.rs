//! Every tool's JSON input schema, one function per tool named after it. The host's table
//! entry says `schema: cmdr_agent_tools::schemas::<tool>()`.
//!
//! The wire bytes are pinned by the app's tools-list fixture, so each `json!` block is
//! authored in the order a model reads it: the app builds serde_json with
//! `preserve_order`, which keeps keys in authored order. Every schema closes itself
//! (`additionalProperties: false`), and every property has a `type`.

use serde_json::{Value, json};

/// `queue`: pause, resume, or cancel operations, or answer what they wait on.
pub fn queue() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["pause", "resume", "cancel", "continue_without_gone", "skip_locked", "pause_all", "resume_all"],
                "description": "pause | resume | cancel | continue_without_gone | skip_locked | pause_all | resume_all. pause acts on a running operation; a queued one isn't touching a device yet, so pausing it is refused rather than silently ignored. cancel keeps what's already written. continue_without_gone answers an operation's pendingSourcesGone question by carrying on with the sources still there (cancel is the other answer). skip_locked answers a move's pendingLockedSources question by leaving the Locked items where they are and moving the rest (cancel is another answer)."
            },
            "operationId": {
                "type": "string",
                "description": "Operation to act on (required for pause / resume / cancel / continue_without_gone / skip_locked unless operationIds is given). See cmdr://state operations."
            },
            "operationIds": {
                "type": "array",
                "items": { "type": "string" },
                "description": "For cancel only: several operations to cancel at once."
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}

/// `queue_move_locked`: answer a move's Locked-items question by unlocking them for the move.
pub fn queue_move_locked() -> Value {
    json!({
        "type": "object",
        "properties": {
            "operationId": {
                "type": "string",
                "description": "The move parked on a pendingLockedSources question. See cmdr://state operations."
            }
        },
        "required": ["operationId"],
        "additionalProperties": false
    })
}

/// `operations_list`: past operations from the journal, filtered and paged.
pub fn operations_list() -> Value {
    json!({
        "type": "object",
        "properties": {
            "since": {
                "type": "integer",
                "description": "Start time at or after this (Unix ms)."
            },
            "until": {
                "type": "integer",
                "description": "Start time at or before this (Unix ms)."
            },
            "name": {
                "type": "string",
                "description": "Item name to match (case- and Unicode-folded), exact or prefix per nameMatch; not a substring search."
            },
            "nameMatch": {
                "type": "string",
                "enum": ["exact", "prefix"],
                "description": "Default prefix."
            },
            "kind": {
                "type": "string",
                "enum": ["copy", "move", "delete", "trash", "rename", "createFolder", "createFile", "archiveEdit"]
            },
            "initiator": {
                "type": "string",
                "enum": ["user", "aiClient", "agent"]
            },
            "executionStatus": {
                "type": "string",
                "enum": ["queued", "running", "done", "failed", "canceled"]
            },
            "rollbackState": {
                "type": "string",
                "enum": ["notRollbackable", "rollbackable", "rollingBack", "rolledBack", "partiallyRolledBack"]
            },
            "limit": {
                "type": "integer",
                "description": "Default 50, max 1000; a page may come back shorter, with returned, total, and truncated; use offset for the rest."
            },
            "offset": {
                "type": "integer",
                "description": "Operations to skip."
            }
        },
        "required": [],
        "additionalProperties": false
    })
}

/// `operations_get`: one past operation's header and a page of its items.
pub fn operations_get() -> Value {
    json!({
        "type": "object",
        "properties": {
            "operationId": {
                "type": "string",
                "description": "The operation's id, as given by operations_list, a copy/move/delete response, cmdr://state operations, or the queue tool."
            },
            "limit": {
                "type": "integer",
                "description": "Default 200, max 1000; a page may come back shorter, with returned, total, and truncated; use offset for the rest."
            },
            "offset": {
                "type": "integer",
                "description": "Item rows to skip."
            }
        },
        "required": ["operationId"],
        "additionalProperties": false
    })
}

/// `operation_status`: one operation's state by id, optionally waiting until it settles.
pub fn operation_status() -> Value {
    json!({
        "type": "object",
        "properties": {
            "operationId": {
                "type": "string",
                "description": "The operation's id, as a write tool, operations_list, or cmdr://state operations gives it."
            },
            "waitSeconds": {
                "type": "integer",
                "minimum": 0,
                "maximum": 55,
                "description": "Wait up to this long for the operation to settle, or to stop on a question it needs answered, then answer. Default 0: answer at once. A wait that runs out answers waited: timedOut with the state then."
            }
        },
        "required": ["operationId"],
        "additionalProperties": false
    })
}
