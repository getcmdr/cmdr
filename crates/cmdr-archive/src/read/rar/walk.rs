//! The header walk: the one piece of the RAR parser that does I/O. It reads
//! through an [`ArchiveByteSource`] (local, or any parent volume's ranged read),
//! hands byte slices to the sans-IO header parser (`v5.rs` or `v4.rs`, picked by
//! signature), and skips each data area by its packed size, producing the
//! version-neutral [`Entry`] list. A multi-volume set's later parts are walked
//! in turn, each opened by name through the first part's source, a file split
//! across them merged into one entry of several segments. Headers come through
//! the walk's own read-ahead (`read_ahead.rs`), ❌ never a decorator on the
//! source.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use zeroize::Zeroizing;

use super::super::error::ArchiveError;
use super::super::link_target::LinkTarget;
use super::super::name::{SanitizedName, sanitize_entry_name};
use super::super::raw::{MAX_PATH_BYTES, PathBudget};
use super::super::source::ArchiveByteSource;
use super::super::zip_times::wall_clock_to_unix;
use super::checksum::Expected;
use super::crypto::{self, BLOCK, CipherKey, KeyRing};
use super::entry::{Encryption, Entry, Kind, Method, Segment};
use super::read_ahead::ReadAhead;
use super::v4;
use super::v5::{self, FileHeader, HFL_SPLIT_AFTER, HFL_SPLIT_BEFORE, HostOs, RedirectionKind};
use super::vint::{Step, corrupt, read_vint};
use super::volumes::{Naming, VolumeNames};
use crate::boundary::{RAR4_SIGNATURE, RAR5_SIGNATURE};
use crate::read::source::PartStamp;

/// What a walk found.
pub(super) struct Walked {
    pub entries: Vec<Entry>,
    /// Every part's file name, the first's included (one name for an archive
    /// that isn't a set), so a read can open the parts its segments sit in.
    pub volumes: Vec<String>,
    /// Each LATER part as the walk opened it, for the index cache to check
    /// before it trusts this parse again.
    pub later_parts: Vec<PartStamp>,
    /// Whether a part stops before its end, so files may have followed the last one.
    pub ends_early: bool,
}

/// What the walk calls the archive's parts and limits it to.
pub(super) struct Bounds<'a> {
    /// The first part's own file name, which the later parts' names come from
    /// (`volumes.rs`); empty when the caller didn't say, and then a set can't
    /// open its later parts.
    pub name: &'a str,
    /// File entries kept at most (`TooLarge` past it).
    pub max_entries: usize,
    /// Parts walked at most (`TooLarge` past it).
    pub max_volumes: usize,
}

#[cfg(test)]
impl Bounds<'static> {
    /// A single archive's walk (no name, so no later parts), keeping at most
    /// `max_entries` entries.
    pub(super) fn entries(max_entries: usize) -> Self {
        Self {
            name: "",
            max_entries,
            max_volumes: super::volumes::MAX_VOLUMES,
        }
    }
}

