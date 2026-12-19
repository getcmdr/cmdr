//! MCP (Model Context Protocol) server module.
//!
//! Carries `crate::tools` to outside AI clients through two doors: the agent socket (`socket/`,
//! what `cmdr mcp` forwards to, in every build) and a Streamable HTTP server (debug and E2E builds
//! only, `server::HTTP_DOOR`). One handler serves both. The tools themselves live in `crate::tools`.

mod auth;
pub mod config;
mod handler;
pub mod port_file;
mod safe_headers;
mod server;
mod socket;

#[cfg(test)]
mod tests;

pub use auth::current_mcp_token;
pub use config::McpConfig;
pub use server::{
    HTTP_DOOR, McpServerOutcome, get_mcp_actual_port, is_mcp_running, rebind_interactive, start_mcp_server_background,
    stop_mcp_server, stop_mcp_server_and_wait,
};
