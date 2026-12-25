//! The tool error: a JSON-RPC code, a sentence, and the typed `data` an agent branches on.

use serde_json::{Value, json};

use crate::tools::error_codes::{INTERNAL_ERROR, INVALID_PARAMS};
use crate::tools::refusal_tokens::RefusalToken;

/// Result of tool execution.
pub type ToolResult = Result<Value, ToolError>;

/// Error from tool execution.
#[derive(Debug, PartialEq)]
pub struct ToolError {
    pub code: i32,
    pub message: String,
    /// Structured detail, carried through to the JSON-RPC error's `data` member.
    ///
    /// For anything an agent has to ACT on, this is the contract and the message is
    /// only the human-readable half: the repo's `no-error-string-match` rule applies
    /// to a sentence an agent parses exactly as it does to one our own code would.
    pub data: Option<Value>,
}

impl ToolError {
    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: msg.into(),
            data: None,
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: msg.into(),
            data: None,
        }
    }

    /// The action was sent and nothing said what became of it, so it may still go
    /// ahead. Not a failure: a frontend under load answers late, and a caller that
    /// reads this as "it didn't happen" retries a copy that's already running. The
    /// typed `data.outcome` is `unknown`; the message says how to check.
    pub fn outcome_unknown(msg: impl Into<String>) -> Self {
        Self::internal(msg).with_data(json!({ "outcome": OUTCOME_UNKNOWN }))
    }

    /// Whether this is an [`outcome_unknown`](Self::outcome_unknown) rather than a
    /// known refusal or failure.
    pub fn outcome_is_unknown(&self) -> bool {
        self.data
            .as_ref()
            .and_then(|data| data.get("outcome"))
            .and_then(Value::as_str)
            == Some(OUTCOME_UNKNOWN)
    }

    /// A refusal: `data.refusal` carries `token` and nothing else does, so a model, an MCP client,
    /// the CLI, and the app's own branches look in one place. The code is INVALID_PARAMS (the
    /// request can't run as asked). Facts ride beside the token through [`fact`](Self::fact).
    pub(crate) fn refused(token: RefusalToken, message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: message.into(),
            data: Some(json!({ "refusal": token.as_str() })),
        }
    }

    /// Re-codes a [`refused`](Self::refused) error as JSON-RPC's internal error, for a refusal that
    /// says a volume or the window didn't answer rather than that the request was wrong.
    pub(crate) fn with_internal_code(mut self) -> Self {
        self.code = INTERNAL_ERROR;
        self
    }

    /// Adds a fact beside the token (`path`, `field`, `availableVolumes`, ...). ❌ Never `refusal` or
    /// `reason`: the first is the token's one key, and the second is prose's, which a reader
    /// can't tell from a token.
    pub(crate) fn fact(mut self, key: &str, value: impl serde::Serialize) -> Self {
        debug_assert!(
            key != "refusal" && key != "reason",
            "`{key}` is not a fact: the token rides `refusal` only (`ToolError::refused`)"
        );
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        let data = self.data.get_or_insert_with(|| json!({}));
        if let Some(map) = data.as_object_mut() {
            map.insert(key.to_string(), value);
        }
        self
    }

    /// Attaches structured detail to an error the caller is expected to act on. ❌ Never a token:
    /// `refusal` and `reason` are written by [`refused`](Self::refused) alone, so a token has one key.
    pub fn with_data(mut self, data: Value) -> Self {
        debug_assert!(
            data.get("refusal").is_none() && data.get("reason").is_none(),
            "a refusal token rides `ToolError::refused`, never `with_data`: {data}"
        );
        self.data = Some(data);
        self
    }
}

/// The `data.outcome` token of [`ToolError::outcome_unknown`].
const OUTCOME_UNKNOWN: &str = "unknown";

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self::internal(message)
    }
}

impl From<tauri::Error> for ToolError {
    fn from(e: tauri::Error) -> Self {
        Self::internal(e.to_string())
    }
}
