//! How [`FakeDav`](super::fake_dav::FakeDav) takes an upload's body, and the
//! ways it can go wrong about one that names no length: what a proxy or a
//! FastCGI hand-off does in the wild and no Docker fixture here will.
//!
//! ❗ A policy touches only a `PUT` without a `Content-Length`. One that names
//! its length is stored whole, always, so a cell that sends the file again with
//! it sees it land.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::fake_tree::{NEXTCLOUD, Node};

/// What the fake does with a `PUT` that names no length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LengthlessPuts {
    /// Reads it to its end and stores it, as every real server here does.
    Stores,
    /// Answers this status off the head, then lets the client go: a server that
    /// wants a length (411), doesn't know the coding (501), or says it worse.
    Refuses(&'static str),
    /// Answers 411 off the head and keeps the connection open, so nothing but
    /// the client ends the rest of the body. ❗ For a body that never ends: the
    /// client would send its next request down the same line, to no answer.
    RefusesAndStaysOpen,
    /// Closes the connection on the head, with no answer.
    Drops,
    /// Answers 201 off the head, the body unread and the connection open.
    AnswersEarly,
    /// Reads all of it, stores no more than this many bytes, and answers 201.
    Keeps(usize),
}

/// How the fake answers a listing: the question an upload that named no length
/// is checked by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listings {
    /// With each file's length.
    Whole,
    /// The same, with a chunk in an uploads collection named by its number alone
    /// (`1`, where it was sent as `00001`): a Nextcloud on S3, whose collection
    /// lists the parts S3 holds.
    NumberedParts,
    /// Without `getcontentlength`.
    WithoutLengths,
    /// With this status, and nothing listed.
    Refused(&'static str),
    /// Closes the connection, with no answer.
    Dropped,
    /// Holds the connection open and never answers.
    Held,
}

impl Listings {
    /// The key a listing names the member at `key` by.
    pub(super) fn key_of(self, key: &str) -> String {
        match key.rsplit_once('/') {
            Some((collection, name)) if self == Self::NumberedParts => match name.parse::<u32>() {
                Ok(number) => format!("{collection}/{number}"),
                Err(_) => key.to_string(),
            },
            _ => key.to_string(),
        }
    }
}

/// The fixed `/dav/` collection's listing, with `slow.txt` in it `with_children`.
pub(super) fn multistatus(with_children: bool) -> String {
    let child = if with_children {
        "<D:response><D:href>/dav/slow.txt</D:href><D:propstat><D:prop><D:resourcetype/>\
         <D:getcontentlength>10</D:getcontentlength></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    } else {
        ""
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">\
         <D:response><D:href>/dav/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype>\
         </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>{child}</D:multistatus>"
    )
}

/// One `response` element for the node at `key`, its href percent-encoded the
/// way a server sends it.
pub(super) fn row(key: &str, node: &Node, hides_length: bool) -> String {
    let href: Vec<String> = key
        .split('/')
        .map(|segment| percent_encoding::utf8_percent_encode(segment, percent_encoding::NON_ALPHANUMERIC).to_string())
        .collect();
    let (slash, kind) = match node {
        Node::Collection => ("/", "<D:resourcetype><D:collection/></D:resourcetype>".to_string()),
        Node::File(_) if hides_length => ("", "<D:resourcetype/>".to_string()),
        Node::File(bytes) => (
            "",
            format!(
                "<D:resourcetype/><D:getcontentlength>{}</D:getcontentlength>",
                bytes.len()
            ),
        ),
    };
    // What tells the connect probe that a server keeps dates.
    let created = if key.starts_with(NEXTCLOUD) {
        "<nc:creation_time xmlns:nc=\"http://nextcloud.org/ns\">0</nc:creation_time>"
    } else {
        ""
    };
    format!(
        "<D:response><D:href>{}{slash}</D:href><D:propstat><D:prop>{kind}{created}</D:prop>\
         <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        href.join("/")
    )
}

/// How an upload's body ended, as the server saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BodyEnd {
    /// Every promised byte, or the last chunk's mark: the client said "that's all".
    Clean,
    /// The connection went first.
    CutOff,
    /// Never read: the answer, or the close, came off the head.
    Unread,
}

/// One `PUT`'s body, as the server saw it.
#[derive(Debug, Clone)]
pub(super) struct Upload {
    /// The `Content-Length` it named, if it did.
    pub declared: Option<usize>,
    pub bytes: Vec<u8>,
    pub end: BodyEnd,
}

/// Reads a request's body, whose first bytes may already sit in `buffer` past
/// the head.
pub(super) async fn read_body(
    socket: &mut TcpStream,
    buffer: Vec<u8>,
    declared: Option<usize>,
    chunked: bool,
    on_bytes: impl Fn(usize),
) -> Upload {
    let mut wire = Wire { socket, buffer };
    let (bytes, end) = if chunked {
        wire.read_chunked(on_bytes).await
    } else {
        wire.read_exactly(declared.unwrap_or(0)).await
    };
    Upload { declared, bytes, end }
}

/// The socket, with what has been read off it and not used yet.
struct Wire<'a> {
    socket: &'a mut TcpStream,
    buffer: Vec<u8>,
}

impl Wire<'_> {
    /// Reads more into the buffer. `false` once the client is gone.
    async fn fill(&mut self) -> bool {
        let mut piece = [0u8; 64 * 1024];
        match self.socket.read(&mut piece).await {
            Ok(read) if read > 0 => {
                self.buffer.extend_from_slice(&piece[..read]);
                true
            }
            _ => false,
        }
    }

    async fn read_exactly(&mut self, length: usize) -> (Vec<u8>, BodyEnd) {
        while self.buffer.len() < length {
            if !self.fill().await {
                return (std::mem::take(&mut self.buffer), BodyEnd::CutOff);
            }
        }
        self.buffer.truncate(length);
        (std::mem::take(&mut self.buffer), BodyEnd::Clean)
    }

    /// RFC 9112 § 7.1, without extensions or trailers.
    async fn read_chunked(&mut self, on_bytes: impl Fn(usize)) -> (Vec<u8>, BodyEnd) {
        let mut out = Vec::new();
        loop {
            let line_end = loop {
                if let Some(at) = self.buffer.windows(2).position(|two| two == b"\r\n") {
                    break at;
                }
                if !self.fill().await {
                    return (out, BodyEnd::CutOff);
                }
            };
            let size = std::str::from_utf8(&self.buffer[..line_end])
                .ok()
                .and_then(|hex| usize::from_str_radix(hex, 16).ok())
                .expect("the client frames its chunks");
            self.buffer.drain(..line_end + 2);
            while self.buffer.len() < size + 2 {
                if !self.fill().await {
                    out.extend_from_slice(&self.buffer[..self.buffer.len().min(size)]);
                    return (out, BodyEnd::CutOff);
                }
            }
            if size == 0 {
                return (out, BodyEnd::Clean);
            }
            out.extend_from_slice(&self.buffer[..size]);
            self.buffer.drain(..size + 2);
            on_bytes(size);
        }
    }
}

/// Reads and drops whatever the client still sends, until it goes.
pub(super) async fn drain(socket: &mut TcpStream) {
    let mut sink = [0u8; 4096];
    while socket.read(&mut sink).await.is_ok_and(|read| read > 0) {}
}

/// Half-closes, then reads whatever the client still sends until it goes: the
/// lingering close real servers do, so an early answer isn't lost to a reset.
pub(super) async fn linger(socket: &mut TcpStream) {
    let _ = socket.shutdown().await;
    drain(socket).await;
}
