//! Fixture builders for the archive tests.
//!
//! Clean fixtures are built programmatically with the `zip` crate, apart from
//! the few only a foreign tool writes (checked in under `test-fixtures/`). Hostile fixtures — traversal names, an encrypted flag, a
//! corrupt record count, a non-UTF-8 name — start from a clean zip and patch
//! raw bytes, which keeps them tiny and their intent obvious.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, System, ZipWriter};

mod cab;
mod lha;
mod links;
pub use cab::*;
pub use lha::*;
pub use links::*;

/// A file to write into a fixture zip.
pub struct FixtureFile {
    /// The entry's inner path. A trailing `/` writes a directory entry.
    pub name: String,
    /// The entry's uncompressed bytes.
    pub content: Vec<u8>,
    /// How to compress it.
    pub method: CompressionMethod,
    /// Force a zip64 entry (zip64 extra field + zip64 EOCD) regardless of size.
    pub zip64: bool,
    /// The unix mode to record in the external attributes. `None` leaves the
    /// `zip` writer's default, which is what a Windows-made zip looks like.
    pub unix_mode: Option<u32>,
}

/// An uncompressed (`Stored`) entry.
pub fn stored(name: impl Into<String>, content: impl Into<Vec<u8>>) -> FixtureFile {
    FixtureFile {
        name: name.into(),
        content: content.into(),
        method: CompressionMethod::Stored,
        zip64: false,
        unix_mode: None,
    }
}

/// A `Deflated` entry.
pub fn deflated(name: impl Into<String>, content: impl Into<Vec<u8>>) -> FixtureFile {
    FixtureFile {
        name: name.into(),
        content: content.into(),
        method: CompressionMethod::Deflated,
        zip64: false,
        unix_mode: None,
    }
}

/// An explicit directory entry (trailing slash, no content).
pub fn dir(name: impl Into<String>) -> FixtureFile {
    FixtureFile {
        name: name.into(),
        content: Vec::new(),
        method: CompressionMethod::Stored,
        zip64: false,
        unix_mode: None,
    }
}

/// A stored entry forced into the zip64 layout (no 4 GB payload needed).
pub fn zip64_stored(name: impl Into<String>, content: impl Into<Vec<u8>>) -> FixtureFile {
    FixtureFile {
        name: name.into(),
        content: content.into(),
        method: CompressionMethod::Stored,
        zip64: true,
        unix_mode: None,
    }
}

/// A stored entry carrying an explicit unix mode in its external attributes,
/// the way every unix zipper records one. `0o755` is what a shell script inside
/// a release archive wears.
pub fn with_unix_mode(name: impl Into<String>, content: impl Into<Vec<u8>>, mode: u32) -> FixtureFile {
    FixtureFile {
        unix_mode: Some(mode),
        ..stored(name, content)
    }
}

/// A Finder-made zip whose sidecars carry Finder tags. It and the archive below
/// are checked in as files because only macOS's own tools write the AppleDouble
/// layout we must read (the 7-Zip zips further down are the other file
/// fixtures: no Rust crate writes Deflate64, and PPMd and xz want a second
/// encoder). Both hold `tagged.txt` (tag "Red"),
/// `plain.txt` (no tag), and `tagged-dir/` (tag "Red") holding `inner.txt`, every
/// date 2020-06-15 12:00 local. Made on macOS 27.0 with
/// `ditto -c -k --sequesterRsrc . apple-double-ditto.zip`, which writes each
/// sidecar as `__MACOSX/<parent>/._<name>` AFTER its item, provenance included.
pub const APPLE_DOUBLE_DITTO_ZIP: &[u8] = include_bytes!("../test-fixtures/apple-double-ditto.zip");

/// The same tree as [`APPLE_DOUBLE_DITTO_ZIP`], through
/// `/usr/bin/tar --uid 0 --gid 0 --uname cmdr --gname cmdr -czf apple-double-bsdtar.tar.gz
/// tagged.txt plain.txt tagged-dir`. bsdtar writes each sidecar as a `._<name>`
/// sibling right BEFORE its item, and the same xattrs again as `SCHILY.xattr.*`
/// pax records on the item itself.
pub const APPLE_DOUBLE_BSDTAR_TAR_GZ: &[u8] = include_bytes!("../test-fixtures/apple-double-bsdtar.tar.gz");

