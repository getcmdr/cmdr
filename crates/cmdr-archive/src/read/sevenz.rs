//! The 7z format (read-only): parse the header metadata into the shared tree
//! without decompressing, then stream one entry at a time.
//!
//! 7z keeps a metadata header (at the END of the file, like zip's central
//! directory) listing every entry with its size, so the INDEX is built from
//! metadata alone — no decompression, one header read. Extraction is SEQUENTIAL:
//! entries live in compression blocks ("folders"), and a solid block concatenates
//! several entries into one stream, so reaching a target entry decodes the block
//! prefix in front of it. `sevenz-rust2` drives that decode; we stop at the
//! target ([`super::format::ArchiveFormat::is_sequential`] is `true` for 7z).
//!
//! Encryption: a password-protected 7z decrypts with the `aes256` feature (the
//! `AES256_SHA256` coder). `sevenz-rust2` wants the password at
//! `ArchiveReader::new` time, so a per-archive password is threaded through
//! [`parse`] AND every re-open ([`SevenZStore::open_read`] → [`stream_entry`],
//! [`stream_subtree`]). Two encryption shapes: CONTENT-encrypted (`7z -mhe=off`,
//! plaintext header) lists with no password and needs one only to extract;
//! HEADER-encrypted (`7z -mhe=on`) needs the password to even read the metadata,
//! so `parse` fails without one. [`map_sevenz_err`] maps the missing/wrong password
//! to the typed [`ArchiveError::Encrypted`] / [`ArchiveError::WrongPassword`] the
//! volume layer surfaces as a prompt, at both open and decode time.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use sevenz_rust2::{ArchiveReader, EncoderMethod, EntryDecision, Password};

use super::error::ArchiveError;
use super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::link_target::LinkTarget;
use super::raw::{MAX_PATH_BYTES, MAX_TREE_NODES, PathBudget, RawEntry, held_name};
use super::reader::{ArchiveEntryReader, discard, pump_chunks, pump_read};
use super::source::{ArchiveByteSource, SourceReader};

/// The memory reading a 7z's header may take, in KiB, everything parsed from it
/// included: `sevenz-rust2` checks it before it allocates, and refuses past it
/// (`TooLarge`). A header is usually compressed itself, so its names have no
/// bound in the file's size.
///
/// 1 GiB is about what [`MAX_TREE_NODES`] files need, so an ordinary archive meets
/// that limit first, and one of long paths this one (Compress checks both): a file
/// with a 125-byte path takes some 545 bytes in a solid archive (its path counts three times: UTF-16 in the header, then decoded) and
/// some 820 in one that isn't, which reaches this limit at 1.3 million files
/// (7-Zip 7z archives of 20,000 files, sevenz-rust2 0.28.0, 2026-12-23).
///
/// While a compressed header decodes, its dictionary is checked against the same
/// number apart, so a crafted one can take up to twice this before it's refused.
///
/// A read re-opens the archive under [`CONTENT_MEMORY_LIMIT_KIB`], which is past this one.
pub(super) const HEADER_MEMORY_LIMIT_KIB: usize = 1024 * 1024;

/// How much memory (KiB) the dictionaries one file of a 7z decodes with may take together. Past
/// it the archive still lists, and the file is refused typed (`TooLarge`) before any of it is
/// allocated. The archive names the size, up to 4 GiB for each coder of a block.
///
/// 1 GiB opens every archive but the most extreme settings make, and the 4 MiB on top are for what
/// comes with a dictionary of exactly that: the decoder's own buffers, and the two 1 MiB
/// dictionaries 7-Zip puts beside the main one in a block of programs (BCJ2). What a dictionary
/// really costs: `DETAILS.md` § "Resource caps".
pub(super) const CONTENT_MEMORY_LIMIT_KIB: usize = HEADER_MEMORY_LIMIT_KIB + 4 * 1024;

/// The 7z entry store: each readable path's index in the 7z's own entry list,
/// the entry the tree kept for it (the later of two duplicates). A read re-opens
/// the archive over a fresh byte source and decodes to that entry.
pub(super) struct SevenZStore {
    members: HashMap<Arc<str>, usize>,
    /// [`CONTENT_MEMORY_LIMIT_KIB`], a field so a test can scale it.
    content_limit_kib: usize,
}

