//! MCP (Model Context Protocol) server module.
//!
//! Carries `cmdr_tools` to outside AI clients through two doors: the agent socket (`socket/`,
//! what `cmdr mcp` forwards to, in every build) and a Streamable HTTP server (debug and E2E builds
//! only, `server::HTTP_DOOR`). One handler serves both. The tools themselves live in `cmdr_tools`.

mod auth;
pub mod config;
mod handler;
mod policy;
pub mod port_file;
mod progress;
mod safe_headers;
mod server;
mod socket;

#[cfg(test)]
mod tests;

pub use auth::current_mcp_token;
pub use config::McpConfig;
pub use policy::{restore_after_policy, stop_for_policy};
pub use server::{
    McpServerOutcome, get_mcp_actual_port, http_running, is_agent_socket_listening, rebind_interactive,
    set_agent_socket, start_mcp_server_background, stop_http_and_wait, stop_mcp_server,
};