/// A zip of three Deflate64 (method 9) entries, the method Windows Explorer
/// reportedly writes for big zips: `lines.txt` holds `line N of a Deflate64
/// fixture\n` for N in 1..=2000, `run.bin` 200,000 bytes cycling `cmdr deflate64 `,
/// and `secret.txt`, ZipCrypto-encrypted with password `fixture-pw`, holds
/// `secret line N of a Deflate64 fixture\n` for N in 1..=300. No Rust crate
/// ENCODES Deflate64, so this is checked in. Made with p7zip 17.05 (Homebrew) on
/// macOS 27.0, 2026-11-28: `7z a -tzip -mm=Deflate64 -mx=9 deflate64-7z.zip
/// lines.txt run.bin`, then the same plus `-pfixture-pw` adding `secret.txt`.
pub const DEFLATE64_7Z_ZIP: &[u8] = include_bytes!("../test-fixtures/deflate64-7z.zip");

/// A zip of PPMd (method 98) and xz (method 95) entries as 7-Zip writes them,
/// so the decoders round-trip against an independent encoder. `ppmd-o4.txt`,
/// `ppmd-o8.txt`, `ppmd-o12.txt`, and `xz.txt` each hold `line N of a PPMd
/// fixture\n` for N in 1..=600; `secret-ppmd.txt` and `secret-xz.txt`, WinZip
/// AES-256 encrypted with password `fixture-pw`, hold `secret line N of a PPMd
/// fixture\n` for N in 1..=300. Made with p7zip 17.05 (Homebrew) on macOS 27.0,
/// 2026-11-28, one `7z a -tzip` per entry: `-mm=PPMd` at `-mx=1`, `-mx=5`, and
/// `-mx=9` (model order 4, 8, and 12; the last restores by cut-off), `-mm=xz
/// -mx=5`, then `-mm=PPMd` and `-mm=xz` with `-pfixture-pw -mem=AES256`.
pub const PPMD_XZ_7Z_ZIP: &[u8] = include_bytes!("../test-fixtures/ppmd-xz-7z.zip");

/// Relabels the one entry of a single-`stored`-entry zip as `method`, its stored
/// bytes (already in `zip`) now read as that method's stream which decodes to
/// `content`: the CRC and uncompressed size move to `content`'s. For a
/// hand-made stream no writer produces, like a zstd entry of several frames.
pub fn relabel_stored_entry(zip: &mut [u8], method: u16, content: &[u8]) {
    let crc = crc32(content).to_le_bytes();
    let size = (content.len() as u32).to_le_bytes();
    let central = find(zip, &[0x50, 0x4b, 0x01, 0x02]).expect("a central directory header");
    // (method, crc, uncompressed size) offsets in the local and the central header.
    for (method_at, crc_at, size_at) in [(8, 14, 22), (central + 10, central + 16, central + 24)] {
        zip[method_at..method_at + 2].copy_from_slice(&method.to_le_bytes());
        zip[crc_at..crc_at + 4].copy_from_slice(&crc);
        zip[size_at..size_at + 4].copy_from_slice(&size);
    }
}

/// The text inside every single compressed file fixture below
/// (`test-fixtures/compressed/`), and the second member a concatenated one
/// appends. Checked in as files because the point is to read what the real CLIs
/// write. Made on macOS 27.0 (2026-11-28) from `notes.txt` and `tail.txt`, both
/// dated 2026-01-02 03:04:05 local (`touch -t 202601020304.05`), with:
/// `gzip -9 -k notes.txt` (FNAME `notes.txt`, MTIME set), `gzip -n -c notes.txt >
/// nameless.gz` (neither), `cat notes.txt.gz <(gzip -c tail.txt) >
/// two-members.txt.gz`, `bzip2 -k`, `xz -k`, `cat notes.txt.xz <(xz -c tail.txt) >
/// two-streams.txt.xz`, `zstd -k` (records the content size), `zstd -c <
/// notes.txt > no-size.zst` (doesn't), the same `cat` for `two-frames.txt.zst`,
/// `lz4 notes.txt notes.txt.lz4` (no content size), `lz4 --content-size ...
/// sized.lz4`, `two-frames.txt.lz4` by `cat`, `brotli -k`, and `compress -c >
/// notes.txt.Z` (xz 5.8.4, zstd 1.6.0, lz4 1.11.1, brotli 1.2.1, and macOS's own
/// `gzip`, `bzip2`, and `compress`).
pub const COMPRESSED_NOTES: &[u8] = include_bytes!("../test-fixtures/compressed/notes.txt");

