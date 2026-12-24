//! What the `tar` parser reads: the decoded stream, walked header by header
//! ahead of it, so that what a header says is settled before the parser takes it
//! at its word. Pax records are read here and hidden from it ([`super::tar_pax`]
//! has why), so are GNU sparse headers, each member's size is written into its
//! header, and its metadata is held to a limit.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;

use super::damage::{InputFaults, Tapped};
use super::error::ArchiveError;
use super::format::{TarCodec, open_tar_decoder};
use super::source::{ArchiveByteSource, SourceReader};
use super::tar_pax::{Malformed, PaxRecords, field_number};
use super::tar_sparse::{GnuMap, SparseHeaders};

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

/// The magic of POSIX's headers, whose version comes after it.
const USTAR_MAGIC: &[u8; 6] = b"ustar\0";

/// The kind Solaris tar gives a pax header, `x` in all but name.
const SOLARIS_PAX: u8 = b'X';

/// What a member's headers said beyond what its entry can tell.
#[derive(Default)]
struct Said {
    records: PaxRecords,
    sparse: Option<SparseHeaders>,
    /// No member at all, but the archive's end, after a hard link whose data was
    /// nothing but zeros: they were the end too.
    is_end_after_zeros: bool,
    /// No member at all, but the end of the stream, with no zeros in front of it.
    is_end_unmarked: bool,
}

/// It, from the input to the parser's side.
type Handover = Arc<Mutex<Said>>;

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
    /// Whether what's passing is a hard link's data that starts like the archive's
    /// end, and has been nothing but zeros so far.
    may_be_end: bool,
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
        self.may_be_end = self.may_be_end && buf[..read].iter().all(|byte| *byte == 0);
        Ok(read)
    }
}