/// Walks every header of the archive in `source` and, when it's the first part
/// of a multi-volume set, of every later part, opened through
/// [`ArchiveByteSource::sibling`] by the names `bounds.name` generates. A part
/// that isn't there is `MissingVolume`: a later part holds the headers of the
/// files that start in it, so listing without it would silently drop them.
/// `zone` is the one RAR 4's DOS times (the writer's wall clock) are read in.
/// `password` opens a header-encrypted archive (`rar -hp`): without one it's
/// `Encrypted`, and a wrong one `WrongPassword`; every other archive ignores it.
pub(super) fn walk(
    source: &dyn ArchiveByteSource,
    bounds: &Bounds<'_>,
    zone: &TimeZone,
    password: Option<&str>,
) -> Result<Walked, ArchiveError> {
    // A listing has no consumer to leave; the ring caps what it can derive.
    let never = || false;
    let mut ring = password.map(|password| KeyRing::new(password, &never));
    let mut found = Collector::new(bounds.max_entries);
    let first = walk_volume(source, 0, None, &mut found, zone, ring.as_mut())?;
    let mut volumes = vec![bounds.name.to_string()];
    let mut later_parts = Vec::new();
    let mut end = first;
    let mut ends_early = first.early;
    while end.more {
        let at = volumes.len();
        if at >= bounds.max_volumes {
            return Err(ArchiveError::TooLarge(format!(
                "a RAR volume set of over {} parts",
                bounds.max_volumes
            )));
        }
        let name = VolumeNames::new(bounds.name, first.naming).name(at)?;
        let part = source
            .sibling(&name)?
            .ok_or_else(|| ArchiveError::MissingVolume(name.clone()))?;
        later_parts.push(PartStamp {
            name: name.clone(),
            size: part.size(),
            modified_nanos: part.modified_nanos(),
        });
        volumes.push(name);
        if let Some(ring) = ring.as_mut() {
            ring.begin_volume();
        }
        end = walk_volume(part.as_ref(), at, Some(first.version), &mut found, zone, ring.as_mut())?;
        ends_early |= end.early;
    }
    Ok(Walked {
        entries: found.done(),
        volumes,
        later_parts,
        ends_early,
    })
}

/// Which format a part is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    Rar5,
    Rar4,
}

/// How a part ended: whether another follows, and how the set names its parts
/// (only the first part's answer counts).
#[derive(Debug, Clone, Copy)]
struct VolumeEnd {
    version: Version,
    more: bool,
    /// It stops before its end, so files may have followed the last one.
    early: bool,
    naming: Naming,
}

/// Walks one part: the set's part `index` (0 for the file opened), whose
/// format must be `expect` for a later part. Its files join `found`, a file
/// continuing from the previous part extending the entry it continues.
fn walk_volume(
    source: &dyn ArchiveByteSource,
    index: usize,
    expect: Option<Version>,
    found: &mut Collector,
    zone: &TimeZone,
    ring: Option<&mut KeyRing<'_>>,
) -> Result<VolumeEnd, ArchiveError> {
    let mut window = ReadAhead::new(source);
    let signature = window.at(0, RAR5_SIGNATURE.len())?;
    let version = if signature.starts_with(RAR5_SIGNATURE) {
        Version::Rar5
    } else if signature.starts_with(RAR4_SIGNATURE) {
        Version::Rar4
    } else if index == 0 {
        return Err(ArchiveError::NotAnArchive);
    } else {
        return Err(corrupt("a part of the set that isn't a RAR"));
    };
    if expect.is_some_and(|expect| expect != version) {
        return Err(corrupt("a part of the set in another RAR version"));
    }
    match version {
        Version::Rar5 => walk_v5(&mut window, index, found, ring),
        Version::Rar4 => walk_v4(&mut window, index, found, zone, ring),
    }
}

/// How a header-encrypted archive's headers decrypt, and whether a password
/// check already proved the password (else the first decrypted header's CRC
/// decides).
struct HeaderKey {
    cipher: HeaderCipher,
    proven: bool,
}

enum HeaderCipher {
    /// RAR 5: one AES-256 key per volume, a fresh IV before every header.
    Rar5(Zeroizing<[u8; 32]>),
    /// RAR 4: a salt before every block, deriving that block's key and IV.
    Rar4,
}