/// The member [`COMPRESSED_NOTES`]' concatenated fixtures append.
pub const COMPRESSED_TAIL: &[u8] = include_bytes!("../test-fixtures/compressed/tail.txt");

/// A single compressed file fixture by its file name, for example
/// `notes.txt.gz` (the list is on [`COMPRESSED_NOTES`]).
pub fn compressed_fixture(name: &str) -> &'static [u8] {
    match name {
        "notes.txt.gz" => include_bytes!("../test-fixtures/compressed/notes.txt.gz"),
        "nameless.gz" => include_bytes!("../test-fixtures/compressed/nameless.gz"),
        "two-members.txt.gz" => include_bytes!("../test-fixtures/compressed/two-members.txt.gz"),
        "notes.txt.bz2" => include_bytes!("../test-fixtures/compressed/notes.txt.bz2"),
        "notes.txt.xz" => include_bytes!("../test-fixtures/compressed/notes.txt.xz"),
        "two-streams.txt.xz" => include_bytes!("../test-fixtures/compressed/two-streams.txt.xz"),
        "notes.txt.zst" => include_bytes!("../test-fixtures/compressed/notes.txt.zst"),
        "no-size.zst" => include_bytes!("../test-fixtures/compressed/no-size.zst"),
        "two-frames.txt.zst" => include_bytes!("../test-fixtures/compressed/two-frames.txt.zst"),
        "notes.txt.lz4" => include_bytes!("../test-fixtures/compressed/notes.txt.lz4"),
        "sized.lz4" => include_bytes!("../test-fixtures/compressed/sized.lz4"),
        "two-frames.txt.lz4" => include_bytes!("../test-fixtures/compressed/two-frames.txt.lz4"),
        "notes.txt.br" => include_bytes!("../test-fixtures/compressed/notes.txt.br"),
        "notes.txt.Z" => include_bytes!("../test-fixtures/compressed/notes.txt.Z"),
        other => panic!("no compressed fixture named {other}"),
    }
}

/// `content` as a single-member `.gz`, for a cell that needs more in one than the
/// checked-in fixtures hold.
pub fn gzipped(content: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(content).expect("writing to memory");
    gz.finish().expect("writing to memory")
}

/// `top.txt` inside every compressed tar fixture below (`test-fixtures/compressed-tar/`).
/// Each wraps one ustar tar of `docs/`, `docs/readme.txt` ([`COMPRESSED_TAR_README`]),
/// and this file, made on macOS 27.0 (2026-11-28) with `COPYFILE_DISABLE=1 bsdtar
/// --format ustar --no-mac-metadata --no-xattrs --uid 1000 --gid 1000 --uname
/// test_user_1 --gname test_users -cf sample.tar docs top.txt` (files dated
/// 2024-01-02 03:04 local), then `lz4 -c`, `brotli -c`, and `compress -c` into
/// `sample.tar.lz4`, `.br`, and `.Z`. `two-frames.tar.lz4` is `cat` of `lz4 -c` over
/// the tar's first 1,100 bytes and over the rest, so the frame boundary falls inside
/// `readme.txt`'s data (lz4 1.11.1, brotli 1.2.1, macOS's own `compress`).
/// `sample.taz` is `gzip -n -9 -c` of the same tar (Apple gzip 487.0.1, 2026-12-01).
pub const COMPRESSED_TAR_TOP: &[u8] = include_bytes!("../test-fixtures/compressed-tar/top.txt");