impl SevenZStore {
    pub(super) fn new(_meta: (), members: HashMap<Arc<str>, usize>) -> Self {
        Self {
            members,
            content_limit_kib: CONTENT_MEMORY_LIMIT_KIB,
        }
    }

    #[cfg(test)]
    pub(super) fn with_content_limit(mut self, limit_kib: usize) -> Self {
        self.content_limit_kib = limit_kib;
        self
    }

    /// `inner`'s entry index: 7z hands each file with data the next substream
    /// of its block, in entry order, so the index is the decode order.
    pub(super) fn stream_position(&self, inner: &str) -> Option<usize> {
        self.members.get(inner).copied()
    }

    /// The one-pass producer for `wanted` (sanitized path → member), matched to
    /// the entry the tree kept for each path, run on `runtime`'s blocking pool.
    /// Detached: it ends when the consumer drops.
    pub(super) fn spawn_subtree_extract(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        wanted: HashMap<String, SubtreeMember>,
        password: Option<&str>,
        tx: SubtreeTx,
        runtime: &Runtime,
    ) {
        let members: Result<Vec<(usize, SubtreeMember)>, ArchiveError> = wanted
            .into_iter()
            .map(|(path, member)| match self.members.get(path.as_str()) {
                Some(index) => Ok((*index, member)),
                None => Err(ArchiveError::NotFound(path)),
            })
            .collect();
        let password = password.map(str::to_owned);
        let limit_kib = self.content_limit_kib;
        drop(runtime.spawn_blocking(move || match members {
            Ok(members) => stream_subtree(source, members, password.as_deref(), limit_kib, &tx),
            Err(err) => tx.send_err(err),
        }));
    }

    /// Opens a streaming reader for the file at `inner` by decoding its block up
    /// to the entry. O(block prefix) for a solid archive. `total` is the tree's
    /// uncompressed size (for progress); the reader streams exactly what 7z yields.
    /// `password` decrypts a content-encrypted 7z (ignored for a plaintext one).
    pub(super) fn open_read(
        &self,
        inner: &str,
        total: u64,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let index = *self
            .members
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let target = inner.to_string();
        let password = password.map(str::to_owned);
        let limit_kib = self.content_limit_kib;
        Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
            stream_entry(source, index, &target, password.as_deref(), limit_kib, &tx);
        }))
    }
}

/// Turns an optional password string into the `sevenz-rust2` [`Password`]
/// (`None` ⇒ empty, which reads a plaintext archive and makes an encrypted one
/// report `PasswordRequired` — mapped to [`ArchiveError::Encrypted`]).
fn to_password(password: Option<&str>) -> Password {
    password.map(Password::new).unwrap_or_else(Password::empty)
}

/// Parses the 7z header into the format-neutral entry list. Metadata only — no
/// block is decompressed here. `password` is needed only for a HEADER-encrypted
/// 7z (`-mhe=on`), whose metadata is itself encrypted; a content-encrypted or
/// plaintext archive parses with `None`.
pub(super) fn parse(
    source: Arc<dyn ArchiveByteSource>,
    password: Option<&str>,
) -> Result<(Vec<(RawEntry, usize)>, ()), ArchiveError> {
    parse_within(source, password, HEADER_MEMORY_LIMIT_KIB)
}