/// RAR 5's archive encryption header, turned into the key every later header
/// decrypts with: `Unsupported` for a cipher we can't decrypt (❌ never a
/// prompt we couldn't use), `TooLarge` past the KDF cap, `Encrypted` with no
/// password, and `WrongPassword` when the header's password check says so.
fn rar5_header_key(enc: &v5::HeaderEncryption, ring: Option<&mut KeyRing<'_>>) -> Result<HeaderKey, ArchiveError> {
    if enc.version != 0 {
        return Err(ArchiveError::Unsupported(
            "a RAR 5 header cipher this reader doesn't know".to_string(),
        ));
    }
    crypto::check_rar5_cost(enc.kdf_count)?;
    let ring = ring.ok_or(ArchiveError::Encrypted)?;
    let keys = ring.rar5(&enc.salt, enc.kdf_count)?;
    let verdict = enc.check.and_then(|check| crypto::rar5_check_verdict(&check, keys));
    if verdict == Some(false) {
        return Err(ArchiveError::WrongPassword);
    }
    Ok(HeaderKey {
        cipher: HeaderCipher::Rar5(keys.key.clone()),
        proven: verdict == Some(true),
    })
}

/// The first header after the key took over failing to parse is a wrong
/// password (the decryption turned it into noise), unless a password check
/// already proved the password right.
fn first_decrypted(err: ArchiveError, key: &HeaderKey) -> ArchiveError {
    match err {
        ArchiveError::Corrupt(_) if !key.proven => ArchiveError::WrongPassword,
        other => other,
    }
}

/// Walks the RAR 5 part `index` of its set (0: the file opened).
fn walk_v5(
    window: &mut ReadAhead<'_>,
    index: usize,
    found: &mut Collector,
    mut ring: Option<&mut KeyRing<'_>>,
) -> Result<VolumeEnd, ArchiveError> {
    let size = window.size;
    let mut pos = v5::SIGNATURE_LEN;
    // `None` until the main header; then whether this part is one of a set.
    let mut volume: Option<bool> = None;
    let mut header_key: Option<HeaderKey> = None;
    // Without an end header (a truncated tail), only a file left split tells
    // that another part follows.
    let mut more = None;

    // A walk that reaches the end of the file without an end header still
    // lists what it read: RAR stops at the end header, but a truncated tail
    // only hurts the entries whose data it cut (they fail at read time).
    while pos < size {
        let header = match &header_key {
            None => read_header_at(window, pos, v5::HEADER_PREFIX_LEN, v5::read_header)?,
            Some(key) if volume.is_some() => read_encrypted_v5(window, pos, key)?,
            Some(key) => read_encrypted_v5(window, pos, key).map_err(|err| first_decrypted(err, key))?,
        };
        let data_start = pos + header.len as u64;
        let next = data_start
            .checked_add(header.data_size)
            .ok_or_else(|| corrupt("a data size past the end of any file"))?;

        if volume.is_none() {
            // RAR puts the main header right after the signature, or right
            // after the encryption header (one per part), which keys every
            // header after it.
            match header.body {
                v5::Body::Main(ref main) => {
                    check_v5_position(main, index)?;
                    volume = Some(main.volume);
                }
                v5::Body::Encryption(ref enc) if header_key.is_none() => {
                    header_key = Some(rar5_header_key(enc, ring.as_deref_mut())?);
                }
                _ => return Err(corrupt("no main header after the signature")),
            }
            pos = next;
            continue;
        }

        match header.body {
            v5::Body::Main(_) => return Err(corrupt("a second main header")),
            v5::Body::Encryption(_) => return Err(corrupt("an encryption header after the main header")),
            v5::Body::End { more_volumes } => {
                more = Some(more_volumes);
                break;
            }
            v5::Body::Service | v5::Body::Unknown => {}
            v5::Body::File(file) => {
                let split_after = header.flags & HFL_SPLIT_AFTER != 0;
                if header.flags & HFL_SPLIT_BEFORE != 0 {
                    let name = v5::decode_name(&file.name);
                    let part = Part {
                        volume: index,
                        offset: data_start,
                        len: header.data_size,
                        split_after,
                        checksums: file.checksums,
                        encryption: file.encryption.map(Encryption::Rar5),
                    };
                    found.continue_split(&name, file.unpacked_size, part)?;
                } else {
                    let entry = v5_entry(*file, index, data_start, header.data_size, split_after, found);
                    found.push(entry)?;
                }
            }
        }
        // Every header is at least seven bytes, so the walk always advances.
        pos = next;
    }
    let Some(volume) = volume else {
        return Err(corrupt("no main header after the signature"));
    };
    Ok(VolumeEnd {
        version: Version::Rar5,
        more: volume && more.unwrap_or_else(|| found.split_pending()),
        // Every RAR 5 part ends in its end header.
        early: more.is_none(),
        naming: Naming::Numbered,
    })
}