/// `docs/readme.txt` inside every compressed tar fixture (see [`COMPRESSED_TAR_TOP`]).
pub const COMPRESSED_TAR_README: &[u8] = include_bytes!("../test-fixtures/compressed-tar/readme.txt");

/// A compressed tar fixture by its file name, for example `sample.tar.lz4` (the
/// list is on [`COMPRESSED_TAR_TOP`]).
pub fn compressed_tar_fixture(name: &str) -> &'static [u8] {
    match name {
        "sample.tar.lz4" => include_bytes!("../test-fixtures/compressed-tar/sample.tar.lz4"),
        "two-frames.tar.lz4" => include_bytes!("../test-fixtures/compressed-tar/two-frames.tar.lz4"),
        "sample.tar.br" => include_bytes!("../test-fixtures/compressed-tar/sample.tar.br"),
        "sample.tar.Z" => include_bytes!("../test-fixtures/compressed-tar/sample.tar.Z"),
        "sample.taz" => include_bytes!("../test-fixtures/compressed-tar/sample.taz"),
        other => panic!("no compressed tar fixture named {other}"),
    }
}

/// The AppleDouble sidecar bytes `copyfile(3)` would write for `xattrs`, so a
/// host test can put any xattr, a hostile one included, into a `__MACOSX` entry.
pub fn apple_double_sidecar(xattrs: &[(&str, &[u8])]) -> Vec<u8> {
    let xattrs: Vec<cmdr_fs::metadata::Xattr> = xattrs
        .iter()
        .map(|(name, value)| cmdr_fs::metadata::Xattr {
            name: (*name).into(),
            value: value.to_vec(),
        })
        .collect();
    crate::apple_double::build(&xattrs)
}

/// `rar` (a whole RAR archive) with the packed data of its single-part member
/// `name` overwritten, so a decode through it fails: a damaged member for a
/// host's one-pass tests, located by the crate's own parser.
pub fn damage_rar_member(rar: &[u8], name: &str) -> Vec<u8> {
    crate::read::damage_rar_member(rar, name)
}

/// A RAR 5 archive of `files`, each stored (not compressed) with its CRC32 and
/// outside any solid group, so a reader can seek past one: the shape a host
/// test needs to tell a skipped member seeked past from one read through.
pub fn build_stored_rar(files: &[(&str, &[u8])]) -> Vec<u8> {
    use crate::read::rar_test_builder::{Builder, File};
    let mut builder = Builder::new();
    for (name, data) in files {
        builder.file(&File::stored(name, data));
    }
    builder.end().build()
}

/// Builds a zip archive from the given entries and returns the raw bytes. A
/// `name` ending in `/`, or in `\` as some Windows tools end one, is written as a
/// directory entry.
pub fn build_zip(entries: &[FixtureFile]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for entry in entries {
        let mut opts = SimpleFileOptions::default()
            .compression_method(entry.method)
            .large_file(entry.zip64);
        if let Some(mode) = entry.unix_mode {
            // A Unix creator, or a Windows-built fixture declares DOS and the mode
            // reads back as the DOS stand-in.
            opts = opts.unix_permissions(mode).system(System::Unix);
        }
        if entry.name.ends_with(['/', '\\']) {
            writer
                .add_directory(entry.name.trim_end_matches('/'), opts)
                .expect("write a fixture directory entry");
        } else {
            writer.start_file(&*entry.name, opts).expect("start a fixture entry");
            writer.write_all(&entry.content).expect("write a fixture entry's bytes");
        }
    }
    writer.finish().expect("finish the fixture archive").into_inner()
}