/// [`parse`] with the header's memory limit spelled out, so a test can scale it.
pub(super) fn parse_within(
    source: Arc<dyn ArchiveByteSource>,
    password: Option<&str>,
    header_limit_kib: usize,
) -> Result<(Vec<(RawEntry, usize)>, ()), ArchiveError> {
    let reader = SourceReader::new(source);
    let archive = ArchiveReader::new_with_memory_limit(reader, to_password(password), header_limit_kib)
        .map_err(|e| map_sevenz_err_pw(e, password.is_some()))?;
    let archive = archive.archive();

    // Each entry's handle is its index in the 7z's entry list, so a read finds
    // exactly the entry the tree kept, even under a duplicated name.
    let mut out: Vec<(RawEntry, usize)> = Vec::with_capacity(archive.files.len());
    let mut paths = PathBudget::new(MAX_PATH_BYTES);
    for (file_index, entry) in archive.files.iter().enumerate() {
        let is_dir = entry.is_directory();
        // Encryption in 7z is a property of the entry's compression block (an
        // `AES256_SHA256` coder in its chain), not of the entry; an entry with no
        // data (a directory, an empty file) has no block and nothing to decrypt.
        let encrypted = archive
            .stream_map
            .file_block_index
            .get(file_index)
            .copied()
            .flatten()
            .and_then(|block| archive.blocks.get(block))
            .is_some_and(|block| {
                block
                    .coders
                    .iter()
                    .any(|coder| coder.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
            });
        let name = held_name(entry.name());
        paths.take(name.len())?;
        out.push((
            RawEntry {
                name: name.to_string(),
                is_dir,
                link: (!is_dir && is_unix_link(entry)).then_some(LinkTarget::InData),
                size: Some(if is_dir { 0 } else { entry.size() }),
                compressed_size: if is_dir { 0 } else { entry.size() },
                modified: unix_seconds(entry),
                encrypted,
                mode: recorded_permission_bits(entry),
                xattrs: Vec::new(),
                sidecar_xattrs: None,
            },
            file_index,
        ));
        if out.len() > MAX_TREE_NODES {
            return Err(ArchiveError::TooManyItems { max: MAX_TREE_NODES });
        }
    }

    Ok((out, ()))
}

/// How many entries the 7z lists, with `memory_kib` for reading its header and no other limit
/// (`count.rs`, which says when that's all right).
pub(super) fn count_entries(
    source: Arc<dyn ArchiveByteSource>,
    password: Option<&str>,
    memory_kib: usize,
) -> Result<u64, ArchiveError> {
    let reader = SourceReader::new(source);
    let archive = ArchiveReader::new_with_memory_limit(reader, to_password(password), memory_kib)
        .map_err(|e| map_sevenz_err_pw(e, password.is_some()))?;
    Ok(archive.archive().files.len() as u64)
}

/// FILE_ATTRIBUTE_UNIX_EXTENSION: p7zip's marker in the Windows attribute word
/// saying the high 16 bits hold a unix `st_mode`. Set by p7zip and by every 7z
/// writer that follows it; absent from an archive written on Windows, which
/// records no mode at all (verified against the p7zip source's
/// `FILE_ATTRIBUTE_UNIX_EXTENSION`, 2026-09-05).
const UNIX_EXTENSION_ATTRIBUTE: u32 = 0x8000;

/// The POSIX permission bits this entry recorded, or `None` when it recorded
/// none.
///
/// 7z has no mode field of its own: a unix mode rides the high half of the
/// Windows attribute word, flagged by [`UNIX_EXTENSION_ATTRIBUTE`]. Without that
/// flag the low half is a DOS attribute set that says nothing about
/// permissions, so the answer is `None` rather than a plausible default.
///
/// Only the low nine bits travel. setuid, setgid, and sticky are dropped on
/// purpose: an archive is untrusted input.
fn recorded_permission_bits(entry: &sevenz_rust2::ArchiveEntry) -> Option<u32> {
    let attributes = entry.windows_attributes();
    if attributes & UNIX_EXTENSION_ATTRIBUTE == 0 {
        return None;
    }
    let bits = (attributes >> 16) & 0o777;
    (bits != 0).then_some(bits)
}

/// Whether the unix mode in the attributes says symlink, which is how p7zip and
/// 7-Zip's `-snl` keep one, its target being the data (UTF-8). ❗ Not Windows'
/// reparse-point attribute: a file kept online by a cloud drive wears it too, and
/// its data is the file.
fn is_unix_link(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    const S_IFMT: u32 = 0o170_000;
    const S_IFLNK: u32 = 0o120_000;
    let attributes = entry.windows_attributes();
    attributes & UNIX_EXTENSION_ATTRIBUTE != 0 && (attributes >> 16) & S_IFMT == S_IFLNK
}

/// Best-effort last-modified time as Unix seconds, or `None` when the entry
/// carries no timestamp (a zero/absent `NtTime` is the 1601 epoch, before Unix
/// time, so it maps to `None`).
fn unix_seconds(entry: &sevenz_rust2::ArchiveEntry) -> Option<i64> {
    let system: std::time::SystemTime = entry.last_modified_date().into();
    system
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// Where the 7z's entry at `index` lives in memory, the key its iteration
/// callback is matched on (see [`entry_address`]). `None` past the entry list.
fn address_of(archive: &ArchiveReader<SourceReader>, index: usize) -> Option<usize> {
    archive.archive().files.get(index).map(entry_address)
}

/// Identifies the entry a `for_each_entries_with_decision` callback is visiting.
/// Names can't: the tree keeps the LATER of two same-named entries, so a name
/// match would serve the first. The callback gets a reference into the
/// archive's own entry list (verified on sevenz-rust2 0.25.0 by reading
/// `BlockDecoder::for_each_entries_with_decision` and the empty-file loop,
/// 2026-11-28), so its address says which entry it is; recheck on a bump. If a
/// version ever handed out copies, nothing would match and the read would fail
/// typed (`NotFound`, or the copy engine's missing-member check), never serve the
/// wrong entry.
fn entry_address(entry: &sevenz_rust2::ArchiveEntry) -> usize {
    std::ptr::from_ref(entry).addr()
}

/// Opens the 7z to decode its entries up to the one at `last_index`, within `limit_kib` of memory.
///
/// ❗ Always with a limit: without one the crate decodes LZMA2 on every core, each holding a whole
/// independent stretch of the output, which the archive sizes and which in an ordinary solid one is
/// all of it. With one, a single thread keeps the dictionary and nothing else.
///
/// # Errors
///
/// `TooLarge` when a block on the way needs more, before any of it is allocated.
fn open_for_content(
    source: Arc<dyn ArchiveByteSource>,
    password: Option<&str>,
    last_index: usize,
    limit_kib: usize,
) -> Result<ArchiveReader<SourceReader>, ArchiveError> {
    let reader = SourceReader::new(source);
    let reader = ArchiveReader::new_with_memory_limit(reader, to_password(password), limit_kib)
        .map_err(|err| map_sevenz_err_pw(err, password.is_some()))?;
    let archive = reader.archive();
    // The crate holds each dictionary to the limit, and a block's together only to four times it.
    // Every block before the file's is decoded too, to get to it.
    if let Some(Some(last_block)) = archive.stream_map.file_block_index.get(last_index) {
        for block in archive.blocks.iter().take(last_block + 1) {
            let needed_kib = dictionaries_kib(block);
            if needed_kib > limit_kib as u64 {
                return Err(ArchiveError::TooLarge(format!(
                    "a 7z block needs {needed_kib} KiB of dictionaries, over the limit of {limit_kib} KiB"
                )));
            }
        }
    }
    Ok(reader)
}

/// What the dictionaries of `block`'s decoders take together, which are all alive at once.
fn dictionaries_kib(block: &sevenz_rust2::Block) -> u64 {
    let coders = block.coders.iter().enumerate();
    coders
        .map(|(index, coder)| dictionary_bytes(coder, block.get_unpack_size_at_index(index)).div_ceil(1024))
        .sum()
}

/// The dictionary, or for PPMd the model, `coder` decodes `unpacked` bytes with. An LZMA window
/// grows with the output, so it never passes that. Zero for a coder without one, and for one whose
/// properties the crate refuses anyway.
fn dictionary_bytes(coder: &sevenz_rust2::Coder, unpacked: u64) -> u64 {
    let properties = coder.properties();
    // One byte of settings, then the size.
    let named = || match properties {
        [_, a, b, c, d, ..] => u64::from(u32::from_le_bytes([*a, *b, *c, *d])),
        _ => 0,
    };
    match coder.encoder_method_id() {
        EncoderMethod::ID_LZMA => named().min(unpacked),
        EncoderMethod::ID_LZMA2 => properties
            .first()
            .map_or(0, |bits| lzma2_dictionary(*bits))
            .min(unpacked),
        EncoderMethod::ID_PPMD => named(),
        _ => 0,
    }
}

/// The dictionary LZMA2's one property byte names: 2 or 3 times a power of two up to 3 GiB, then
/// 4 GiB. Zero for a byte that names none.
pub(super) fn lzma2_dictionary(bits: u8) -> u64 {
    match bits {
        0..=39 => (2 | u64::from(bits & 1)) << (bits / 2 + 11),
        40 => 1 << 32,
        _ => 0,
    }
}

/// Decodes to the entry at `index` in the 7z's own entry list (the one the tree
/// kept for its path) and streams its bytes. `password` decrypts a
/// content-encrypted archive.
fn stream_entry(
    source: Arc<dyn ArchiveByteSource>,
    index: usize,
    target: &str,
    password: Option<&str>,
    limit_kib: usize,
    tx: &super::reader::ChunkTx,
) {
    let had_password = password.is_some();
    let mut archive = match open_for_content(source, password, index, limit_kib) {
        Ok(archive) => archive,
        Err(err) => return tx.send_err(err),
    };
    let Some(wanted) = address_of(&archive, index) else {
        return tx.send_err(ArchiveError::NotFound(target.to_string()));
    };

    let mut streamed = false;
    let mut cancelled = false;
    let result = archive.for_each_entries_with_decision(
        |entry: &sevenz_rust2::ArchiveEntry, entry_reader: &mut dyn std::io::Read| {
            if entry_address(entry) == wanted {
                pump_read(entry_reader, tx, None, |io| map_stream_err(io, had_password));
                streamed = true;
                // The target is delivered: don't decode the rest. (`SkipBlock`
                // would go on to every later block.)
                return Ok(EntryDecision::Stop);
            }
            // In a SOLID block the entries share one decode stream, so an earlier
            // entry must be fully consumed to advance the stream to the target
            // (skipping without reading desyncs the decoder — a checksum failure).
            if discard(entry_reader, || tx.is_closed())? {
                Ok(EntryDecision::Continue)
            } else {
                cancelled = true;
                Ok(EntryDecision::Stop)
            }
        },
    );

    match result {
        Ok(()) if streamed || cancelled => {}
        Ok(()) => tx.send_err(ArchiveError::NotFound(target.to_string())),
        Err(err) => tx.send_err(map_sevenz_err_pw(err, had_password)),
    }
}

/// One-pass subtree extract: decode the 7z stream ONCE and stream every member
/// in `wanted` (each paired with the entry index the tree kept for its path) in
/// archive order. 7z is natively single-pass via `for_each_entries_with_decision`;
/// a member not wanted is still read and dropped so the SOLID-block decoder
/// advances to the next member (skipping without reading desyncs it). Stops once
/// every wanted file is delivered, so a subtree near the front doesn't decode
/// trailing blocks.
fn stream_subtree(
    source: Arc<dyn ArchiveByteSource>,
    wanted: Vec<(usize, SubtreeMember)>,
    password: Option<&str>,
    limit_kib: usize,
    tx: &SubtreeTx,
) {
    let Some(last_index) = wanted.iter().map(|(index, _)| *index).max() else {
        return;
    };
    let had_password = password.is_some();
    let mut archive = match open_for_content(source, password, last_index, limit_kib) {
        Ok(archive) => archive,
        Err(err) => return tx.send_err(err),
    };
    let mut by_address = HashMap::with_capacity(wanted.len());
    for (index, member) in wanted {
        match address_of(&archive, index) {
            Some(address) => by_address.insert(address, member),
            None => return tx.send_err(ArchiveError::NotFound(member.inner_path)),
        };
    }
    let mut wanted = by_address;

    // A send-side failure (consumer dropped) or a byte-source read error caught
    // inside the closure; carried out so the outer match doesn't re-report the
    // `for_each_entries` `Ok(false)` early-stop as an error.
    let mut caught: Option<ArchiveError> = None;
    // `Stop`, never `SkipBlock`: that only abandons the current block and goes on
    // decoding every later one.
    let result = archive.for_each_entries_with_decision(
        |entry: &sevenz_rust2::ArchiveEntry, entry_reader: &mut dyn std::io::Read| {
            // `remove`, so nothing is served twice. A quarantined entry is never
            // wanted (it isn't in the tree).
            let Some(member) = wanted.remove(&entry_address(entry)) else {
                // Not wanted, but a solid block shares one stream, so it must be
                // consumed to advance the decoder to the next member, pulsing
                // per dropped chunk (which is also the cancel check).
                return Ok(if discard(entry_reader, || !tx.pulse())? {
                    EntryDecision::Continue
                } else {
                    EntryDecision::Stop
                });
            };
            if !tx.send_member(member) {
                return Ok(EntryDecision::Stop); // consumer gone: stop decoding
            }
            // The 7z entry reader yields exactly the entry's bytes (no limit),
            // and checks its CRC on the read that finds its end, so the end
            // frame goes out after that verdict.
            if let Err(err) = pump_chunks(
                &mut *entry_reader,
                None,
                |chunk| tx.send_chunk(chunk),
                |io| map_stream_err(io, had_password),
            ) {
                caught = Some(err);
                return Ok(EntryDecision::Stop);
            }
            let going = match tx.delivery() {
                Delivery::Gone => false,
                Delivery::Released if wanted.is_empty() => false,
                // Let go of mid-member: its rest still advances the decoder.
                Delivery::Released => discard(entry_reader, || !tx.pulse())?,
                Delivery::Whole => tx.send_end(),
            };
            // Early stop once the whole subtree is delivered (or the consumer
            // left mid-member, which the next send would only find out later).
            Ok(if !going || wanted.is_empty() || tx.is_closed() {
                EntryDecision::Stop
            } else {
                EntryDecision::Continue
            })
        },
    );

    if let Some(err) = caught {
        return tx.send_err(err);
    }
    if let Err(err) = result {
        tx.send_err(map_sevenz_err_pw(err, had_password));
    }
}

/// Reclassifies a decode error when a password WAS supplied. 7z AES stores no
/// password-verification value (unlike zip AES), so a wrong password isn't caught
/// up front: it decrypts to garbage that first fails a downstream integrity check
/// (`ChecksumVerificationFailed`, or `MaybeBadPassword` where the crate detects
/// it), or, in the coder chain `7z a -p` makes (LZMA2 under AES), the LZMA2
/// decoder's own refusal of the garbage ([`is_garbage`]). That's indistinguishable at the
/// crypto layer from genuine corruption — but when the user just supplied a
/// password, it's overwhelmingly a wrong one, so surface the typed
/// [`ArchiveError::WrongPassword`] re-prompt rather than a "damaged archive". With
/// no password supplied, these stay corruption ([`map_sevenz_err`]).
fn map_sevenz_err_pw(err: sevenz_rust2::Error, had_password: bool) -> ArchiveError {
    use sevenz_rust2::Error as E;
    if had_password
        && match &err {
            E::ChecksumVerificationFailed | E::MaybeBadPassword(_) => true,
            // Only the decoder's refusal: this path also sees the header parse, where a
            // short read is the byte source's own (a truncated file, a dropped share).
            E::Io(io, _) => is_garbage(io),
            _ => false,
        }
    {
        return ArchiveError::WrongPassword;
    }
    map_sevenz_err(err)
}

/// How `lzma-rust2` refuses garbage MID-STREAM, which is what a WRONG key decrypts
/// an LZMA2 stream under AES to: a bad chunk ([`is_garbage`]), or a chunk header
/// claiming more bytes than the decrypted pack holds (`read_exact`'s
/// `UnexpectedEof`). Asked only on the decode stream, after `parse` already read
/// the header at the archive's END, so the pack bytes are on disk; and only when a
/// password was supplied. A byte source that answers a failed read with a short one
/// instead of an error would read the same way.
fn garbage_after_decrypt(error: &std::io::Error) -> bool {
    is_garbage(error) || error.kind() == std::io::ErrorKind::UnexpectedEof
}

/// Whether a decoder refused the bytes themselves. `lzma-rust2`'s LZMA2 reader calls most of its
/// refusals `InvalidInput` and the rest `InvalidData` (read in 0.26.1, `lzma2_reader.rs`,
/// 2026-12-25; recheck on a bump). With an errno it's the system's word about a read.
fn is_garbage(error: &std::io::Error) -> bool {
    error.raw_os_error().is_none()
        && matches!(
            error.kind(),
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput
        )
}

/// The [`pump_chunks`] error classifier for the 7z stream. A decode read error
/// wraps `sevenz-rust2`'s typed error (`io::Error::other(Error::…)`); recover the
/// wrapped value and route it through [`map_sevenz_err_pw`], so a wrong-password
/// integrity failure mid-stream is typed `WrongPassword` instead of a generic
/// `Io`. Classifies by the recovered ENUM variant, never message text; a
/// non-sevenz io error keeps the plain io classification.
///
/// Under a supplied password, the LZMA2 decoder's refusal of what a wrong AES key
/// decrypted to ([`garbage_after_decrypt`]) is `WrongPassword` too; any other io
/// error keeps its plain classification.
fn map_stream_err(err: std::io::Error, had_password: bool) -> ArchiveError {
    match err.downcast::<sevenz_rust2::Error>() {
        Ok(sevenz_err) => map_sevenz_err_pw(sevenz_err, had_password),
        Err(io_err) if had_password && garbage_after_decrypt(&io_err) => ArchiveError::WrongPassword,
        Err(io_err) => ArchiveError::from(io_err),
    }
}

/// Maps a `sevenz-rust2` error to a typed [`ArchiveError`], classifying by enum
/// variant (never message text).
///
/// The load-bearing case is encryption (`aes256` ON). A password-protected 7z
/// surfaces two typed password signals:
///
/// - `PasswordRequired` ⇒ [`ArchiveError::Encrypted`] — no password supplied for
///   an encrypted archive (header-encrypted at `ArchiveReader::new`, content-
///   encrypted at decode). Maps to `VolumeError::NeedsPassword`, the prompt.
/// - `MaybeBadPassword` ⇒ [`ArchiveError::WrongPassword`] — a supplied password
///   decrypted to bytes that failed their integrity check. Maps to the "that
///   password didn't work" re-prompt.
///
/// A still-unsupported coder (`aes256` genuinely absent, or an unknown codec)
/// stays [`ArchiveError::Unsupported`] (→ `VolumeError::NotSupported`), never
/// `Corrupt` (which reads as DAMAGED). A wrong password on a HEADER-encrypted
/// archive can instead corrupt the decrypted header bytes and surface as a
/// checksum/CRC error; those stay `Corrupt` below — the frontend still lets the
/// user retry from the parent, just without the tailored "wrong password" copy.
/// (Verified on sevenz-rust2 0.21.2, `aes256` on, against real `7z`-produced
/// `-mhe=on`/`-mhe=off` fixtures — see the sevenz integration tests.)
fn map_sevenz_err(err: sevenz_rust2::Error) -> ArchiveError {
    use sevenz_rust2::Error as E;
    match err {
        // No password for an encrypted archive: the typed "needs a password" prompt.
        E::PasswordRequired => ArchiveError::Encrypted,
        // A supplied password that decrypted to bytes failing their integrity check.
        E::MaybeBadPassword(_) => ArchiveError::WrongPassword,
        // An unknown/unsupported coder: an honest "can't serve this kind", never "damaged".
        E::UnsupportedCompressionMethod(method) => ArchiveError::Unsupported(format!("7z coder: {method}")),
        E::Unsupported(msg) => ArchiveError::Unsupported(format!("7z: {msg}")),
        E::ExternalUnsupported => ArchiveError::Unsupported("7z uses an unsupported external coder".to_string()),
        E::UnsupportedVersion { major, minor } => {
            ArchiveError::Unsupported(format!("7z format version {major}.{minor}"))
        }
        // A memory-limit refusal is a resource cap, not damage: reuse the tree-size
        // rejection so it never reads as "damaged".
        E::MaxMemLimited { max_kb, actaul_kb } => {
            ArchiveError::TooLarge(format!("7z needs {actaul_kb} KB to decode, over the {max_kb} KB limit"))
        }
        // The extraction limits (sevenz-rust2 0.27+): caps, not damage, same as above.
        E::EntryLimitExceeded { max, actual } => ArchiveError::TooLarge(format!(
            "7z declares an entry count of {actual}, over the limit of {max}"
        )),
        E::TotalSizeLimitExceeded { max, actual } => ArchiveError::TooLarge(format!(
            "7z declares a total size of {actual} B, over the limit of {max} B"
        )),
        // Underlying byte-source I/O: reuse the io-kind classifier (UnexpectedEof ⇒ Corrupt).
        E::Io(io, _) | E::FileOpen(io, _) => ArchiveError::from(io),
        // Everything else is a structurally broken or truncated archive. `err` is
        // still owned here (every sub-pattern binds nothing), so format it whole.
        E::BadSignature(_)
        | E::ChecksumVerificationFailed
        | E::NextHeaderCrcMismatch
        | E::BadTerminatedStreamsInfo(_)
        | E::BadTerminatedUnpackInfo
        | E::BadTerminatedPackInfo(_)
        | E::BadTerminatedSubStreamsInfo
        | E::BadTerminatedHeader(_)
        | E::Other(_)
        | E::FileNotFound => ArchiveError::Corrupt(format!("7z: {err}")),
    }
}

#[cfg(test)]
#[path = "sevenz_test.rs"]
mod sevenz_test;
