//! Archive reading core: parse an archive's directory into a synthetic tree, and
//! stream-decompress individual entries — the read-only foundation the
//! `ArchiveVolume` backend is built on. Serves zip, tar (every codec), 7z, LZH,
//! a cabinet, RAR, and a single compressed file behind one tree + query surface; only parsing and the per-entry read
//! handle differ per format.
//!
//! This module is deliberately decoupled from the `Volume` trait: it deals in
//! archive-native types ([`ArchiveIndex`], [`ArchiveNode`], [`ArchiveError`]),
//! and the volume layer ([`super::volume`]) maps those onto `FileEntry` /
//! `VolumeError` / a `VolumeReadStream`. That keeps the reader unit-testable
//! without any host or volume machinery.
//!
//! ## Shape
//!
//! - [`ArchiveByteSource`] is the byte-supply seam (sans-IO): [`LocalFileSource`]
//!   reads a local file; a remote parent volume's ranged read implements the same
//!   trait (remote-backed archives) with no change here.
//! - [`ArchiveIndex::parse`] drives each format's parser over a source, sanitizes
//!   every entry name ([Zip Slip](name) defense), and builds the tree.
//! - [`ArchiveIndex::open_read`] returns an [`ArchiveEntryReader`] that
//!   decompresses one entry chunk-by-chunk off the async executor.
//! - [`ArchiveIndexCache`] caches parsed indexes keyed by `(path, size, mtime)`.
//!
//! See [`CLAUDE.md`](CLAUDE.md) for the must-knows and [`DETAILS.md`](DETAILS.md)
//! for the design rationale (why rc-zip's sans-IO fsm and not `rc-zip-tokio`, the
//! Zip Slip guarantee, the cache key, off-executor decompression, the multi-format
//! seam and codecs).

// A few of this module's public items are part of the reading core's API but
// aren't referenced outside their own submodule or the tests yet (the Zip Slip
// sanitizer surface, the in-memory `BytesSource`). `#![deny(unused)]` at the
// crate root would flag those re-exports; relax `unused_imports` here.
#![allow(
    unused_imports,
    reason = "Zip Slip sanitizer surface and the in-memory BytesSource are public API not yet consumed outside this module"
)]

mod cab;
mod cab_codec;
mod cab_header;
mod cache;
mod compressed;
mod count;
mod damage;
mod error;
mod extract;
mod fits;
mod format;
mod index;
mod lha;
mod lha_codec;
mod lha_header;
mod link_target;
mod links;
mod name;
mod name_decode;
mod name_detect;
mod name_encoding;
mod rar;
mod raw;
mod reader;
mod sevenz;
mod sidecars;
mod source;
mod tar;
mod tar_input;
mod tar_links;
mod tar_member;
mod tar_pax;
mod tar_sparse;
mod unlisted;
mod zip;
mod zip_times;

#[cfg(test)]
mod apple_double_index_test;
#[cfg(test)]
mod archive_test;
#[cfg(test)]
mod ends_early_test;
#[cfg(test)]
mod gated_source;
#[cfg(test)]
mod multiformat_test;
#[cfg(test)]
mod name_lists;
#[cfg(test)]
mod name_memory_test;
#[cfg(test)]
mod sequential_producers_test;
#[cfg(test)]
mod sevenz_memory_test;
#[cfg(test)]
mod stream_position_test;
#[cfg(test)]
mod tar_encodings_test;
#[cfg(test)]
mod tar_fixtures;
#[cfg(test)]
mod tar_names_test;
#[cfg(test)]
mod unlisted_test;
#[cfg(test)]
mod zip_codec_test;
#[cfg(test)]
mod zip_large_deflate_test;

pub(crate) use cab_header::starts_a_cab_header;
pub(crate) use format::{DecodedHead, decode_head};
// The RAR header fuzzing body and the cheap KDF's switch, for the crate-root
// `fuzzing` seam.
#[cfg(feature = "fuzzing")]
pub(crate) use rar::fuzz_headers as fuzz_rar_headers;
#[cfg(feature = "fuzzing")]
pub(crate) use rar::fuzz_kdf::enable as enable_fuzz_rar_kdf;

// The RAR 5 test writer, for the volume layer's RAR tests.
#[cfg(any(test, feature = "testing"))]
pub(crate) use rar::test_builder as rar_test_builder;
// Damages one RAR member's data, for the host's tests (`test_fixtures`).
#[cfg(any(test, feature = "testing"))]
pub(crate) use rar::damage_member as damage_rar_member;

pub use cache::ArchiveIndexCache;
pub(crate) use count::count_entries;
pub use error::ArchiveError;
pub use extract::{ExtractStep, SubtreeExtractReader, SubtreeMember};
pub use format::{ArchiveFormat, TarCodec, format_for_name, format_for_path};
pub use index::{ArchiveIndex, ArchiveNode};
pub(crate) use lha_header::starts_an_lha_header;
pub(crate) use links::HeaderTarget;
pub use links::LinkPointsAt;
pub use name::{QuarantineReason, SanitizedName, sanitize_entry_name};
pub(crate) use name::{cleaned_entry_name, renamed_entry_name};
pub use reader::ArchiveEntryReader;
pub use source::{ArchiveByteSource, BytesSource, DEFAULT_TAIL_CACHE_LEN, LocalFileSource, TailCachedSource};
pub(crate) use zip::{ZipListing, names_a_folder, zip_listing, zip_names};