/// Serializes a zip whose flagged entries are WinZip-AES-encrypted (AE-2) with
/// `password` at the given key size, using the `zip` crate's own writer (the
/// `aes-crypto` feature the production decrypt path also relies on). Entry order
/// is preserved, so each entry's central-directory ordinal is its index here —
/// what the AES ordinal-alignment test relies on. Unlike ZipCrypto (hand-rolled
/// below for an independent-implementation cross-check), AES has no trivial
/// hand-serialization, so the writer is the fixture source.
pub fn build_aes_zip(entries: &[CryptoFixtureFile], password: &str, mode: zip::AesMode) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for entry in entries {
        let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        if entry.encrypted {
            opts = opts.with_aes_encryption(mode, password);
        }
        writer.start_file(&*entry.name, opts).expect("start a fixture entry");
        writer.write_all(&entry.content).expect("write a fixture entry's bytes");
    }
    writer.finish().expect("finish the fixture archive").into_inner()
}

/// Replaces every occurrence of `from` with `to` in `bytes`. Requires equal
/// length so header offsets and record sizes are preserved (patching a name in
/// both its local and central-directory headers without shifting the layout).
pub fn patch_equal_len(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len(), "patch replacement must preserve length");
    let mut idx = 0;
    let mut hits = 0;
    while idx + from.len() <= bytes.len() {
        if &bytes[idx..idx + from.len()] == from {
            bytes[idx..idx + from.len()].copy_from_slice(to);
            idx += from.len();
            hits += 1;
        } else {
            idx += 1;
        }
    }
    assert!(hits > 0, "patch pattern {from:?} not found");
}

/// Central-directory file header signature (`PK\x01\x02`).
const CD_HEADER_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
/// End-of-central-directory record signature (`PK\x05\x06`).
const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];

/// Sets general-purpose bit-flag 0 (encrypted) on the first central-directory
/// file header. rc-zip reads entry flags from the central directory, so this is
/// enough to make the entry parse as encrypted.
pub fn set_first_entry_encrypted(bytes: &mut [u8]) {
    let cd = find(bytes, &CD_HEADER_SIG).expect("central-directory header not found");
    // GP flag is 2 bytes at offset 8 within the CD file header.
    bytes[cd + 8] |= 0x01;
}

/// Overstates the record count in the end-of-central-directory record so the
/// central-directory parse reads fewer headers than claimed — a corrupt archive
/// that still has a valid EOCD signature.
pub fn overstate_record_count(bytes: &mut [u8]) {
    let eocd = find(bytes, &EOCD_SIG).expect("EOCD not found");
    // "records on this disk" (offset 8) and "total records" (offset 10), u16 LE.
    bytes[eocd + 8..eocd + 10].copy_from_slice(&99u16.to_le_bytes());
    bytes[eocd + 10..eocd + 12].copy_from_slice(&99u16.to_le_bytes());
}

