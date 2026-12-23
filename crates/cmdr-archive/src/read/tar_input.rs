//! What the `tar` parser reads: the decoded stream, walked header by header
//! ahead of it, so that what a header says is settled before the parser takes it
//! at its word. Pax records are read here and hidden from it ([`super::tar_pax`]
//! has why), each member's size is written into its header, and its metadata is
//! held to a limit.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;

use super::damage::{InputFaults, Tapped};
use super::error::ArchiveError;
use super::format::{TarCodec, open_tar_decoder};
use super::source::{ArchiveByteSource, SourceReader};
use super::tar_pax::{Malformed, PaxRecords};

/// The most a tar may put between one member's data and the next's: the headers,
/// long-name, long-link, and pax records of one member, which are read whole
/// before the member is handed over. Past it the read stops there and the archive
/// is `TooLarge`.
///
/// 48 MiB fits the largest xattr we carry (`apple_double::MAX_SIDECAR_BYTES`, 16
/// MiB) as bsdtar writes it, raw and again in base64 (38 MiB). Names need a
/// thousandth of that.
const MAX_MEMBER_METADATA_BYTES: u64 = 48 * 1024 * 1024;

/// The most of a global pax header that's read for its `size`. The rest of a
/// longer one is passed over: real ones hold a comment of a few bytes.
const MAX_GLOBAL_RECORDS_BYTES: u64 = 64 * 1024;

/// A tar's unit: every header is one, and data is padded to it.
const BLOCK: usize = 512;

/// The magic of GNU tar's own headers, version included.
const GNU_MAGIC: &[u8; 8] = b"ustar  \0";

/// What the pax header in front of a member said, handed over with the member.
type Handover = Arc<Mutex<PaxRecords>>;

/// The `tar` parser's input: the decoded stream, tapped, with each header set
/// right before it's handed out. It passes on as many bytes as it reads, so the
/// parser's offsets are the stream's.
pub(super) struct TarInput {
    decoded: Tapped<Box<dyn Read + Send>>,
    /// Read off `decoded` to judge a header by what follows it, and not looked at
    /// for its own sake yet.
    ahead: VecDeque<u8>,
    /// Headers settled and ready to hand out.
    ready: VecDeque<u8>,
    /// How much of a pax header's records is left, handed out as newlines: to the
    /// parser an empty first line is the end of the records.
    blank: u64,
    /// How much of a member's data, or of a long name, goes through as it is.
    passing: u64,
    /// What's left of [`MAX_MEMBER_METADATA_BYTES`] for the next member.
    metadata_left: u64,
    /// The records of the pax header in front of the next member.
    records: PaxRecords,
    /// The size a global pax header gives every member after it.
    global_size: Option<u64>,
    /// Whether a pax header went by, so a hard link's size is its data's.
    is_pax: bool,
    handover: Handover,
}

impl Read for TarInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.ready.is_empty() && self.blank == 0 && self.passing == 0 {
            self.settle_header()?;
        }
        if !self.ready.is_empty() {
            return self.ready.read(buf);
        }
        let most = if self.blank > 0 { self.blank } else { self.passing };
        let within = buf.len().min(usize::try_from(most).unwrap_or(usize::MAX));
        let buf = &mut buf[..within];
        if self.blank > 0 {
            buf.fill(b'\n');
            self.blank -= within as u64;
            return Ok(within);
        }
        let read = if self.ahead.is_empty() {
            self.decoded.read(buf)?
        } else {
            self.ahead.read(buf)?
        };
        self.passing -= read as u64;
        Ok(read)
    }
}

impl TarInput {
    /// Settles the header block that's next. A block that isn't one (the
    /// archive's end, or damage) goes to the parser as it is, to say so.
    fn settle_header(&mut self) -> io::Result<()> {
        self.spend(BLOCK as u64)?;
        self.look(1)?;
        let header = self.header_at(0);
        let len = self.ahead.len().min(BLOCK);
        self.ready.extend(self.ahead.drain(..len));
        let Some(header) = header else {
            return Ok(());
        };
        let kind = header.entry_type();
        if kind.is_pax_local_extensions() || kind.is_pax_global_extensions() {
            self.settle_pax_header(header)
        } else if kind.is_gnu_longname() || kind.is_gnu_longlink() {
            let len = padded(data_size(&header)?)?;
            self.spend(len)?;
            self.passing = len;
            self.hand_out(with_known_magic(header));
            Ok(())
        } else {
            self.settle_member(header)
        }
    }

