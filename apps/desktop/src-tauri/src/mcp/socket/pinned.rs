//! The read half of a connection, checking after every read that the peer is still the one
//! identified at accept. Bytes from a changed peer never reach `rmcp`: the read that brought
//! them is taken back and fails, which ends the session. It also says when the peer sends no more.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};
use tokio_util::sync::CancellationToken;

use super::peer::PeerPin;

pub(super) struct PinnedReader<R> {
    inner: R,
    pin: Arc<dyn PeerPin>,
    changed: bool,
    ended: CancellationToken,
}

impl<R> PinnedReader<R> {
    /// `ended` is cancelled once the peer's side ended or broke.
    pub(super) fn new(inner: R, pin: Arc<dyn PeerPin>, ended: CancellationToken) -> Self {
        Self {
            inner,
            pin,
            changed: false,
            ended,
        }
    }
}

fn peer_changed() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "the peer changed after it connected")
}

impl<R: AsyncRead + Unpin> AsyncRead for PinnedReader<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.changed {
            return Poll::Ready(Err(peer_changed()));
        }
        let (before, had_room) = (buf.filled().len(), buf.remaining() > 0);
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(polled, Poll::Ready(Ok(()))) && buf.filled().len() > before && !self.pin.still_the_same() {
            buf.set_filled(before);
            self.changed = true;
            log::warn!(target: "mcp::socket", "MCP socket: the peer changed after it connected, closing the connection");
            return Poll::Ready(Err(peer_changed()));
        }
        let is_over = match &polled {
            Poll::Ready(Ok(())) => had_room && buf.filled().len() == before,
            Poll::Ready(Err(_)) => true,
            Poll::Pending => false,
        };
        if is_over {
            self.ended.cancel();
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Switch(AtomicBool);

    impl PeerPin for Switch {
        fn still_the_same(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn bytes_pass_while_the_peer_holds_and_none_once_it_changes() {
        let (mut client, server) = tokio::io::duplex(64);
        let pin = Arc::new(Switch(AtomicBool::new(true)));
        let mut reader = PinnedReader::new(server, pin.clone(), CancellationToken::new());
        let mut buffer = [0u8; 16];

        client.write_all(b"first\n").await.expect("write");
        let read = reader.read(&mut buffer).await.expect("read");
        assert_eq!(&buffer[..read], b"first\n");

        pin.0.store(false, Ordering::SeqCst);
        client.write_all(b"from an exec\n").await.expect("write");
        let mut after = Vec::new();
        let err = reader.read_to_end(&mut after).await.expect_err("refused");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(after.is_empty(), "no byte from the changed peer got through: {after:?}");
        assert!(reader.read(&mut buffer).await.is_err(), "and it stays closed");
    }

    #[tokio::test]
    async fn the_end_of_what_the_peer_sends_is_told_and_nothing_before_it() {
        let (mut client, server) = tokio::io::duplex(64);
        let ended = CancellationToken::new();
        let pin = Arc::new(Switch(AtomicBool::new(true)));
        let mut reader = PinnedReader::new(server, pin, ended.clone());
        client.write_all(b"first\n").await.expect("write");
        let mut buffer = [0u8; 16];
        let read = reader.read(&mut buffer).await.expect("read");
        assert!(read > 0 && !ended.is_cancelled());

        drop(client);
        assert_eq!(reader.read(&mut buffer).await.expect("read"), 0);
        assert!(ended.is_cancelled());
    }
}