/// "Zip cloaking" (GHSA-m665-v7pm-7grj): rewrites the name of the FIRST
/// central-directory file header to `to`, leaving the entry's local file header
/// with the name it was written under. A central-directory reader then lists
/// `to`, while a streaming reader that trusts local headers would extract the
/// original name. `to` must be as long as the stored name, so offsets hold.
pub fn cloak_first_central_name(bytes: &mut [u8], to: &[u8]) {
    let cd = find(bytes, &CD_HEADER_SIG).expect("central-directory header not found");
    // Filename length is a u16 LE at offset 28; the name starts at offset 46.
    let name_len = usize::from(u16::from_le_bytes([bytes[cd + 28], bytes[cd + 29]]));
    assert_eq!(
        name_len,
        to.len(),
        "the cloaked name must keep the stored name's length"
    );
    bytes[cd + 46..cd + 46 + name_len].copy_from_slice(to);
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ── Legacy PKWARE ZipCrypto fixtures ─────────────────────────────────────────
//
// The `zip` crate can't WRITE ZipCrypto from external code (its
// `with_deprecated_encryption` is `pub(crate)`), so a minimal, spec-correct
// STORED-entry serializer builds encrypted fixtures here. ZipCrypto is a fixed,
// simple stream cipher, so this stays compatible with the `zip` crate's
// `by_index_decrypt` (the production read path) and with rc-zip's central-directory
// parse. STORED only (compressed == uncompressed) keeps the serializer trivial; the
// decrypt path is identical for stored and deflated entries. (AES fixtures, by
// contrast, use the `zip` writer directly — see [`build_aes_zip`].)

/// One entry for [`build_zipcrypto_zip`]: name, plaintext content, and whether to
/// ZipCrypto-encrypt it (so a single fixture can mix encrypted and plain entries).
pub struct CryptoFixtureFile {
    /// The entry's inner path.
    pub name: String,
    /// The entry's PLAINTEXT bytes; the builder encrypts them if asked.
    pub content: Vec<u8>,
    /// Whether to encrypt this one, so a fixture can mix encrypted and plain
    /// entries.
    pub encrypted: bool,
}

/// An entry the builder encrypts with the fixture's password.
pub fn encrypted_entry(name: impl Into<String>, content: impl Into<Vec<u8>>) -> CryptoFixtureFile {
    CryptoFixtureFile {
        name: name.into(),
        content: content.into(),
        encrypted: true,
    }
}

/// An entry left unencrypted, next to encrypted siblings.
pub fn plain_entry(name: impl Into<String>, content: impl Into<Vec<u8>>) -> CryptoFixtureFile {
    CryptoFixtureFile {
        name: name.into(),
        content: content.into(),
        encrypted: false,
    }
}

/// General-purpose bit-flag 0 (entry is encrypted).
const GP_ENCRYPTED: u16 = 1 << 0;
/// The ZipCrypto encryption header prepended to each encrypted entry's data.
const ZIPCRYPTO_HEADER_LEN: usize = 12;

/// General-purpose bit-flag 3 (CRC and sizes follow the data, in a data descriptor).
const GP_DATA_DESCRIPTOR: u16 = 1 << 3;
/// The DOS time (13:26:52) each encrypted entry of [`build_zipcrypto_zip_streamed`]
/// carries. Its high byte is that shape's check byte.
const STREAMED_DOS_TIME: u16 = 0x6B5A;

/// Serializes a minimal STORED-entry zip, ZipCrypto-encrypting the flagged
/// entries with `password`. Entry order is preserved, so the central-directory
/// ordinal of each entry is its index here — exactly what the ordinal-alignment
/// test relies on.
pub fn build_zipcrypto_zip(entries: &[CryptoFixtureFile], password: &str) -> Vec<u8> {
    zipcrypto_zip(entries, password, false)
}

/// [`build_zipcrypto_zip`] in the shape Info-ZIP's `zip -e` writes: each
/// encrypted entry sets bit 3 and is followed by a data descriptor, and its
/// check byte is the high byte of its DOS time rather than of its CRC, which is
/// what a reader validates the password against for such an entry.
pub fn build_zipcrypto_zip_streamed(entries: &[CryptoFixtureFile], password: &str) -> Vec<u8> {
    zipcrypto_zip(entries, password, true)
}

fn zipcrypto_zip(entries: &[CryptoFixtureFile], password: &str, streamed: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let mut central = Vec::new();
    let pw = password.as_bytes();

    for entry in entries {
        let name = entry.name.as_bytes();
        let crc = crc32(&entry.content);
        let local_offset = body.len() as u32;
        let descriptor = streamed && entry.encrypted;
        let flags = match (entry.encrypted, descriptor) {
            (true, true) => GP_ENCRYPTED | GP_DATA_DESCRIPTOR,
            (true, false) => GP_ENCRYPTED,
            (false, _) => 0,
        };
        let mod_time = if descriptor { STREAMED_DOS_TIME } else { 0 };

        // The stored bytes: for an encrypted entry, the 12-byte ZipCrypto header
        // (11 arbitrary bytes + a check byte: the CRC's high byte, or under a data
        // descriptor the DOS time's) followed by the encrypted content, all run
        // through the same keystream.
        let stored = if entry.encrypted {
            let mut cipher = ZipCrypto::new(pw);
            let mut header = [0u8; ZIPCRYPTO_HEADER_LEN];
            header[..11].copy_from_slice(&[0x41; 11]); // deterministic "random" prefix
            // The check byte the reader validates.
            header[11] = if descriptor {
                (mod_time >> 8) as u8
            } else {
                (crc >> 24) as u8
            };
            let mut out = Vec::with_capacity(ZIPCRYPTO_HEADER_LEN + entry.content.len());
            for &b in header.iter().chain(entry.content.iter()) {
                out.push(cipher.encrypt(b));
            }
            out
        } else {
            entry.content.clone()
        };
        let compressed_size = stored.len() as u32;
        let uncompressed_size = entry.content.len() as u32;

        // Local file header (signature PK\x03\x04), method 0 (stored). Under a
        // data descriptor its CRC and sizes are zero and follow the data instead.
        let (local_crc, local_compressed, local_uncompressed) = if descriptor {
            (0, 0, 0)
        } else {
            (crc, compressed_size, uncompressed_size)
        };
        body.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        body.extend_from_slice(&20u16.to_le_bytes()); // version needed
        body.extend_from_slice(&flags.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        body.extend_from_slice(&mod_time.to_le_bytes());
        body.extend_from_slice(&0x21u16.to_le_bytes()); // mod date (1980-01-01, valid)
        body.extend_from_slice(&local_crc.to_le_bytes());
        body.extend_from_slice(&local_compressed.to_le_bytes());
        body.extend_from_slice(&local_uncompressed.to_le_bytes());
        body.extend_from_slice(&(name.len() as u16).to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes()); // extra len
        body.extend_from_slice(name);
        body.extend_from_slice(&stored);
        if descriptor {
            body.extend_from_slice(&[0x50, 0x4b, 0x07, 0x08]); // data descriptor signature
            body.extend_from_slice(&crc.to_le_bytes());
            body.extend_from_slice(&compressed_size.to_le_bytes());
            body.extend_from_slice(&uncompressed_size.to_le_bytes());
        }

        // Central-directory header (signature PK\x01\x02).
        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // method
        central.extend_from_slice(&mod_time.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&compressed_size.to_le_bytes());
        central.extend_from_slice(&uncompressed_size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name);
    }

    let cd_offset = body.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    body.extend_from_slice(&central);
    // End of central directory (signature PK\x05\x06).
    body.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    body.extend_from_slice(&0u16.to_le_bytes()); // disk number
    body.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    body.extend_from_slice(&count.to_le_bytes()); // records this disk
    body.extend_from_slice(&count.to_le_bytes()); // total records
    body.extend_from_slice(&cd_size.to_le_bytes());
    body.extend_from_slice(&cd_offset.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes()); // comment len
    body
}

/// A `.tar.gz` of `files`, whose contents list costs a read of the whole file.
pub fn build_tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    use flate2::write::GzEncoder;
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, data) in files {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, *data).expect("append a member");
    }
    builder
        .into_inner()
        .expect("finish the tar")
        .finish()
        .expect("finish the gzip")
}

