//! RAR reading (read-only, forever): our own sans-IO container parser over the
//! shared byte-source seam, the shared tree builder on top, and per-entry reads.
//! `CLAUDE.md` holds the must-knows, `DETAILS.md` the format notes, what reads
//! today, and the fixtures.
//!
//! - `vint.rs` + `v5.rs`: RAR 5 headers, `v4.rs`: RAR 4 blocks, both from byte
//!   slices; no I/O.
//! - `walk.rs`: the header walk through an [`ArchiveByteSource`], with its
//!   read-ahead, producing version-neutral `entry.rs` entries (`collector.rs` keeps them).
//! - `read.rs`: what a read of an entry can serve, the stored-data reader, and
//!   the one-pass subtree producer. `checksum.rs`: CRC32 and BLAKE2sp.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;
use zeroize::Zeroizing;

use super::error::ArchiveError;
use super::extract::{SubtreeMember, SubtreeTx};
use super::link_target::LinkTarget;
use super::raw::{MAX_TREE_NODES, RawEntry, held_name};
use super::reader::{ArchiveEntryReader, StoredTap};
use super::source::ArchiveByteSource;

mod checksum;
mod collector;
mod crypto;
mod decode;
mod deliver;
mod entry;
#[cfg(feature = "fuzzing")]
pub(crate) mod fuzz_kdf;
mod packed;
mod read;
mod read_ahead;
mod v4;
mod v5;
mod vint;
mod volumes;
mod walk;

#[cfg(test)]
mod decode_test;
#[cfg(test)]
mod encrypted_test;
#[cfg(test)]
mod fixture_patches;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod golden_test;
#[cfg(test)]
mod hostile_test;
#[cfg(test)]
mod hostile_v4_test;
#[cfg(test)]
mod oracle_test;
#[cfg(test)]
mod oracle_test_support;
#[cfg(test)]
mod rar3_streams;
#[cfg(test)]
mod rar4_big_member_test;
#[cfg(test)]
mod solid_test;
// Also under `testing`, for the host's tests (`test_fixtures::build_stored_rar`),
// which use only its stored-file writer.
#[cfg(any(test, feature = "testing"))]
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "the host's tests use only the stored-file writer")
)]
pub(crate) mod test_builder;
#[cfg(test)]
mod throughput_test;
#[cfg(test)]
mod volumes_test;

use super::source::PartStamp;
use entry::{Entry, Kind};
use volumes::Parts;

/// The RAR entry store: every entry the walk found (archive order), the entry
/// index the tree kept for each readable path (the later of two duplicates, as
/// `build_index` keeps it), and the set's part names a read opens its
/// segments' parts by. ❌ No part's source: the index outlives every read, so
/// each read opens the parts it needs and drops them with it.
pub(super) struct RarStore {
    entries: Arc<Vec<Entry>>,
    volumes: Arc<Vec<String>>,
    later_parts: Vec<PartStamp>,
    files: HashMap<Arc<str>, usize>,
}

/// What a parse found, opaque outside this module: the store's half of a
/// parse, which `index.rs` pairs with the tree's handle map.
pub(super) struct ParsedEntries {
    entries: Arc<Vec<Entry>>,
    volumes: Arc<Vec<String>>,
    later_parts: Vec<PartStamp>,
    ends_early: bool,
}

/// A parse: the format-neutral entry list, each entry paired with its index,
/// plus the entries themselves for the store.
pub(super) type Parsed = (Vec<(RawEntry, usize)>, ParsedEntries);

/// Parses a RAR archive (see [`Parsed`]) named `name` (its file name, which a
/// multi-volume set's later parts are named after), reading RAR 4's DOS times
/// (the writer's wall clock) in the machine's zone. `password` opens a
/// header-encrypted archive (`Encrypted` without one, `WrongPassword` for a
/// wrong one); any other archive ignores it.
pub(super) fn parse(
    source: &dyn ArchiveByteSource,
    name: &str,
    password: Option<&str>,
) -> Result<Parsed, ArchiveError> {
    parse_in(source, name, &TimeZone::system(), password)
}

/// [`parse`] with the zone that stands for "local" spelled out, so a test
/// doesn't depend on the machine's.
pub(super) fn parse_in(
    source: &dyn ArchiveByteSource,
    name: &str,
    zone: &TimeZone,
    password: Option<&str>,
) -> Result<Parsed, ArchiveError> {
    let bounds = walk::Bounds {
        name,
        max_entries: MAX_TREE_NODES,
        max_volumes: volumes::MAX_VOLUMES,
    };
    parse_bounded(source, &bounds, zone, password)
}

