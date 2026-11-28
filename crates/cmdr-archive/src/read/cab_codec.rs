//! The one seam onto a cabinet's decoders: a folder's data blocks in, its
//! decoded byte stream out. Swapping a decoder touches this file alone.
//!
//! - **Stored**: each block's bytes as they are.
//! - **MSZIP**: each block is `CK` and then a raw deflate stream that ends with
//!   the block, but its back-references reach into the previous blocks' output
//!   (the 32 KiB history carries across the folder). flate2 can preset that
//!   history only on a zlib backend, so this decodes with `miniz_oxide`'s
//!   inflate core (flate2's own backend) into ONE 32 KiB ring buffer that every
//!   block writes through: a fresh decoder per block, the ring as its history.
//! - **LZX**: `compcol`'s CAB-profile decoder over the blocks' bytes joined, with
//!   the window from the folder header and the E8 call translation the stream's
//!   first bit asks for (verified by reading `compcol/src/lzx/decoder.rs`, 0.8.0,
//!   2026-11-28: windows 15 to 21, a 16-bit realign after every 32 KiB frame,
//!   E8 per frame). Its framing needs the folder's whole decoded length up
//!   front, because the last frame ends there: a shorter length would cut that
//!   frame and translate its E8 calls differently. So [`open`] asks
//!   [`Blocks::decoded_len`] first.
//! - **Quantum**: `compcol`'s decoder with the folder's window, over the blocks'
//!   bytes each followed by the `0xFF` byte a Quantum frame ends on, which the
//!   cabinet leaves out (libmspack's `cabd` adds it the same way). Quantum
//!   records no length; the caller reads only as far as it needs.
//!
//! Every window is capped by the format (2 MiB for LZX and Quantum, 32 KiB for
//! MSZIP) and checked against those bounds by the header parser before a
//! decoder exists, and a block's stored bytes by its 16-bit length.

use std::fmt;
use std::io::{self, Read};

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};

use super::cab_header::FolderCompression;
use super::error::ArchiveError;

/// One data block: its stored bytes and what they decode to.
pub(super) struct Block {
    pub(super) data: Vec<u8>,
    pub(super) uncompressed_len: u16,
}

/// A folder's data blocks, in order, each checked against its checksum.
pub(super) trait Blocks: Send {
    /// The next block, or `None` at the folder's end (its last block, or one
    /// that continues in the next cabinet).
    fn next_block(&mut self) -> io::Result<Option<Block>>;

    /// What the whole folder decodes to: every block's decoded length summed,
    /// read from the block headers without the data.
    fn decoded_len(&mut self) -> io::Result<u64>;
}

/// Damage in a folder's data, carried in an `io::Error` and typed back by
/// [`classify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DataFault {
    /// A block (or its header) runs past the file's end.
    Truncated,
    /// A block's checksum doesn't match its bytes.
    Checksum,
    /// A block decoded to more or fewer bytes than its header says.
    BlockLength,
    /// An MSZIP block without its `CK` signature.
    MszipSignature,
    /// An MSZIP block's deflate stream doesn't decode.
    Inflate,
    /// The folder's data ends before a file's bytes do.
    FolderTooShort,
}

impl fmt::Display for DataFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DataFault::Truncated => "cabinet data block cut off by the end of the file",
            DataFault::Checksum => "cabinet data block checksum doesn't match",
            DataFault::BlockLength => "cabinet data block decodes to a length its header doesn't say",
            DataFault::MszipSignature => "MSZIP block without its signature",
            DataFault::Inflate => "MSZIP block doesn't decode",
            DataFault::FolderTooShort => "cabinet folder ends before a file's data does",
        })
    }
}

impl std::error::Error for DataFault {}

impl From<DataFault> for io::Error {
    fn from(fault: DataFault) -> Self {
        io::Error::other(fault)
    }
}

/// A reader over the decoded stream of a folder compressed with `compression`,
/// drawing its blocks from `blocks`. A method this build can't decode is
/// `Unsupported` before anything is read; LZX reads every block header first
/// ([`Blocks::decoded_len`]).
pub(super) fn open(compression: FolderCompression, mut blocks: Box<dyn Blocks>) -> io::Result<Box<dyn Read + Send>> {
    Ok(match compression {
        FolderCompression::Stored => Box::new(BlockReader::new(blocks, Stored)),
        FolderCompression::Mszip => Box::new(BlockReader::new(blocks, Mszip::new())),
        FolderCompression::Lzx { window_bits } => {
            let len = u32::try_from(blocks.decoded_len()?).map_err(|_| DataFault::BlockLength)?;
            let mut prefix = vec![window_bits];
            prefix.extend_from_slice(&len.to_le_bytes());
            let joined = JoinedBlocks::new(blocks, prefix, None);
            Box::new(compcol::io::DecoderReader::new(joined, compcol::lzx::Decoder::new()))
        }
        FolderCompression::Quantum { window_bits } => {
            let decoder =
                compcol::quantum::Decoder::with_window_bits(u32::from(window_bits)).map_err(io::Error::from)?;
            let joined = JoinedBlocks::new(blocks, Vec::new(), Some(0xff));
            Box::new(compcol::io::DecoderReader::new(joined, decoder))
        }
        FolderCompression::Unsupported(type_compress) => {
            return Err(io::Error::other(UnsupportedMethod(type_compress)));
        }
    })
}

