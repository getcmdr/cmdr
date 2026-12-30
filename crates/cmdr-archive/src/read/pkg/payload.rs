//! How a package's payload is packed: gzip as a rule, and pbzx (chunks of xz) from the newer
//! `pkgbuild --compression latest`. The one place that knows pbzx.

use std::io::{self, Read};

use super::super::damage::DamagedStream;
use super::super::error::ArchiveError;
use super::super::format::{Compression, open_decoder};
use crate::boundary::bytes_match_compression_magic;

/// The names of the files that hold others.
const NAMES: [&str; 3] = ["Payload", "Scripts", LARGE];

/// What `pkgbuild --large-payload` writes, where a big file is in pieces ([`super::cpio`]).
pub(super) const LARGE: &str = "LargeSegmentedPayload";

const PBZX: &[u8] = b"pbzx";

/// What a package may hold a list of files in without packing it.
const CPIO: &[u8] = b"070707";

/// The longest chunk that's read, packed or not. Apple writes 16 MiB.
const MAX_CHUNK: u64 = 64 * 1024 * 1024;

/// The bytes [`Wrapping::of`] tells a payload by.
const HEAD: u64 = 6;

/// What's around a payload's list of files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wrapping {
    Bare,
    Packed(Compression),
    Pbzx,
}

/// Whether the file at `path` of a package may be one that holds others, by its name.
pub(super) fn is_payload_name(path: &str) -> bool {
    NAMES.contains(&leaf(path))
}

/// Whether the payload at `path` keeps its big files in pieces.
pub(super) fn is_in_pieces(path: &str) -> bool {
    leaf(path) == LARGE
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl Wrapping {
    /// How the payload `packed` is packed, `None` for a way this build doesn't know.
    pub(super) fn of(packed: impl Read) -> io::Result<Option<Self>> {
        let mut head = Vec::new();
        packed.take(HEAD).read_to_end(&mut head)?;
        if head.starts_with(PBZX) {
            return Ok(Some(Self::Pbzx));
        }
        if head.starts_with(CPIO) {
            return Ok(Some(Self::Bare));
        }
        let known = [Compression::Gzip, Compression::Bzip2, Compression::Xz];
        let compression = known.into_iter().find(|one| bytes_match_compression_magic(*one, &head));
        Ok(compression.map(Self::Packed))
    }

    /// `packed`, unpacked.
    pub(super) fn open(self, packed: Box<dyn Read + Send>) -> Result<Box<dyn Read + Send>, ArchiveError> {
        match self {
            Self::Bare => Ok(packed),
            Self::Packed(compression) => open_decoder(compression, packed),
            Self::Pbzx => Ok(Box::new(Pbzx::open(packed)?)),
        }
    }
}

/// A pbzx stream: its mark, the size of a whole chunk, then each chunk's unpacked size, its
/// stored size, and its bytes. Those are an xz file, or the content itself where xz gained
/// nothing.
struct Pbzx<R> {
    packed: R,
    chunk: Box<dyn Read + Send>,
    /// What `chunk` still has to give.
    left: u64,
}

impl<R: Read> Pbzx<R> {
    fn open(mut packed: R) -> io::Result<Self> {
        let mut head = [0; PBZX.len() + 8];
        fill(&mut packed, &mut head)?;
        Ok(Self {
            packed,
            chunk: Box::new(io::empty()),
            left: 0,
        })
    }

    /// Goes on to the next chunk, `false` at the stream's end.
    fn next_chunk(&mut self) -> io::Result<bool> {
        let mut first = [0; 1];
        if self.packed.read(&mut first)? == 0 {
            return Ok(false);
        }
        let mut sizes = [0; 16];
        sizes[0] = first[0];
        fill(&mut self.packed, &mut sizes[1..])?;
        let number = |bytes: &[u8]| bytes.iter().fold(0, |sum, byte| sum << 8 | u64::from(*byte));
        let (unpacked, stored) = (number(&sizes[..8]), number(&sizes[8..]));
        if unpacked > MAX_CHUNK || stored > MAX_CHUNK {
            // The kind `ArchiveError` types as `TooLarge`.
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                format!("a chunk of {} bytes", unpacked.max(stored)),
            ));
        }
        // As it comes, so a size that isn't so costs no memory.
        let mut bytes = Vec::new();
        self.packed.by_ref().take(stored).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != stored {
            return Err(cut_off());
        }
        let is_xz = bytes_match_compression_magic(Compression::Xz, &bytes);
        let bytes = Box::new(io::Cursor::new(bytes));
        self.chunk = if is_xz {
            open_decoder(Compression::Xz, bytes).map_err(|_| DamagedStream::error("a chunk that doesn't unpack"))?
        } else {
            bytes
        };
        self.left = unpacked;
        Ok(true)
    }
}

impl<R: Read> Read for Pbzx<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.left == 0 {
            if self.chunk.read(&mut [0])? != 0 {
                return Err(DamagedStream::error("a chunk of the payload is longer than it says"));
            }
            if !self.next_chunk()? {
                return Ok(0);
            }
        }
        let want = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = self.chunk.read(&mut buf[..want])?;
        if read == 0 {
            return Err(DamagedStream::error("a chunk of the payload is shorter than it says"));
        }
        self.left -= read as u64;
        Ok(read)
    }
}

fn fill(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<()> {
    reader.read_exact(buf).map_err(|err| match err.kind() {
        io::ErrorKind::UnexpectedEof => cut_off(),
        _ => err,
    })
}

fn cut_off() -> io::Error {
    DamagedStream::error("the payload ends early")
}