/// [`parse_in`] keeping at most `max_entries` entries, for the cap's tests.
#[cfg(test)]
fn parse_capped(
    source: &dyn ArchiveByteSource,
    max_entries: usize,
    zone: &TimeZone,
    password: Option<&str>,
) -> Result<Parsed, ArchiveError> {
    let bounds = walk::Bounds {
        name: "",
        max_entries,
        max_volumes: volumes::MAX_VOLUMES,
    };
    parse_bounded(source, &bounds, zone, password)
}

impl ParsedEntries {
    /// Whether a part stops before its end, so files may have followed the last one.
    pub(super) fn ends_early(&self) -> bool {
        self.ends_early
    }
}

#[cfg(test)]
impl ParsedEntries {
    /// Every entry the walk found, in archive order.
    fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// `bytes` with the packed data of the single-part entry `name` overwritten
/// by `0xff`, for a host test that needs a member to fail mid-decode.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn damage_member(bytes: &[u8], name: &str) -> Vec<u8> {
    let (_, parsed) = parse_in(
        &super::source::BytesSource::new(bytes.to_vec()),
        "",
        &TimeZone::UTC,
        None,
    )
    .expect("a RAR to damage");
    let entry = parsed
        .entries
        .iter()
        .find(|e| e.name == name)
        .expect("the member to damage");
    let segment = entry.segments.first().expect("its data");
    let at = usize::try_from(segment.offset).expect("an offset in memory");
    let mut out = bytes.to_vec();
    out[at..at + usize::try_from(segment.len).expect("a length in memory")].fill(0xff);
    out
}

fn parse_bounded(
    source: &dyn ArchiveByteSource,
    bounds: &walk::Bounds<'_>,
    zone: &TimeZone,
    password: Option<&str>,
) -> Result<Parsed, ArchiveError> {
    let walked = walk::walk(source, bounds, zone, password)?;
    let raw = walked
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (raw_entry(entry), index))
        .collect();
    Ok((
        raw,
        ParsedEntries {
            entries: Arc::new(walked.entries),
            volumes: Arc::new(walked.volumes),
            later_parts: walked.later_parts,
            ends_early: walked.ends_early,
        },
    ))
}

fn raw_entry(entry: &Entry) -> RawEntry {
    let is_dir = entry.kind == Kind::Dir;
    let is_symlink = entry.kind == Kind::Symlink;
    // A symlink lists its target's length where that's its data (RAR 4), like a
    // zip's, and nothing where the target sits in its header.
    let empty = is_dir || (is_symlink && entry.link_target != Some(LinkTarget::InData));
    RawEntry {
        name: held_name(&entry.name).to_string(),
        is_dir,
        link: is_symlink.then(|| entry.link_target.clone().unwrap_or(LinkTarget::Unreadable)),
        // An unknown size (RAR 5 file flag 0x8) lists as unknown, ❌ never a
        // made-up `0`: its read declares no length and the copy measures it.
        size: if empty { Some(0) } else { entry.size },
        compressed_size: if empty { 0 } else { entry.packed_size },
        modified: entry.modified,
        encrypted: entry.encryption.is_some(),
        mode: entry.mode,
        xattrs: Vec::new(),
        sidecar_xattrs: None,
    }
}

/// The `rar_headers` fuzz target's body (`crate::fuzzing`): every header the
/// input holds, read the way the walk reads them (as RAR 4 blocks after a RAR 4
/// signature, else as RAR 5 headers), then the whole walk.
///
/// The property: a header that parsed also parses from exactly its own bytes,
/// which is what lets the walk's window end right after one. Every refusal is
/// already a typed `ArchiveError`; the fuzzer hunts panics, unbounded
/// allocations, and hangs.
#[cfg(feature = "fuzzing")]
pub(crate) fn fuzz_headers(data: &[u8]) {
    use vint::Step;

    /// Walks `rest` header by header with `parse`, which answers a header's
    /// length and data size.
    fn each_header(mut rest: &[u8], parse: impl Fn(&[u8]) -> Option<(usize, u64)>) {
        for _ in 0..256 {
            let Some((len, data_size)) = parse(rest) else {
                break;
            };
            assert!(parse(&rest[..len]).is_some(), "a header needs more than its own length");
            let skip = usize::try_from(data_size).ok().and_then(|data| len.checked_add(data));
            match skip {
                Some(skip) if skip < rest.len() => rest = &rest[skip..],
                _ => break,
            }
        }
    }

    if let Some(rest) = data.strip_prefix(crate::boundary::RAR4_SIGNATURE) {
        each_header(rest, |buf| match v4::read_block(buf) {
            Ok(Step::Done(block)) => Some((block.len, block.data_size)),
            _ => None,
        });
        let _ = v4::decode_name(rest, true);
    } else {
        let rest = data.strip_prefix(crate::boundary::RAR5_SIGNATURE).unwrap_or(data);
        each_header(rest, |buf| match v5::read_header(buf) {
            Ok(Step::Done(header)) => Some((header.len, header.data_size)),
            _ => None,
        });
        let _ = v5::decode_name(data);
    }
    let bounds = walk::Bounds {
        name: "fuzz.part1.rar",
        max_entries: 10_000,
        max_volumes: 4,
    };
    let _ = walk::walk(
        &super::source::BytesSource::new(data.to_vec()),
        &bounds,
        &TimeZone::UTC,
        None,
    );
}