    /// Takes a pax header's records, and hands out blanks in their place.
    fn settle_pax_header(&mut self, header: tar::Header) -> io::Result<()> {
        self.is_pax = true;
        let is_global = header.entry_type().is_pax_global_extensions();
        let size = data_size(&header)?;
        let len = padded(size)?;
        self.spend(len)?;
        let held = if is_global {
            size.min(MAX_GLOBAL_RECORDS_BYTES)
        } else {
            size
        };
        let mut bytes = Vec::new();
        self.input().take(held).read_to_end(&mut bytes)?;
        let rest = io::copy(&mut self.input().take(len - held), &mut io::sink())?;
        if bytes.len() as u64 + rest < len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let records = PaxRecords::new(bytes);
        if is_global {
            if let Some(size) = records.size() {
                self.global_size = Some(size.map_err(damaged)?);
            }
            // The parser hands a global header over like a member.
            self.metadata_left = MAX_MEMBER_METADATA_BYTES;
        } else {
            self.records = records;
        }
        self.blank = len;
        self.hand_out(with_known_magic(header));
        Ok(())
    }

    /// Writes a member's size into its header: its own pax record's, else the
    /// global one's, else the header's. A size that can't be read is damage, since
    /// nothing says where the next member starts, ❌ never the next best number.
    /// A kind that has no data has none whatever its size says, as `tar -x` has it.
    fn settle_member(&mut self, mut header: tar::Header) -> io::Result<()> {
        let records = std::mem::take(&mut self.records);
        let kind = header.entry_type();
        let claimed = match records.size() {
            _ if has_no_data(kind) => 0,
            Some(size) => size.map_err(damaged)?,
            None if kind.is_hard_link() => data_size(&header)?,
            None => self.global_size.map_or_else(|| data_size(&header), Ok)?,
        };
        let size = if kind.is_hard_link() && claimed > 0 && !self.link_has_data()? {
            0
        } else {
            claimed
        };
        header.set_size(size);
        header.set_cksum();
        let is_extended = kind.is_gnu_sparse() && header.as_gnu().is_some_and(tar::GnuHeader::is_extended);
        self.hand_out(header);
        if is_extended {
            self.pass_sparse_headers()?;
        }
        self.passing = padded(size)?;
        self.metadata_left = MAX_MEMBER_METADATA_BYTES;
        *self.handover.lock_ignore_poison() = records;
        Ok(())
    }

    /// Whether the hard link whose header was read last has the data its size
    /// claims: POSIX had writers put the file's size there in 1988 and no data
    /// after it, and lets pax tars store data since 2001. Taken at its word, a
    /// size with nothing behind it reads the members after the link as its data.
    ///
    /// So it has none when a header follows, which is what GNU tar and bsdtar take
    /// for an old tar. The archive's end may follow too, or data that starts like
    /// it: once a pax header went by, the size counts there, as bsdtar has it.
    fn link_has_data(&mut self) -> io::Result<bool> {
        self.look(2)?;
        let ends_here = self.ahead.iter().all(|byte| *byte == 0);
        Ok(self.header_at(0).is_none() && (self.is_pax || !ends_here))
    }

    /// Passes on the headers that carry the rest of a GNU sparse file's map,
    /// which come before its data and outside its size.
    fn pass_sparse_headers(&mut self) -> io::Result<()> {
        loop {
            self.spend(BLOCK as u64)?;
            self.look(1)?;
            let len = self.ahead.len().min(BLOCK);
            let block: Vec<u8> = self.ahead.drain(..len).collect();
            self.ready.extend(&block);
            // Where the block says another one follows.
            if block.get(504).is_none_or(|more| *more != 1) {
                return Ok(());
            }
        }
    }

    /// Puts `header` in place of the one that was read last.
    fn hand_out(&mut self, header: tar::Header) {
        self.ready.clear();
        self.ready.extend(header.as_bytes());
    }