/// A RAR 5 part's main header must say where it sits: a set's later part
/// carries its position (`Corrupt` when that's not where the walk found it),
/// and one opened on its own refuses `Unsupported`: the files that start
/// before it are in parts the user didn't open.
fn check_v5_position(main: &v5::MainHeader, index: usize) -> Result<(), ArchiveError> {
    let recorded = if main.volume {
        main.volume_number.unwrap_or(0)
    } else {
        0
    };
    match index {
        0 if recorded > 0 => Err(later_volume()),
        0 => Ok(()),
        _ if main.volume && recorded == index as u64 => Ok(()),
        _ => Err(corrupt("a part of the set that says it sits elsewhere in it")),
    }
}

/// Walks the RAR 4 part `index` of its set (0: the file opened).
fn walk_v4(
    window: &mut ReadAhead<'_>,
    index: usize,
    found: &mut Collector,
    zone: &TimeZone,
    mut ring: Option<&mut KeyRing<'_>>,
) -> Result<VolumeEnd, ArchiveError> {
    let size = window.size;
    let mut pos = v4::SIGNATURE_LEN;
    // `None` until the main header, which must come first.
    let mut main_header: Option<v4::MainHeader> = None;
    // Main flag 0x80: every block after the main header is encrypted. RAR 4
    // has no password check, so the first decrypted block's CRC decides.
    let mut header_key: Option<HeaderKey> = None;
    let mut decrypted_any = false;
    let mut more = None;

    // As in RAR 5, a missing end block (libarchive's `rar_noeof`) still lists.
    while pos < size {
        let block = match (&header_key, ring.as_deref_mut()) {
            (Some(_), Some(ring)) if decrypted_any => read_encrypted_v4(window, pos, ring)?,
            (Some(key), Some(ring)) => read_encrypted_v4(window, pos, ring).map_err(|err| first_decrypted(err, key))?,
            _ => read_header_at(window, pos, v4::BLOCK_PREFIX_LEN, v4::read_block)?,
        };
        decrypted_any |= header_key.is_some();
        let data_start = pos + block.len as u64;
        let next = data_start
            .checked_add(block.data_size)
            .ok_or_else(|| corrupt("a data size past the end of any file"))?;

        let Some(main) = &main_header else {
            let v4::Body::Main(main) = block.body else {
                return Err(corrupt("no main header after the signature"));
            };
            // RAR 3.0 and later mark a set's first part; an older writer marks
            // none, so only a split file below can tell a later part opened
            // on its own.
            if index > 0 && (!main.volume || main.first_volume) {
                return Err(corrupt("a part of the set that says it isn't a later part"));
            }
            if main.encrypted_headers {
                // The salt before each block says which key: nothing to
                // derive until the first one.
                if ring.is_none() {
                    return Err(ArchiveError::Encrypted);
                }
                header_key = Some(HeaderKey {
                    cipher: HeaderCipher::Rar4,
                    proven: false,
                });
            }
            main_header = Some(main);
            pos = next;
            continue;
        };

        match block.body {
            v4::Body::Main(_) => return Err(corrupt("a second main header")),
            v4::Body::End(end) => {
                // The number, when recorded, counts from 0 at the first part.
                if end.volume_number.is_some_and(|number| usize::from(number) != index) {
                    return Err(corrupt("a part of the set that says it sits elsewhere in it"));
                }
                more = Some(end.next_volume);
                break;
            }
            v4::Body::Service | v4::Body::Skipped => {}
            v4::Body::File(file) => {
                if file.split_before && index == 0 {
                    return Err(if main.volume && !main.first_volume {
                        later_volume()
                    } else {
                        corrupt("a file continuing from a previous volume in the first one")
                    });
                }
                let split_after = file.split_after;
                if file.split_before {
                    let part = Part {
                        volume: index,
                        offset: data_start,
                        len: block.data_size,
                        split_after,
                        checksums: Expected {
                            crc32: Some(file.crc32),
                            blake2sp: None,
                        },
                        encryption: file.encryption,
                    };
                    found.continue_split(&file.name, Some(file.unpacked_size), part)?;
                } else {
                    let entry = v4_entry(*file, index, data_start, block.data_size, zone, found);
                    found.push(entry)?;
                }
            }
        }
        // `HEAD_SIZE` is at least seven bytes, so the walk always advances.
        pos = next;
    }
    let Some(main) = main_header else {
        return Err(corrupt("no main header after the signature"));
    };
    Ok(VolumeEnd {
        version: Version::Rar4,
        more: main.volume && more.unwrap_or_else(|| found.split_pending()),
        // RAR wrote no end block before 3.0, so only cut-off data tells.
        early: more.is_none() && pos > size,
        naming: if main.numbered_parts {
            Naming::Numbered
        } else {
            Naming::OldStyle
        },
    })
}