/// A folder compression this build doesn't decode, as recorded.
#[derive(Debug, Clone, Copy)]
struct UnsupportedMethod(u16);

impl fmt::Display for UnsupportedMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cabinet compression type 0x{:04x}", self.0)
    }
}

impl std::error::Error for UnsupportedMethod {}

/// Types a folder read failure carried in an `io::Error`, by its error value
/// (never its message): damage in the data or a decoder fault is `Corrupt`, a
/// method this build can't decode `Unsupported`. `None` when the error is
/// neither (the byte source's own).
pub(super) fn classify(err: &io::Error) -> Option<ArchiveError> {
    let inner = err.get_ref()?;
    if let Some(fault) = inner.downcast_ref::<DataFault>() {
        return Some(ArchiveError::Corrupt(fault.to_string()));
    }
    if let Some(method) = inner.downcast_ref::<UnsupportedMethod>() {
        return Some(ArchiveError::Unsupported(method.to_string()));
    }
    let codec = inner.downcast_ref::<compcol::Error>()?;
    Some(match codec {
        compcol::Error::OutputLimitExceeded => ArchiveError::TooLarge(codec.to_string()),
        compcol::Error::Unsupported => ArchiveError::Unsupported(codec.to_string()),
        _ => ArchiveError::Corrupt(format!("cabinet data: {codec}")),
    })
}

/// Decodes one block on its own (stored, MSZIP), checked against its length.
trait BlockDecoder: Send {
    fn decode(&mut self, block: &Block) -> io::Result<Vec<u8>>;
}

/// A folder whose blocks decode one at a time.
struct BlockReader<D> {
    blocks: Box<dyn Blocks>,
    decoder: D,
    current: Vec<u8>,
    pos: usize,
}

impl<D: BlockDecoder> BlockReader<D> {
    fn new(blocks: Box<dyn Blocks>, decoder: D) -> Self {
        Self {
            blocks,
            decoder,
            current: Vec::new(),
            pos: 0,
        }
    }
}

impl<D: BlockDecoder> Read for BlockReader<D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.current.len() {
            let Some(block) = self.blocks.next_block()? else {
                return Ok(0);
            };
            self.current = self.decoder.decode(&block)?;
            self.pos = 0;
        }
        let n = buf.len().min(self.current.len() - self.pos);
        buf[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct Stored;

impl BlockDecoder for Stored {
    fn decode(&mut self, block: &Block) -> io::Result<Vec<u8>> {
        if block.data.len() != usize::from(block.uncompressed_len) {
            return Err(DataFault::BlockLength.into());
        }
        Ok(block.data.clone())
    }
}

/// The deflate history, and the ring MSZIP decodes through.
const RING_LEN: usize = 32 * 1024;

struct Mszip {
    ring: Box<[u8]>,
    /// Where the next decoded byte goes in the ring.
    ring_pos: usize,
}

impl Mszip {
    fn new() -> Self {
        Self {
            ring: vec![0; RING_LEN].into_boxed_slice(),
            ring_pos: 0,
        }
    }
}

impl BlockDecoder for Mszip {
    fn decode(&mut self, block: &Block) -> io::Result<Vec<u8>> {
        let Some(deflate) = block.data.strip_prefix(b"CK") else {
            return Err(DataFault::MszipSignature.into());
        };
        let expected = usize::from(block.uncompressed_len);
        let mut out = Vec::with_capacity(expected);
        // A fresh decoder for each block's own deflate stream; the ring (no
        // non-wrapping flag) is its history, so a match may reach back into the
        // blocks before. The whole block is at hand: no "more input" flag, so a
        // stream that wants more is damaged.
        let mut decoder = DecompressorOxide::new();
        let mut input = deflate;
        loop {
            let (status, consumed, written) = decompress(&mut decoder, input, &mut self.ring, self.ring_pos, 0);
            out.extend_from_slice(&self.ring[self.ring_pos..self.ring_pos + written]);
            self.ring_pos = (self.ring_pos + written) % RING_LEN;
            input = &input[consumed..];
            // A block decodes to at most its header's length; checking as it
            // goes keeps a hostile stream from expanding without bound.
            if out.len() > expected {
                return Err(DataFault::BlockLength.into());
            }
            match status {
                TINFLStatus::Done => break,
                // The ring's end: carry on from its start.
                TINFLStatus::HasMoreOutput => {}
                _ => return Err(DataFault::Inflate.into()),
            }
        }
        if out.len() != expected {
            return Err(DataFault::BlockLength.into());
        }
        Ok(out)
    }
}

/// A folder's blocks' stored bytes joined into one stream, after `prefix` and
/// with `trailer` after each block: what a frame-based decoder (LZX, Quantum)
/// reads.
struct JoinedBlocks {
    blocks: Box<dyn Blocks>,
    current: Vec<u8>,
    pos: usize,
    trailer: Option<u8>,
}

impl JoinedBlocks {
    fn new(blocks: Box<dyn Blocks>, prefix: Vec<u8>, trailer: Option<u8>) -> Self {
        Self {
            blocks,
            current: prefix,
            pos: 0,
            trailer,
        }
    }
}

impl Read for JoinedBlocks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.current.len() {
            let Some(block) = self.blocks.next_block()? else {
                return Ok(0);
            };
            self.current = block.data;
            self.current.extend(self.trailer);
            self.pos = 0;
        }
        let n = buf.len().min(self.current.len() - self.pos);
        buf[..n].copy_from_slice(&self.current[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