impl RarStore {
    /// `inner`'s entry index, the order its bytes come in the archive (a solid
    /// stream decodes its entries in this order).
    pub(super) fn stream_position(&self, inner: &str) -> Option<usize> {
        self.files.get(inner).copied()
    }

    /// The store over a parse's entries and the tree's path → entry index map.
    pub(super) fn new(parsed: ParsedEntries, files: HashMap<Arc<str>, usize>) -> Self {
        Self {
            entries: parsed.entries,
            volumes: parsed.volumes,
            later_parts: parsed.later_parts,
            files,
        }
    }

    /// The later parts of a multi-volume set as the parse opened them (empty
    /// for a single archive), for the index cache's freshness check.
    pub(super) fn later_parts(&self) -> &[PartStamp] {
        &self.later_parts
    }

    /// Opens a streaming reader for the file at `inner`. Refuses up front, typed,
    /// what this reader can't serve (see `read::plan`), so a caller never gets a
    /// stream that fails for a known reason: an encrypted entry with no
    /// `password` is `Encrypted` here. The key derivation runs in the producer,
    /// so a wrong password arrives on the stream (`WrongPassword`), as zip's and
    /// 7z's do.
    ///
    /// `length` is the tree's size, `None` for an entry whose header says its
    /// size is unknown: that read declares no length, runs to the stream's end
    /// (under `format::rar_unknown_size_limit`), and reports how far it is
    /// through the entry's packed bytes, which a copy's progress rides on.
    pub(super) fn open_read(
        &self,
        inner: &str,
        length: Option<u64>,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let index = *self
            .files
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let plan = read::plan(&self.entries, index, password.is_some())?;
        let entries = Arc::clone(&self.entries);
        let volumes = Arc::clone(&self.volumes);
        let password = password.map(|password| Zeroizing::new(password.to_string()));
        // The entry whose data the read streams (a hard link's target).
        let packed_size = match &plan {
            read::Plan::Data { run, .. } => run.last().and_then(|at| entries.get(*at)).map_or(0, |e| e.packed_size),
            read::Plan::Nothing => 0,
        };
        let tap = length.is_none().then(|| StoredTap::new(packed_size));
        let read = tap.as_ref().map(|tap| Arc::clone(&tap.read));
        let reader = ArchiveEntryReader::spawn_with(runtime, length, move |tx| {
            let password = password.as_deref().map(String::as_str);
            let mut parts = Parts::new(source.as_ref(), &volumes);
            if let Some(read) = read {
                parts = parts.tapped(read);
            }
            if let Err(err) = read::serve(&parts, &entries, &plan, password, &tx) {
                tx.send_err(err);
            }
        });
        Ok(match tap {
            Some(tap) => reader.with_stored_tap(tap),
            None => reader,
        })
    }

    /// Opens the data of the RAR 4 link at `inner`, which is its target, decrypted
    /// like any stored entry's and checked like one.
    pub(super) fn open_link_data(
        &self,
        inner: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let index = *self
            .files
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let plan = read::link_plan(&self.entries, index, password.is_some())?;
        let entries = Arc::clone(&self.entries);
        let volumes = Arc::clone(&self.volumes);
        let password = password.map(|password| Zeroizing::new(password.to_string()));
        let length = entries.get(index).and_then(|entry| entry.size);
        Ok(ArchiveEntryReader::spawn_with(runtime, length, move |tx| {
            let password = password.as_deref().map(String::as_str);
            let parts = Parts::new(source.as_ref(), &volumes);
            if let Err(err) = read::serve(&parts, &entries, &plan, password, &tx) {
                tx.send_err(err);
            }
        }))
    }

    /// The one-pass producer for `wanted` (sanitized path → member), matched to
    /// the entry index the tree kept for each path, run on `runtime`'s blocking
    /// pool. Detached: it ends when the consumer drops.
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
            .map(|(path, member)| match self.files.get(path.as_str()) {
                Some(index) => Ok((*index, member)),
                None => Err(ArchiveError::NotFound(path)),
            })
            .collect();
        let entries = Arc::clone(&self.entries);
        let volumes = Arc::clone(&self.volumes);
        let password = password.map(|password| Zeroizing::new(password.to_string()));
        drop(runtime.spawn_blocking(move || match members {
            Ok(members) => {
                let password = password.as_deref().map(String::as_str);
                let parts = Parts::new(source.as_ref(), &volumes);
                read::stream_subtree(&parts, &entries, members, password, &tx);
            }
            Err(err) => tx.send_err(err),
        }));
    }
}