impl TarInput {
    /// Settles the header block that's next. A block that isn't one (the
    /// archive's end, or damage) goes to the parser as it is, to say so.
    fn settle_header(&mut self) -> io::Result<()> {
        self.spend(BLOCK as u64)?;
        self.look(1)?;
        if std::mem::take(&mut self.may_be_end) && self.ahead.iter().all(|byte| *byte == 0) {
            self.handover.lock_ignore_poison().is_end_after_zeros = true;
        } else if self.ahead.is_empty() {
            self.handover.lock_ignore_poison().is_end_unmarked = true;
        }
        let header = self.header_at(0);
        let len = self.ahead.len().min(BLOCK);
        self.ready.extend(self.ahead.drain(..len));
        let Some(mut header) = header else {
            return Ok(());
        };
        let kind = header.entry_type();
        if kind.as_byte() == SOLARIS_PAX {
            header.set_entry_type(tar::EntryType::XHeader);
            header.set_cksum();
            self.settle_pax_header(header)
        } else if kind.is_pax_local_extensions() || kind.is_pax_global_extensions() {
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
        let mut stored = size;
        let sparse = if kind.is_gnu_sparse() {
            let map = self.settle_gnu_map(&header)?;
            // To the parser, a regular file whose data starts with the rest of the map.
            header.set_entry_type(tar::EntryType::Regular);
            stored = size.checked_add(map.preamble()).ok_or_else(|| damaged(Malformed))?;
            Some(map)
        } else {
            SparseHeaders::in_pax(&records, size)
        };
        if sparse.is_some() || header.entry_size().ok() != Some(stored) {
            header.set_size(stored);
        }
        let magic = &mut header.as_mut_bytes()[257..265];
        if magic.starts_with(USTAR_MAGIC) {
            // The `tar` crate leaves a name's folder out for any other version.
            magic[USTAR_MAGIC.len()..].copy_from_slice(b"00");
        }
        header.set_cksum();
        self.hand_out(header);
        self.passing = padded(stored)?;
        self.metadata_left = MAX_MEMBER_METADATA_BYTES;
        *self.handover.lock_ignore_poison() = Said {
            records,
            sparse,
            is_end_after_zeros: false,
            is_end_unmarked: false,
        };
        Ok(())
    }

    /// Whether the hard link whose header was read last has the data its size
    /// claims: POSIX had writers put the file's size there in 1988 and no data
    /// after it, and lets pax tars store data since 2001. Taken at its word, a
    /// size with nothing behind it reads the members after the link as its data.
    ///
    /// So it has none when a header follows, which is what GNU tar and bsdtar take
    /// for an old tar. The archive's end may follow too, or data that starts like
    /// it: once a pax header went by, the size counts there, as bsdtar has it, unless
    /// there are only zeros up to the end ([`InputState::ends_in_links_zeros`]).
    fn link_has_data(&mut self) -> io::Result<bool> {
        self.look(2)?;
        let ends_here = self.ahead.iter().all(|byte| *byte == 0);
        // One whose checksum fails is damage to report, not the link's data.
        let says_header = self.ahead.iter().skip(257).take(5).eq(b"ustar");
        let is_header = says_header || self.header_at(0).is_some();
        let has_data = !is_header && (self.is_pax || !ends_here);
        self.may_be_end = has_data && ends_here;
        Ok(has_data)
    }

    /// The map of the GNU sparse file whose header was read last. Its header has
    /// room for four pieces, and says when a block with more follows, which may
    /// say so again. Those blocks stay ahead: they're the start of its data.
    fn settle_gnu_map(&mut self, header: &tar::Header) -> io::Result<SparseHeaders> {
        let Some(gnu) = header.as_gnu() else {
            return Ok(SparseHeaders::unreadable());
        };
        let mut map = GnuMap::new(gnu);
        let mut has_more = gnu.is_extended();
        let mut blocks = 0;
        while has_more {
            self.spend(BLOCK as u64)?;
            self.look(blocks + 1)?;
            let mut more = tar::GnuExtSparseHeader::new();
            let mut ahead = self.ahead.iter().skip(blocks * BLOCK);
            for slot in more.as_mut_bytes() {
                *slot = *ahead.next().ok_or(io::ErrorKind::UnexpectedEof)?;
            }
            map.add(&more.sparse);
            has_more = more.is_extended();
            blocks += 1;
        }
        Ok(map.finish((blocks * BLOCK) as u64))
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
    fn header_at(&mut self, index: usize) -> Option<tar::Header> {
        let bytes = self
            .ahead
            .make_contiguous()
            .get(index * BLOCK..)?
            .first_chunk::<BLOCK>()?;
        let header = tar::Header::from_byte_slice(bytes);
        let claimed = i64::from(header.cksum().ok()?);
        let checksum_field = 148..156;
        let (before, after) = (&bytes[..checksum_field.start], &bytes[checksum_field.end..]);
        let blanks = 8 * i64::from(b' ');
        let unsigned: i64 = before.iter().chain(after).map(|byte| i64::from(*byte)).sum();
        let signed = || -> i64 {
            let signed = before.iter().chain(after).map(|byte| i64::from(byte.cast_signed()));
            signed.sum()
        };
        let holds = claimed == unsigned + blanks || claimed == signed() + blanks;
        holds.then(|| header.clone())
    }
}

/// The kinds that name something without contents (a symlink, a device, a folder,
/// a pipe). Old writers left a size on some with no data behind it.
fn has_no_data(kind: tar::EntryType) -> bool {
    kind.is_symlink() || kind.is_character_special() || kind.is_block_special() || kind.is_dir() || kind.is_fifo()
}

/// The size field of `header`. One of nothing but NULs is 0, as `tar -x` has it: GNU
/// tar writes a label's so (`tar -V`).
fn data_size(header: &tar::Header) -> io::Result<u64> {
    if header.as_old().size == [0; 12] {
        return Ok(0);
    }
    let size = header.entry_size()?;
    field_number(&header.as_old().size, size).ok_or_else(|| damaged(Malformed))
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

/// The parser's side of its input: the faults it met, and what the headers of
/// the member it's at said.
pub(super) struct InputState {
    pub(super) faults: InputFaults,
    handover: Handover,
}

/// One member, and what its headers said that the entry doesn't know. ❗ Its name
/// and link name there are the header's own, and its data is what's stored.
pub(super) struct Member<'a> {
    pub(super) entry: tar::Entry<'a, TarInput>,
    /// The pax header's records.
    pub(super) records: PaxRecords,
    /// The map of a sparse file.
    pub(super) sparse: Option<SparseHeaders>,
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
        let Said { records, sparse, .. } = std::mem::take(&mut *self.handover.lock_ignore_poison());
        Some(Ok(Member { entry, records, sparse }))
    }

    /// Whether the last member was a hard link and what passed for its data the
    /// archive's end. Known once there's no next member.
    pub(super) fn ends_in_links_zeros(&self) -> bool {
        self.handover.lock_ignore_poison().is_end_after_zeros
    }

    /// Whether the stream stopped with no end marked. Known once there's no next member.
    pub(super) fn ends_unmarked(&self) -> bool {
        self.handover.lock_ignore_poison().is_end_unmarked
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
        may_be_end: false,
        metadata_left: MAX_MEMBER_METADATA_BYTES,
        records: PaxRecords::default(),
        global_size: None,
        is_pax: false,
        handover: Arc::clone(&handover),
    };
    Ok((tar::Archive::new(input), InputState { faults, handover }))
}
