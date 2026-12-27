//! An SMB-aware TCP proxy that hands every SMB2 message it forwards to a
//! rewriter, both ways: the base for playing a server no fixture is
//! (`credit_cap_proxy.rs`: a small credit window; `cut_short_write_integration_test.rs`:
//! a WRITE only partly taken, a reply that makes no sense). A rewriter that answers
//! [`Then::Cut`] ends the connection there instead, with the frame never forwarded
//! (`small_write_integration_test.rs`).
//!
//! ❗ Rewriting is only possible on unsigned, unencrypted traffic, which is what
//! the guest fixture speaks. A signed, encrypted, or compressed frame fails the
//! test loudly rather than passing through untouched.

use std::pin::{Pin, pin};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// A message's fixed header; its body follows.
pub(super) const HEADER_LEN: usize = 64;
const SMB2_MAGIC: [u8; 4] = [0xFE, b'S', b'M', b'B'];
const FLAGS_AT: usize = 16;
const NEXT_COMMAND_AT: usize = 20;
const FLAG_SIGNED: u32 = 0x0000_0008;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Requests,
    Responses,
}

/// What becomes of a frame once a rewriter saw a message of it. A rewriter that
/// answers nothing forwards it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    Forward,
    /// The frame goes nowhere, and both ends hear the connection close.
    Cut,
}

impl From<()> for Then {
    fn from((): ()) -> Self {
        Self::Forward
    }
}

/// A proxy from a loopback port of its own to one SMB server. Dropping it stops
/// the listener.
pub(super) struct FrameProxy {
    port: u16,
    listener: JoinHandle<()>,
}

impl FrameProxy {
    /// Starts forwarding from a fresh `127.0.0.1` port to `127.0.0.1:target_port`.
    /// `rewriter` makes each connection its own rewriter, which gets one message
    /// at a time (header and body, a compound's parts one by one) and may change
    /// it in place.
    pub(super) async fn start<R, T>(target_port: u16, rewriter: impl Fn() -> R + Send + 'static) -> Self
    where
        R: Fn(Direction, &mut [u8]) -> T + Send + Sync + 'static,
        T: Into<Then> + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("binding the frame proxy to a loopback port");
        let port = listener.local_addr().expect("the proxy's own address").port();
        let listener = tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                tokio::spawn(forward(client, target_port, Arc::new(rewriter())));
            }
        });
        Self { port, listener }
    }

    /// The loopback port to point the client at.
    pub(super) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for FrameProxy {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

async fn forward<R, T>(client: TcpStream, target_port: u16, rewrite: Arc<R>)
where
    R: Fn(Direction, &mut [u8]) -> T + Send + Sync + 'static,
    T: Into<Then> + 'static,
{
    let Ok(server) = TcpStream::connect(("127.0.0.1", target_port)).await else {
        return;
    };
    let (client_read, client_write) = client.into_split();
    let (server_read, server_write) = server.into_split();
    let mut requests = pin!(pump(client_read, server_write, &*rewrite, Direction::Requests));
    let mut responses = pin!(pump(server_read, client_write, &*rewrite, Direction::Responses));
    // A cut returns, which drops both sockets; an end that closed lets the other
    // direction run out.
    let (first, other): (Then, Pin<&mut (dyn Future<Output = Then> + Send)>) = tokio::select! {
        then = &mut requests => (then, responses),
        then = &mut responses => (then, requests),
    };
    if first == Then::Forward {
        other.await;
    }
}

/// Copies one direction frame by frame (a 4-byte NetBIOS length, then the
/// SMB2 message chain), rewriting each message. Answers [`Then::Cut`] when the
/// rewriter did, [`Then::Forward`] once the direction ran out.
async fn pump<T: Into<Then>>(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    rewrite: &(impl Fn(Direction, &mut [u8]) -> T + Sync),
    direction: Direction,
) -> Then {
    loop {
        let mut prefix = [0u8; 4];
        if from.read_exact(&mut prefix).await.is_err() {
            let _ = to.shutdown().await;
            return Then::Forward;
        }
        let len = u32::from_be_bytes([0, prefix[1], prefix[2], prefix[3]]) as usize;
        let mut frame = vec![0u8; len];
        if from.read_exact(&mut frame).await.is_err() {
            let _ = to.shutdown().await;
            return Then::Forward;
        }
        if rewrite_chain(&mut frame, rewrite, direction) == Then::Cut {
            return Then::Cut;
        }
        if to.write_all(&prefix).await.is_err() || to.write_all(&frame).await.is_err() {
            return Then::Forward;
        }
    }
}

/// Hands `rewrite` every message in one compound chain, up to one it cuts at.
fn rewrite_chain<T: Into<Then>>(
    frame: &mut [u8],
    rewrite: &impl Fn(Direction, &mut [u8]) -> T,
    direction: Direction,
) -> Then {
    assert!(
        frame.len() >= HEADER_LEN && frame[..4] == SMB2_MAGIC,
        "the frame proxy only understands plain SMB2 frames; got {:02x?}",
        &frame[..frame.len().min(4)]
    );
    let mut rest = frame;
    loop {
        assert!(
            u32_at(rest, FLAGS_AT) & FLAG_SIGNED == 0,
            "a signed frame can't be rewritten"
        );
        let next = u32_at(rest, NEXT_COMMAND_AT) as usize;
        if next == 0 {
            return rewrite(direction, rest).into();
        }
        let (message, others) = rest.split_at_mut(next);
        if rewrite(direction, message).into() == Then::Cut {
            return Then::Cut;
        }
        rest = others;
    }
}

/// The little-endian `u32` at `at`.
pub(super) fn u32_at(message: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(message[at..at + 4].try_into().expect("four bytes"))
}
