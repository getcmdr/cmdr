//! The hand-off both ends share, whatever carries it (Windows' named pipe, Linux's Unix socket): a
//! new launch's side ([`hand_over`], [`exchange`]) and the running Cmdr's ([`take_launch`]).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::request::ShellRequest;
use super::wire::{self, Launch, WireRefusal};

/// How long a new launch waits for the running Cmdr's ack before starting as a Cmdr of its own
/// (and meeting the instance lock).
pub(super) const ACK_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the running Cmdr gives a connected launch to deliver its message.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// What came of handing a launch over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    /// The running Cmdr took it: this process may exit.
    Taken,
    /// Somebody listens, and hung up without an ack: a Cmdr that doesn't know this kind of
    /// request, or one on its way out.
    Refused,
    /// Nobody listens, or nobody answered in time.
    Unanswered,
}

/// Hands `request` over through `send`. `true` once the running Cmdr took it.
///
/// A Cmdr older than the request's kind refuses it (`WireRefusal::Malformed`), so the nearest thing
/// it does know is asked for instead (`ShellRequest::for_an_older_cmdr`). One that's exiting refuses
/// that too, and this launch goes on to become the next Cmdr.
pub(super) fn hand_over(request: &ShellRequest, send: impl Fn(&ShellRequest) -> Sent) -> bool {
    match send(request) {
        Sent::Taken => true,
        Sent::Unanswered => false,
        Sent::Refused => request
            .for_an_older_cmdr()
            .is_some_and(|nearest| send(&nearest) == Sent::Taken),
    }
}

/// Sends `launch` down a fresh connection and waits for the ack. Logs nothing: it runs before the
/// logger.
///
/// On a thread the timeout can walk away from: a blocking read has no timeout of its own, and a
/// Cmdr that never answers must not hold this launch.
pub(super) fn exchange(mut stream: impl Read + Write + Send + 'static, launch: &Launch, timeout: Duration) -> Sent {
    let message = wire::frame(launch);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reply = [0u8; 1];
        let read = stream
            .write_all(&message)
            .and_then(|()| stream.read_exact(&mut reply))
            .ok()
            .map(|()| reply[0]);
        // Best-effort: a receiver that timed out has stopped listening.
        let _ = tx.send(read);
    });
    match rx.recv_timeout(timeout) {
        Ok(reply) if wire::is_ack(reply) => Sent::Taken,
        Ok(_) => Sent::Refused,
        Err(_) => Sent::Unanswered,
    }
}

/// Set once the app is exiting: from then on no launch is taken, so one that overlaps a quit
/// (Tauri's restart starts the new process first) becomes the next Cmdr instead of handing its
/// request to one that's leaving.
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Whether this Cmdr still takes launches.
pub(super) fn answering() -> bool {
    !STOPPED.load(Ordering::Acquire)
}

/// The app is exiting: take no more launches.
pub(crate) fn stop_answering() {
    STOPPED.store(true, Ordering::Release);
}

/// Why a connected launch's message wasn't taken.
#[derive(Debug, thiserror::Error)]
enum ReadFailure {
    #[error("the connection broke: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Refused(#[from] WireRefusal),
}

async fn read_launch(stream: &mut (impl AsyncRead + Unpin)) -> Result<Launch, ReadFailure> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    let mut body = vec![0u8; wire::body_len(header)?];
    stream.read_exact(&mut body).await?;
    Ok(wire::decode(&body)?)
}

/// Reads one launch off a connection and acks it; the caller acts on it. `None` when there's
/// nothing to act on: a message this build can't read, silence, or, once `still_answering` says no,
/// anything at all. Those stay unacked, so the launch falls back or becomes the next Cmdr.
pub(super) async fn take_launch(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    still_answering: impl Fn() -> bool,
) -> Option<Launch> {
    let launch = match tokio::time::timeout(READ_TIMEOUT, read_launch(&mut stream)).await {
        Ok(Ok(launch)) => launch,
        Ok(Err(failure)) => {
            log::warn!(target: "shell_open", "Dropped a launch's message: {failure}");
            return None;
        }
        Err(_) => {
            log::warn!(target: "shell_open", "Dropped a launch that sent nothing in time");
            return None;
        }
    };
    if !still_answering() {
        return None;
    }
    if let Err(err) = stream.write_all(&[wire::ACK]).await {
        // The launch may still be waiting, or gone: either way it acts on its own (a new Cmdr
        // meets the instance lock), so this one doesn't act twice.
        log::warn!(target: "shell_open", "Couldn't ack a launch, leaving it to start on its own: {err}");
        return None;
    }
    Some(launch)
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