/// A plain `.tar` of `files` whose names (100 bytes at most) are written as given, `../` ones
/// included, which the `tar` crate's own builder refuses.
pub fn build_raw_tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (name, data) in files {
        let mut header = tar::Header::new_ustar();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend_from_slice(data);
        bytes.resize(bytes.len().next_multiple_of(512), 0);
    }
    bytes.resize(bytes.len() + 1024, 0);
    bytes
}

/// `len` bytes no codec shrinks (a xorshift stream), so an archive of them stays that big.
pub fn incompressible(len: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// A SOLID 7z of `files`: every file in one LZMA2 block, so reaching a member decodes
/// every member before it. The shape a host's one-pass tests need.
pub fn build_solid_7z(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).expect("7z writer");
    let entries: Vec<_> = files
        .iter()
        .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name))
        .collect();
    let readers: Vec<sevenz_rust2::SourceReader<&[u8]>> = files.iter().map(|(_, data)| (*data).into()).collect();
    writer.push_archive_entries(entries, readers).expect("push solid");
    writer.finish().expect("finish 7z").into_inner()
}

// ── AES-encrypted 7z fixtures ────────────────────────────────────────────────
//
// Built with `sevenz-rust2`'s writer (dev-only `compress` + `aes256` features);
// the shipped path stays decode-only. Round-tripping through the same crate the
// read path decodes with is enough to exercise the decrypt seam — 7z AES is a
// fixed spec (`AES256_SHA256`), so the writer output matches what `7z` produces.

