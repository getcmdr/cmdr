//! The list of files inside a payload: cpio in its old portable form (`odc`), the one macOS
//! installs from. Each file is a header of octal digits, its name, and its content, one after
//! the other, up to one named `TRAILER!!!`.

use std::io::{self, Read};

use super::super::damage::DamagedStream;

const MAGIC: &[u8] = b"070707";
const HEADER: usize = 76;
const TRAILER: &[u8] = b"TRAILER!!!";

/// How long each piece of a big file is in a `LargeSegmentedPayload`, but the last (macOS
/// 27.0.1, an 8,300 MiB file through `pkgbuild --large-payload`, 2026-12-30).
pub(super) const PIECE: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    File,
    Link,
    /// A pipe, a socket, or a device.
    Other,
}

/// One item of the list. Its content comes next in the stream.
pub(super) struct Record {
    pub(super) name: Vec<u8>,
    pub(super) kind: Kind,
    pub(super) mode: u32,
    pub(super) modified: i64,
    pub(super) size: u64,
    /// Where its content starts.
    pub(super) at: u64,
}

/// The list, read from its start.
pub(super) struct Records<R> {
    reader: R,
    /// How far the stream is read.
    at: u64,
    /// How much of the last record's content is still to come.
    left: u64,
    /// The start of the next header, already read.
    head: Vec<u8>,
}

impl<R: Read> Records<R> {
    /// The list in `reader`, `None` when there's something else in it.
    pub(super) fn open(mut reader: R) -> io::Result<Option<Self>> {
        let mut head = Vec::with_capacity(MAGIC.len());
        reader.by_ref().take(MAGIC.len() as u64).read_to_end(&mut head)?;
        Ok((head == MAGIC).then_some(Self {
            reader,
            at: 0,
            left: 0,
            head,
        }))
    }

    /// The next record, past what's unread of the last one, or `None` at the list's end.
    pub(super) fn next(&mut self) -> io::Result<Option<Record>> {
        skip(&mut self.reader, self.left)?;
        self.at += self.left;
        self.left = 0;

        let mut header = [0; HEADER];
        let known = self.head.len();
        header[..known].copy_from_slice(&self.head);
        self.head.clear();
        self.fill(&mut header[known..])?;
        if !header.starts_with(MAGIC) {
            return Err(DamagedStream::error("the payload's list of files is garbled"));
        }
        let mode = octal(&header[18..24])?;
        let modified = octal(&header[48..59])?;
        let name_len = octal(&header[59..65])?;
        let size = octal(&header[65..76])?;
        // At most 256 KiB: six octal digits.
        let mut name = vec![0; usize::try_from(name_len).unwrap_or(0)];
        self.fill(&mut name)?;
        if name.pop() != Some(0) || name.contains(&0) {
            return Err(DamagedStream::error("a name in the payload's list has no end"));
        }
        if name == TRAILER {
            return Ok(None);
        }
        self.at += HEADER as u64 + name_len;
        self.left = size;
        Ok(Some(Record {
            name,
            kind: match mode & 0o170_000 {
                0o040_000 => Kind::Folder,
                0o100_000 => Kind::File,
                0o120_000 => Kind::Link,
                _ => Kind::Other,
            },
            // ❌ Never setuid, setgid, or sticky, as for every archive.
            mode: u32::try_from(mode & 0o777).unwrap_or(0),
            modified: i64::try_from(modified).unwrap_or(0),
            size,
            at: self.at,
        }))
    }

    /// The content of the record [`next`](Self::next) gave last, which the caller has checked
    /// isn't too long to hold.
    pub(super) fn content(&mut self) -> io::Result<Vec<u8>> {
        let mut content = Vec::new();
        self.reader.by_ref().take(self.left).read_to_end(&mut content)?;
        if content.len() as u64 != self.left {
            return Err(cut_off());
        }
        self.at += self.left;
        self.left = 0;
        Ok(content)
    }

    /// Reads on to the stream's end, where a packed one has its checksum.
    pub(super) fn finish(mut self) -> io::Result<()> {
        io::copy(&mut self.reader, &mut io::sink()).map(drop)
    }

    fn fill(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.reader.read_exact(buf).map_err(|err| match err.kind() {
            io::ErrorKind::UnexpectedEof => cut_off(),
            _ => err,
        })
    }
}

/// Reads `len` bytes and drops them. A stream that ends before is the next read's to notice.
fn skip(reader: &mut impl Read, len: u64) -> io::Result<()> {
    io::copy(&mut reader.take(len), &mut io::sink()).map(drop)
}

fn octal(digits: &[u8]) -> io::Result<u64> {
    digits.iter().try_fold(0, |sum, digit| match digit {
        b'0'..=b'7' => Ok(sum << 3 | u64::from(digit - b'0')),
        _ => Err(DamagedStream::error("a number in the payload's list isn't one")),
    })
}

fn cut_off() -> io::Error {
    DamagedStream::error("the payload ends inside its list of files")
}

/// A file's content cut out of the stream it's in, which stands at its start: exactly `left`
/// bytes, past the header between two pieces.
pub(super) struct Slice<R> {
    inner: R,
    left: u64,
    /// For a file in pieces: how long a piece is, and what's between two.
    pieces: Option<Pieces>,
    /// How much of this piece is left.
    piece_left: u64,
}

/// How a big file is cut up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pieces {
    pub(super) len: u64,
    /// The bytes of a header and the name, which every piece has.
    pub(super) gap: u64,
}

impl Pieces {
    pub(super) fn of(record: &Record, len: u64) -> Self {
        Self {
            len,
            gap: HEADER as u64 + record.name.len() as u64 + 1,
        }
    }

    /// What's between the pieces of a file of `size` bytes, all together.
    pub(super) fn between(self, size: u64) -> u64 {
        size.saturating_sub(1) / self.len * self.gap
    }
}

impl<R: Read> Slice<R> {
    pub(super) fn new(inner: R, size: u64, pieces: Option<Pieces>) -> Self {
        Self {
            inner,
            left: size,
            pieces,
            piece_left: pieces.map_or(size, |pieces| pieces.len),
        }
    }
}

impl<R: Read> Read for Slice<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        if let (0, Some(pieces)) = (self.piece_left, self.pieces) {
            skip(&mut self.inner, pieces.gap)?;
            self.piece_left = pieces.len;
        }
        let most = self.left.min(self.piece_left);
        let want = buf.len().min(usize::try_from(most).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buf[..want])?;
        if read == 0 {
            return Err(cut_off());
        }
        self.left -= read as u64;
        self.piece_left -= read as u64;
        Ok(read)
    }
}