/// One part of a split file's data, as a continuation header describes it.
struct Part {
    volume: usize,
    offset: u64,
    len: u64,
    /// The data continues in the next part still.
    split_after: bool,
    /// The header's checksums: this part's packed bytes', unless it's the
    /// last part, whose are the whole file's.
    checksums: Expected,
    encryption: Option<Encryption>,
}

fn later_volume() -> ArchiveError {
    ArchiveError::Unsupported("a later RAR volume opened on its own".to_string())
}

/// Reads the RAR 5 header at `pos` in a header-encrypted archive: a 16-byte IV,
/// then the header AES-256-CBC encrypted and padded to a whole block. The
/// first block says the header's size, under the same three-byte cap as a
/// plain header, before the rest is read. The header's `len` is its length on
/// disk, so its data area starts right after.
fn read_encrypted_v5(window: &mut ReadAhead<'_>, pos: u64, key: &HeaderKey) -> Result<v5::Header, ArchiveError> {
    let HeaderCipher::Rar5(aes_key) = &key.cipher else {
        return Err(corrupt("a RAR 4 key on a RAR 5 header"));
    };
    let head = encrypted_bytes(window, pos, 2 * BLOCK)?;
    let iv: [u8; BLOCK] = head[..BLOCK].try_into().map_err(|_| corrupt("a truncated header IV"))?;
    let cipher = CipherKey::Aes256 {
        key: aes_key.clone(),
        iv,
    };
    let mut first = head[BLOCK..].to_vec();
    cipher.decryptor().decrypt(&mut first);
    let (size, size_len) =
        read_vint(&first[4..4 + 3])?.ok_or_else(|| corrupt("a header-size field longer than three bytes"))?;
    // Three vint bytes cap `size` below 2 MiB, so this can't overflow.
    let plain_len = 4 + size_len + size as usize;
    let header = decrypt_header(window, pos, BLOCK, plain_len, &cipher, v5::read_header)?;
    Ok(v5::Header {
        len: BLOCK + plain_len.next_multiple_of(BLOCK),
        ..header
    })
}

