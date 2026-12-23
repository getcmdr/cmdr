//! The agent socket: what `cmdr mcp` forwards to. A Unix domain socket in an owner-only folder of
//! the data dir (a named pipe on Windows), carrying the same `rmcp` handler as the HTTP door, one
//! MCP session per connection. No port, no token: who may connect is the folder's mode (the
//! pipe's DACL), and who did is a [`peer::AgentFacts`], read once at accept by the OS arm's
//! `identify` and pinned for the connection's life.
//!
//! The address is `cmdr_cli::address`'s, the one place the app and the `cmdr` binary name it.

mod peer;
mod pinned;
mod platform;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use cmdr_fs::ignore_poison::IgnorePoison;
use rmcp::ServiceExt;
use tauri::{AppHandle, Runtime};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

use super::handler::{CmdrMcpHandler, Door};
use peer::PeerPin;
pub(super) use peer::SocketPeer;
use pinned::PinnedReader;

/// Why the socket didn't come up. Logged; the HTTP door's outcome type stays its own.
#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("the data folder is too deep for a socket address")]
    AddressTooLong,
    #[error("the socket folder isn't a folder this user owns")]
    NotPrivate,
    #[error("something other than Cmdr's socket is at its address")]
    Occupied,
    #[error("{0}")]
    Io(std::io::Error),
}

struct Listening {
    stop: CancellationToken,
    /// The socket file to remove on stop (Unix). A pipe goes with its last handle.
    path: Option<PathBuf>,
}

static LISTENING: Mutex<Option<Listening>> = Mutex::new(None);

/// Start listening on `data_dir`'s socket, unless it already is. Idempotent.
pub async fn start_socket<R: Runtime + 'static>(app: AppHandle<R>, data_dir: &Path) -> Result<(), SocketError> {
    if is_socket_listening() {
        return Ok(());
    }
    let bound = platform::bind(data_dir)?;
    let stop = CancellationToken::new();
    *LISTENING.lock_ignore_poison() = Some(Listening {
        stop: stop.clone(),
        path: platform::socket_file(&bound),
    });
    log::info!(target: "mcp::socket", "MCP socket listening for agents");
    tauri::async_runtime::spawn(platform::serve(app, bound, stop));
    Ok(())
}

/// Stop listening and end every connection. Idempotent; safe from any thread.
pub fn stop_socket() {
    let Some(listening) = LISTENING.lock_ignore_poison().take() else {
        return;
    };
    listening.stop.cancel();
    if let Some(path) = listening.path {
        let _ = std::fs::remove_file(path);
    }
    log::info!(target: "mcp::socket", "MCP socket stopped");
}

pub fn is_socket_listening() -> bool {
    LISTENING.lock_ignore_poison().is_some()
}

/// One agent's session: the pinned read half and the write half into `rmcp`, until the client
/// leaves, the peer changes, or the socket stops.
async fn serve_connection<R, S>(
    app: AppHandle<R>,
    stream: S,
    peer: SocketPeer,
    pin: Arc<dyn PeerPin>,
    stop: CancellationToken,
) where
    R: Runtime + 'static,
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    peer::log_connected(&peer);
    let peer = Arc::new(peer);
    let (read, write) = tokio::io::split(stream);
    let read = PinnedReader::new(read, pin);
    let session = async move {
        match CmdrMcpHandler::new(app, Door::Socket(peer)).serve((read, write)).await {
            Ok(running) => {
                let _ = running.waiting().await;
            }
            // ❌ Never the error itself: it can carry what the client sent.
            Err(_) => log::debug!(target: "mcp::socket", "MCP socket: a connection closed before it initialized"),
        }
    };
    tokio::select! {
        () = session => {}
        () = stop.cancelled() => {}
    }
    log::debug!(target: "mcp::socket", "MCP socket: an agent disconnected");
}

// The create lands at a real path under `/`.
#[cfg(all(test, unix))]
mod credit_tests;
// The test client speaks to a Unix socket; the pipe's listener has no client here.
#[cfg(all(test, unix))]
mod tests;
