//! JSON-RPC 2.0 error codes: the `code` a [`ToolError`](super::ToolError) carries, and the codes
//! the transport answers with. They live here so tools don't depend on the transport. The
//! standard ones first, then Cmdr's own, from JSON-RPC's server-defined range (-32000 to -32099).

#[allow(dead_code, reason = "Standard JSON-RPC error code, kept for completeness")]
pub const PARSE_ERROR: i32 = -32700;
pub const INVALID_REQUEST: i32 = -32600;
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
pub const INTERNAL_ERROR: i32 = -32603;

/// An agent's path names a file by the spelling Cmdr SHOWS for another one (a name holding
/// U+FFFD that a sibling's shown name equals while its real name differs), so Cmdr can't tell
/// which one it means. `data.reason` is `ambiguousName` (`agent_path.rs`).
pub const AMBIGUOUS_NAME: i32 = -32001;
