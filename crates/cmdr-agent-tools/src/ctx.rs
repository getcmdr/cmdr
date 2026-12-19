//! What one call knows besides its params: who asked and how to stop ([`CallCtx`]),
//! and what it answers ([`ToolAnswer`]).
//!
//! These are the host-neutral twins of the app's `ToolCtx` and `ToolError`, which
//! this crate can't name: the app maps one onto the other in `tools/hosted/`, and a
//! core-only binary builds them its own way.

use cmdr_operation_log::types::Initiator;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// JSON-RPC 2.0's "invalid params": the caller asked for something this call can't do.
const INVALID_PARAMS: i32 = -32602;
/// JSON-RPC 2.0's "internal error": the call was fine, and something on this side wasn't.
const INTERNAL_ERROR: i32 = -32603;

/// Who asked for this call, and how to stop it.
#[derive(Debug, Clone)]
pub struct CallCtx {
    /// Who the operation log credits with what this call starts. Every write passes it;
    /// ❌ never a default of `User`.
    pub initiator: Initiator,
    /// The turn's Stop, or the outside client going away.
    pub cancel: CancellationToken,
    /// The turn was one a person started. An outside client counts as person-started.
    pub started: bool,
    /// What a person agreed to, when the tool's ask plan put a question to them. A write
    /// a person agreed to runs from this, ❌ never from a re-derived intent.
    pub agreed: Option<WriteIntent>,
}

/// What a write is planned from: its placed sources, destination, policy, and
/// reversibility. The ask gate compares two of these (before and after a person's yes)
/// and the start runs from the one the person agreed to.
///
/// Empty for now: the write tools fill it in (`docs/specs/agent-access-tools-plan.md`
/// § M7). Declared up front so [`CallCtx`] keeps its shape.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteIntent {}

/// A refusal, in the JSON-RPC error's shape: `code`, the human-readable `message`, and
/// the typed `data` an agent acts on. ❌ An agent never parses the message.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolFailure {
    /// The JSON-RPC error code.
    pub code: i32,
    /// The sentence a person or a model reads.
    pub message: String,
    /// Structured detail, the contract for anything an agent has to act on.
    pub data: Option<Value>,
}

impl ToolFailure {
    /// The caller asked for something this call can't do.
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: message.into(),
            data: None,
        }
    }

    /// Something on the host's side went wrong (a read that couldn't open, a task that died).
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
            data: None,
        }
    }

    /// This host didn't supply what the tool reads, named by `seam` in `data.unavailable` (a
    /// host without a journal, say). Typed, so a caller branches on it, ❌ never on the words.
    pub fn unavailable(seam: &str) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: format!("This Cmdr can't answer that here: it has no {seam} to read."),
            data: Some(serde_json::json!({ "unavailable": seam })),
        }
    }
}

/// A call's answer: a JSON value (a text answer is a `Value::String`), or a refusal.
pub type ToolAnswer = Result<Value, ToolFailure>;