/// Reads the RAR 4 block at `pos` in a header-encrypted archive: an 8-byte
/// salt, then the block AES-128-CBC encrypted under the key and IV that salt
/// derives, padded to a whole block. `HEAD_SIZE` (a `u16`) bounds what's read.
/// The block's `len` is its length on disk.
fn read_encrypted_v4(window: &mut ReadAhead<'_>, pos: u64, ring: &mut KeyRing<'_>) -> Result<v4::Block, ArchiveError> {
    const SALT: usize = 8;
    let head = encrypted_bytes(window, pos, SALT + BLOCK)?;
    let salt: [u8; SALT] = head[..SALT]
        .try_into()
        .map_err(|_| corrupt("a truncated header salt"))?;
    let cipher = CipherKey::rar4(ring.rar4(&salt)?);
    let mut first = head[SALT..].to_vec();
    cipher.decryptor().decrypt(&mut first);
    let plain_len = usize::from(u16::from_le_bytes([first[5], first[6]]));
    if plain_len < v4::BLOCK_PREFIX_LEN {
        return Err(corrupt("a block too small to hold its header"));
    }
    let block = decrypt_header(window, pos, SALT, plain_len, &cipher, v4::read_block)?;
    Ok(v4::Block {
        len: SALT + plain_len.next_multiple_of(BLOCK),
        ..block
    })
}

/// The `need` bytes at `pos`, or `Corrupt`: an encrypted header cut off by the
/// end of the file.
fn encrypted_bytes(window: &mut ReadAhead<'_>, pos: u64, need: usize) -> Result<Vec<u8>, ArchiveError> {
    let bytes = window.at(pos, need)?;
    if bytes.len() < need {
        return Err(corrupt("an encrypted header running past the end of the file"));
    }
    Ok(bytes[..need].to_vec())
}

/// Decrypts the `plain_len`-byte header that starts `skip` bytes past `pos`
/// (after its IV or salt) and parses it with `parse`.
fn decrypt_header<T>(
    window: &mut ReadAhead<'_>,
    pos: u64,
    skip: usize,
    plain_len: usize,
    cipher: &CipherKey,
    parse: impl Fn(&[u8]) -> Result<Step<T>, ArchiveError>,
) -> Result<T, ArchiveError> {
    let mut plain = encrypted_bytes(window, pos, skip + plain_len.next_multiple_of(BLOCK))?.split_off(skip);
    cipher.decryptor().decrypt(&mut plain);
    window.served_header();
    match parse(&plain)? {
        Step::Done(header) => Ok(header),
        Step::Need(_) => Err(corrupt("an encrypted header longer than its size field")),
    }
}

/// Parses the header at `pos` with `parse`, fetching what it asks for, from
/// `prefix` bytes on.
fn read_header_at<T>(
    window: &mut ReadAhead<'_>,
    pos: u64,
    prefix: usize,
    parse: impl Fn(&[u8]) -> Result<Step<T>, ArchiveError>,
) -> Result<T, ArchiveError> {
    let mut need = prefix;
    loop {
        let size = window.size;
        let available = window.at(pos, need)?;
        // A source that ends before the size it reported (a file truncated
        // under us) can't serve more on a retry either.
        if (available.len() as u64) < (need as u64).min(size - pos) {
            return Err(corrupt("the file ended before its reported size"));
        }
        match parse(available)? {
            Step::Done(header) => {
                window.served_header();
                return Ok(header);
            }
            // Past the end of the file, asking again can't bring more bytes:
            // the header is cut off.
            Step::Need(more) if pos.saturating_add(more as u64) > size => {
                return Err(corrupt("a header running past the end of the file"));
            }
            Step::Need(more) => need = more,
        }
    }
}

/// The entries a walk keeps, with what later entries are judged against: the
/// latest entry under each sanitized name (for hard links) and whether a solid
/// group has started.
struct Collector {
    entries: Vec<Entry>,
    /// The latest entry under each sanitized name, so a hard link resolves to
    /// what its target name meant at that point in the archive.
    by_name: HashMap<String, usize>,
    /// The entry that opened the current solid group: the latest regular file
    /// without the solid bit.
    group_start: Option<usize>,
    max_entries: usize,
    paths: PathBudget,
}