/// Builds an AES-256-encrypted 7z with `password`. `encrypt_header` picks the two
/// real shapes `7z` produces: `false` = content-encrypted (`-mhe=off`; the metadata
/// header stays plaintext, so listing needs no password, only extraction does);
/// `true` = header-encrypted (`-mhe=on`; the metadata is itself encrypted, so even
/// listing needs the password). Content methods are `[AES, LZMA2]`: the writer
/// applies the LAST one to the data first, so this compresses, then encrypts, the
/// coder chain `7z a -p` makes (a wrong password then reaches the LZMA2 decoder as
/// garbage, the case the reader must still type `WrongPassword`).
pub fn build_encrypted_7z(files: &[(&str, &[u8])], password: &str, encrypt_header: bool) -> Vec<u8> {
    use sevenz_rust2::{EncoderConfiguration, EncoderMethod};
    let lzma = EncoderConfiguration::new(EncoderMethod::LZMA2);
    encrypted_7z(files, password, encrypt_header, Some(lzma))
}

/// [`build_encrypted_7z`] with nothing compressed, as `7z a -mx=0 -p` makes: a wrong password
/// decrypts to bytes that look like any others, and only each file's checksum tells.
pub fn build_encrypted_stored_7z(files: &[(&str, &[u8])], password: &str) -> Vec<u8> {
    encrypted_7z(files, password, false, None)
}

fn encrypted_7z(
    files: &[(&str, &[u8])],
    password: &str,
    encrypt_header: bool,
    compressor: Option<sevenz_rust2::EncoderConfiguration>,
) -> Vec<u8> {
    use sevenz_rust2::Password;
    use sevenz_rust2::encoder_options::AesEncoderOptions;
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).expect("7z writer");
    let cipher = AesEncoderOptions::new(Password::new(password)).into();
    writer.set_content_methods([cipher].into_iter().chain(compressor).collect());
    writer.set_encrypt_header(encrypt_header);
    for (name, data) in files {
        let entry = sevenz_rust2::ArchiveEntry::new_file(name);
        writer.push_archive_entry(entry, Some(*data)).expect("push entry");
    }
    writer.finish().expect("finish 7z").into_inner()
}

/// The traditional PKWARE ZipCrypto stream cipher (three 32-bit keys). Matches
/// what the `zip` crate decrypts, so a fixture built here round-trips through
/// `by_index_decrypt`.
struct ZipCrypto {
    key0: u32,
    key1: u32,
    key2: u32,
}

impl ZipCrypto {
    fn new(password: &[u8]) -> Self {
        let mut keys = Self {
            key0: 0x1234_5678,
            key1: 0x2345_6789,
            key2: 0x3456_7890,
        };
        for &b in password {
            keys.update(b);
        }
        keys
    }

    fn update(&mut self, byte: u8) {
        self.key0 = crc32_byte(self.key0, byte);
        self.key1 = self
            .key1
            .wrapping_add(self.key0 & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        self.key2 = crc32_byte(self.key2, (self.key1 >> 24) as u8);
    }

    fn keystream_byte(&self) -> u8 {
        let temp = (self.key2 | 2) & 0xffff;
        ((temp.wrapping_mul(temp ^ 1)) >> 8) as u8
    }

    fn encrypt(&mut self, plain: u8) -> u8 {
        let cipher = plain ^ self.keystream_byte();
        self.update(plain);
        cipher
    }
}

/// One CRC-32 table entry, computed on the fly (no static table needed for tiny
/// fixtures).
fn crc32_table(index: u32) -> u32 {
    let mut c = index;
    for _ in 0..8 {
        c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
    }
    c
}

/// One-byte CRC-32 update (the ZipCrypto/zip polynomial).
fn crc32_byte(crc: u32, byte: u8) -> u32 {
    (crc >> 8) ^ crc32_table((crc ^ byte as u32) & 0xff)
}

/// Standard CRC-32 of `data` (init `0xFFFFFFFF`, final inversion) — the value that
/// goes in the zip headers and whose high byte is the ZipCrypto check byte.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = crc32_byte(crc, b);
    }
    !crc
}
