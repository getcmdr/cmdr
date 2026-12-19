//! The read half of a connection, checking after every read that the peer is still the one
//! identified at accept. Bytes from a changed peer never reach `rmcp`: the read that brought
//! them is taken back and fails, which ends the session.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

use super::peer::PeerPin;

pub(super) struct PinnedReader<R> {
    inner: R,
    pin: Arc<dyn PeerPin>,
    changed: bool,
}

impl<R> PinnedReader<R> {
    pub(super) fn new(inner: R, pin: Arc<dyn PeerPin>) -> Self {
        Self {
            inner,
            pin,
            changed: false,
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
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(polled, Poll::Ready(Ok(()))) && buf.filled().len() > before && !self.pin.still_the_same() {
            buf.set_filled(before);
            self.changed = true;
            log::warn!(target: "mcp::socket", "MCP socket: the peer changed after it connected, closing the connection");
            return Poll::Ready(Err(peer_changed()));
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
        let mut reader = PinnedReader::new(server, pin.clone());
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
}