    /// Takes `len` off the metadata a member may have, or refuses it.
    fn spend(&mut self, len: u64) -> io::Result<()> {
        self.metadata_left = self.metadata_left.checked_sub(len).ok_or_else(|| {
            // `OutOfMemory` is what `ArchiveError` types as `TooLarge`.
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                format!("a tar member's metadata exceeds the {MAX_MEMBER_METADATA_BYTES}-byte limit"),
            )
        })?;
        Ok(())
    }

    /// Reads on until `blocks` blocks are ahead, or the stream ends.
    fn look(&mut self, blocks: usize) -> io::Result<()> {
        let missing = (blocks * BLOCK).saturating_sub(self.ahead.len());
        let mut read = Vec::with_capacity(missing);
        self.decoded.by_ref().take(missing as u64).read_to_end(&mut read)?;
        self.ahead.extend(read);
        Ok(())
    }

    /// What's still to read: the blocks ahead, then the stream.
    fn input(&mut self) -> impl Read {
        Read::chain(&mut self.ahead, &mut self.decoded)
    }

    /// The block `index` blocks ahead, when it's a header whose checksum holds,
    /// summed as unsigned bytes or, like some old writers did, as signed ones.
    fn header_at(&self, index: usize) -> Option<tar::Header> {
        let mut bytes = [0u8; BLOCK];
        let mut ahead = self.ahead.iter().skip(index * BLOCK);
        for slot in &mut bytes {
            *slot = *ahead.next()?;
        }
        let header = tar::Header::from_byte_slice(&bytes).clone();
        let claimed = i64::from(header.cksum().ok()?);
        let summed = |of: fn(u8) -> i64| {
            let checksum_field = 148..156;
            let sum: i64 = bytes
                .iter()
                .enumerate()
                .filter(|(at, _)| !checksum_field.contains(at))
                .map(|(_, byte)| of(*byte))
                .sum();
            sum + 8 * i64::from(b' ')
        };
        let holds = claimed == summed(i64::from) || claimed == summed(|byte| i64::from(byte.cast_signed()));
        holds.then_some(header)
    }
}

/// The kinds that name something without contents (a symlink, a device, a folder,
/// a pipe). Old writers left a size on some with no data behind it.
fn has_no_data(kind: tar::EntryType) -> bool {
    kind.is_symlink() || kind.is_character_special() || kind.is_block_special() || kind.is_dir() || kind.is_fifo()
}

/// The size field of `header`. GNU tar's binary form holds more than a file can
/// have, and the `tar` crate reads only its low eight bytes, so one that says more
/// is damage here, as `tar -x` has it.
fn data_size(header: &tar::Header) -> io::Result<u64> {
    let field = &header.as_old().size;
    let is_binary = field[0] & 0x80 != 0;
    let size = header.entry_size()?;
    if (is_binary && field[..4] != [0x80, 0, 0, 0]) || i64::try_from(size).is_err() {
        return Err(damaged(Malformed));
    }
    Ok(size)
}

/// `size` with the padding that fills its last block.
fn padded(size: u64) -> io::Result<u64> {
    size.checked_next_multiple_of(BLOCK as u64)
        .ok_or_else(|| damaged(Malformed))
}

fn damaged(_: Malformed) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a tar member's size can't be read")
}

/// `header` with a magic the `tar` crate knows: it takes a pax header or a long
/// name for what it is only then, and `tar -x` always.
fn with_known_magic(mut header: tar::Header) -> tar::Header {
    if header.as_ustar().is_none() && header.as_gnu().is_none() {
        header.as_mut_bytes()[257..265].copy_from_slice(GNU_MAGIC);
        header.set_cksum();
    }
    header
}

/// The parser's side of its input: the faults it met, and the records of the
/// member it's at.
pub(super) struct InputState {
    pub(super) faults: InputFaults,
    handover: Handover,
}

/// One member, and what the pax header in front of it said. ❗ The entry knows
/// nothing of that: its name and link name are the header's own.
pub(super) struct Member<'a> {
    pub(super) entry: tar::Entry<'a, TarInput>,
    pub(super) records: PaxRecords,
}

impl InputState {
    /// The next member, its error classified.
    pub(super) fn next_member<'a>(
        &self,
        entries: &mut tar::Entries<'a, TarInput>,
    ) -> Option<Result<Member<'a>, ArchiveError>> {
        let entry = match entries.next()? {
            Ok(entry) => entry,
            Err(err) => return Some(Err(self.faults.classify(err).into())),
        };
        let records = std::mem::take(&mut *self.handover.lock_ignore_poison());
        Some(Ok(Member { entry, records }))
    }
}

/// The `tar` parser over `source`'s decoded stream, and its input's state: a
/// header or skip failure (`tar` says "unexpected EOF during skip" as `Other`)
/// on bytes that arrived fine is damage, so the parser's errors pass
/// [`InputFaults::classify`] (`super::damage`). Entry reads need no classifying:
/// they only pass the input's own errors up.
pub(super) fn open_archive(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
) -> Result<(tar::Archive<TarInput>, InputState), ArchiveError> {
    let decoded = open_tar_decoder(codec, Box::new(SourceReader::new(source)))?;
    let faults = InputFaults::default();
    let handover = Handover::default();
    let input = TarInput {
        decoded: faults.tap(decoded),
        ahead: VecDeque::new(),
        ready: VecDeque::new(),
        blank: 0,
        passing: 0,
        metadata_left: MAX_MEMBER_METADATA_BYTES,
        records: PaxRecords::default(),
        global_size: None,
        is_pax: false,
        handover: Arc::clone(&handover),
    };
    Ok((tar::Archive::new(input), InputState { faults, handover }))
}