impl Collector {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            by_name: HashMap::new(),
            group_start: None,
            max_entries,
            paths: PathBudget::new(MAX_PATH_BYTES),
        }
    }

    /// The solid group the next entry, of `kind`, belongs to (see
    /// `Entry::group_start`): a regular file without the solid bit opens one, a
    /// solid one continues the current one (`None` when there's none to
    /// continue). Entries with no data (directories, links) neither open nor
    /// break a run, and belong to none.
    fn group_start(&mut self, kind: Kind, solid: bool) -> Option<usize> {
        if kind != Kind::File {
            return None;
        }
        if !solid {
            self.group_start = Some(self.entries.len());
        }
        self.group_start
    }

    fn push(&mut self, entry: Entry) -> Result<(), ArchiveError> {
        // A split file's continuation is the next file header RAR writes.
        if self.split_pending() {
            return Err(corrupt("a file split into the next part that never continues there"));
        }
        self.paths.take(entry.name.len())?;
        if let SanitizedName::Accepted(path) = sanitize_entry_name(&entry.name) {
            self.by_name.insert(path, self.entries.len());
        }
        self.entries.push(entry);
        if self.entries.len() > self.max_entries {
            return Err(ArchiveError::TooManyItems { max: self.max_entries });
        }
        Ok(())
    }

    /// A hard link's or file copy's target: the latest EARLIER entry under the
    /// sanitized target name, and only when that's a regular file (not a
    /// directory, not itself a link, so links never chain or cycle). `None`
    /// reads as `Corrupt`.
    fn resolve_link(&self, target: &[u8]) -> Option<usize> {
        let SanitizedName::Accepted(path) = sanitize_entry_name(&v5::decode_name(target)) else {
            return None;
        };
        let index = *self.by_name.get(&path)?;
        (self.entries.get(index)?.kind == Kind::File).then_some(index)
    }

    /// Whether the last entry's data continues in the next part.
    fn split_pending(&self) -> bool {
        self.entries.last().is_some_and(|entry| entry.split_after)
    }

    /// Extends the split file the previous part ended with by `part`, the
    /// continuation header in this part (its `name`, `size`, and checksums).
    /// The continuation must match what it continues: the same name, the same
    /// unpacked size, and a previous part that said the data goes on, else
    /// `Corrupt`. Every part's checksums but the last's cover that part's
    /// packed bytes, so the previous header's move onto its segment and this
    /// one's become the file's.
    fn continue_split(&mut self, name: &str, size: Option<u64>, part: Part) -> Result<(), ArchiveError> {
        let entry = self
            .entries
            .last_mut()
            .filter(|entry| entry.split_after)
            .ok_or_else(|| corrupt("a file continuing from a part that didn't leave one split"))?;
        // One stream encrypted once: the same cipher, salt, and IV in every
        // part's header. Only the flags move on (RAR 5 sets "tweaked
        // checksums" in the last part alone, whose checksum is the file's).
        let same_cipher = match (&entry.encryption, &part.encryption) {
            (None, None) => true,
            (Some(Encryption::Rar5(was)), Some(Encryption::Rar5(now))) => {
                (was.version, was.kdf_count, was.salt, was.iv) == (now.version, now.kdf_count, now.salt, now.iv)
            }
            (Some(was @ Encryption::Rar4 { .. }), Some(now)) => was == now,
            _ => false,
        };
        if entry.name != name || entry.size != size || !same_cipher {
            return Err(corrupt(
                "a continuation header that doesn't match the file it continues",
            ));
        }
        entry.packed_size = entry
            .packed_size
            .checked_add(part.len)
            .ok_or_else(|| corrupt("a split file whose sizes overflow"))?;
        if let Some(last) = entry.segments.last_mut() {
            last.packed = Some(entry.checksums);
        }
        entry.segments.push(Segment {
            volume: part.volume,
            offset: part.offset,
            len: part.len,
            packed: None,
        });
        entry.checksums = part.checksums;
        entry.encryption = part.encryption;
        entry.split_after = part.split_after;
        Ok(())
    }

    fn done(self) -> Vec<Entry> {
        self.entries
    }
}

