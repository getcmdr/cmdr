//! What kind of build this is, for what only a debug or E2E build may do.

/// Whether this build honors the environment's say at all: direct mode, and `CMDR_MCP_ENABLED`
/// (`settings::agent_access`). Every variable is readable in every build, so a release build ignoring
/// them is what keeps an environment variable from being a way past a person. The same guard as
/// `secrets::PLAINTEXT_OVERRIDE_HONORED`. It's also whether the build carries the HTTP door
/// (`mcp::server::HTTP_DOOR`): one constant, one value, so the two can't drift.
pub(crate) const E2E_HONORED: bool = cfg!(any(debug_assertions, feature = "playwright-e2e"));