/// Turns a RAR 5 file header into a version-neutral entry.
fn v5_entry(
    file: FileHeader,
    volume: usize,
    data_start: u64,
    data_size: u64,
    split_after: bool,
    found: &mut Collector,
) -> Entry {
    let kind = match &file.redirection {
        Some(link) => match link.kind {
            RedirectionKind::Symlink | RedirectionKind::WindowsLink => Kind::Symlink,
            RedirectionKind::HardLink => Kind::HardLink(found.resolve_link(&link.target)),
        },
        None if file.is_dir => Kind::Dir,
        None => Kind::File,
    };
    let link_target = file.redirection.as_ref().and_then(|link| match link.kind {
        RedirectionKind::Symlink => Some(LinkTarget::of_bytes(&link.target)),
        RedirectionKind::WindowsLink => Some(windows_target(&link.target)),
        RedirectionKind::HardLink => None,
    });
    // Only a Unix host records POSIX permission bits; setuid, setgid, and
    // sticky never travel out of an untrusted archive.
    let mode = match file.host_os {
        HostOs::Unix => Some((file.attributes & 0o777) as u32).filter(|bits| *bits != 0),
        HostOs::Windows | HostOs::Other(_) => None,
    };
    Entry {
        name: v5::decode_name(&file.name),
        kind,
        link_target,
        size: file.unpacked_size,
        segments: vec![Segment::first(volume, data_start, data_size)],
        packed_size: data_size,
        method: if file.compression.method() == 0 {
            Method::Stored
        } else {
            Method::Rar5(file.compression.info)
        },
        group_start: found.group_start(kind, file.compression.solid()),
        encryption: file.encryption.map(Encryption::Rar5),
        split_after,
        checksums: file.checksums,
        modified: file.mtime,
        mode,
    }
}

/// The target of a link made on Windows: a relative one with `/` for its `\`, as every
/// system reads. One that starts at a root (`C:\x`, `\x`, a junction's `\??\C:\x`)
/// names a place on that PC and nowhere else, so it's unreadable, ❌ never a link to
/// a file called `C:\x`.
fn windows_target(target: &[u8]) -> LinkTarget {
    let from_a_root = target.first().is_some_and(|byte| matches!(byte, b'\\' | b'/')) || target.get(1) == Some(&b':');
    if from_a_root {
        return LinkTarget::Unreadable;
    }
    let slashed: Vec<u8> = target
        .iter()
        .map(|byte| if *byte == b'\\' { b'/' } else { *byte })
        .collect();
    LinkTarget::of_bytes(&slashed)
}

/// Turns a RAR 4 file header into a version-neutral entry, reading its DOS time
/// as a wall clock in `zone`.
fn v4_entry(
    file: v4::FileHeader,
    volume: usize,
    data_start: u64,
    data_size: u64,
    zone: &TimeZone,
    found: &mut Collector,
) -> Entry {
    let kind = match file.kind {
        v4::FileKind::File => Kind::File,
        v4::FileKind::Dir => Kind::Dir,
        v4::FileKind::Symlink => Kind::Symlink,
    };
    Entry {
        name: file.name,
        kind,
        // Its data is the target, which `rar` never compresses.
        link_target: (kind == Kind::Symlink).then_some(if file.stored {
            LinkTarget::InData
        } else {
            LinkTarget::Unreadable
        }),
        size: Some(file.unpacked_size),
        segments: vec![Segment::first(volume, data_start, data_size)],
        packed_size: data_size,
        method: if file.stored {
            Method::Stored
        } else {
            Method::Rar4 { unp_ver: file.unp_ver }
        },
        group_start: found.group_start(kind, file.solid),
        encryption: file.encryption,
        split_after: file.split_after,
        checksums: Expected {
            crc32: Some(file.crc32),
            blake2sp: None,
        },
        modified: file.mtime.and_then(|wall| wall_clock_to_unix(wall, zone)),
        mode: file.mode,
    }
}
