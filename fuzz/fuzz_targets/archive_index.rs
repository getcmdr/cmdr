//! Archive browsing and reading: `ArchiveIndex::parse_named` over an in-memory archive in
//! each format (zip via rc-zip, tar under every codec, 7z, LZH, a cabinet, RAR, a package, a single
//! compressed file under every codec), the synthetic-tree walk,
//! and a bounded read of the first few files (every decoder, RAR's compcol ones
//! included, which the compressed and solid RAR seeds reach). Checks the index-level Zip Slip
//! guarantee and the path length limit on every node the tree lists. A tar's and a package's files are read by the
//! one-pass extract too, and both reads must agree, bytes and listed size. A link has no bytes
//! by any route, nothing under it, and a target a link can hold, or none. A RAR whose selector carries
//! [`PASSWORD_BIT`] parses and reads with a password, through the crate's cheap
//! fuzz KDF (`cmdr_archive::fuzzing::cheap_rar_kdf`).
#![no_main]

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_archive::{
    ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource, LinkPointsAt, TarCodec, format_for_name,
};

/// Files read per input, and bytes drained from each. Enough to drive every
/// decoder through its first blocks without letting a bomb dominate the run.
const FILES_READ: usize = 3;
const BYTES_PER_FILE: u64 = 256 * 1024;

/// Links asked for their targets, per input.
const LINKS_ASKED: usize = 8;

/// The longest target `symlink(2)` takes anywhere (`read/link_target.rs::MAX_LINK_TARGET_BYTES`).
const MAX_TARGET_BYTES: usize = 4095;

/// Files a tar's one-pass extract is followed through, for the same reason.
const FILES_EXTRACTED: usize = 32;

/// The longest path the index accepts (`read/name.rs::MAX_ENTRY_PATH_BYTES`).
const MAX_PATH_BYTES: usize = u16::MAX as usize;

/// ❗ Append only: a seed's first byte picks its format by index here (and past
/// the end, a [`COMPRESSED_NAMES`] entry), so an insertion re-routes every
/// committed seed after it. An append shifts only the compressed names, which no
/// committed seed picks.
const FORMATS: [ArchiveFormat; 14] = [
    ArchiveFormat::Zip,
    ArchiveFormat::Tar(TarCodec::Plain),
    ArchiveFormat::Tar(TarCodec::Gzip),
    ArchiveFormat::Tar(TarCodec::Bzip2),
    ArchiveFormat::Tar(TarCodec::Xz),
    ArchiveFormat::Tar(TarCodec::Zstd),
    ArchiveFormat::Tar(TarCodec::Lz4),
    ArchiveFormat::Tar(TarCodec::Brotli),
    ArchiveFormat::Tar(TarCodec::Lzw),
    ArchiveFormat::SevenZ,
    ArchiveFormat::Lha,
    ArchiveFormat::Cab,
    ArchiveFormat::Rar,
    ArchiveFormat::Pkg,
];

/// A single compressed file under every codec, picked by name as the app picks
/// it. The name is also what its one entry falls back to.
const COMPRESSED_NAMES: [&str; 7] = [
    "fuzzed.bin.gz",
    "fuzzed.bin.bz2",
    "fuzzed.bin.xz",
    "fuzzed.bin.zst",
    "fuzzed.bin.lz4",
    "fuzzed.bin.br",
    "fuzzed.bin.Z",
];

/// The selector's high bit hands a RAR [`PASSWORD`], so header decryption, the
/// KDF caps, and the wrong-password blame path get fuzzed; the low seven bits
/// pick the format. Every committed seed before this bit had its high bit clear,
/// so none of them moved. Other formats ignore the bit: 7z's KDF (2^19 SHA-256
/// rounds) would cost each input tens of milliseconds.
const PASSWORD_BIT: u8 = 0x80;
/// The password every `cmdr*` RAR fixture is encrypted with.
const PASSWORD: &str = "test_password_1";

libfuzzer_sys::fuzz_target!(
    init: cmdr_archive::fuzzing::cheap_rar_kdf(),
    |data: &[u8]| {
    let Some((&selector, archive)) = data.split_first() else {
        return;
    };
    let choice = usize::from(selector & !PASSWORD_BIT) % (FORMATS.len() + COMPRESSED_NAMES.len());
    let (format, name) = match FORMATS.get(choice) {
        Some(format) => (*format, "fuzzed.archive"),
        None => {
            let name = COMPRESSED_NAMES[choice - FORMATS.len()];
            (format_for_name(name).expect("a compressed suffix"), name)
        }
    };
    let password = (selector & PASSWORD_BIT != 0 && format == ArchiveFormat::Rar).then_some(PASSWORD);
    let archive = if format == ArchiveFormat::Pkg && !archive.starts_with(b"xar!") {
        cmdr_archive::fuzzing::package(archive)
    } else {
        archive.to_vec()
    };
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(archive));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime with no drivers always builds");
    // The parse reads through the source synchronously, but the tar and 7z stores
    // hand decoding to `spawn_blocking`, so everything runs inside the runtime.
    runtime.block_on(async {
        let Ok(index) = ArchiveIndex::parse_named(Arc::clone(&source), format, password, name, None) else {
            return;
        };
        let mut files = Vec::new();
        let mut links = Vec::new();
        let mut pending = vec![String::new()];
        while let Some(dir) = pending.pop() {
            for node in index.list(&dir).unwrap_or_default() {
                let path = node.path;
                assert!(
                    !path.split('/').any(|c| matches!(c, "" | "." | "..")),
                    "the tree lists an unsafe path: {path:?}"
                );
                assert!(
                    path.len() <= MAX_PATH_BYTES,
                    "the tree lists a path past the length limit: {} bytes",
                    path.len()
                );
                let expected = if dir.is_empty() {
                    node.name
                } else {
                    format!("{dir}/{}", node.name)
                };
                assert_eq!(path, expected, "a node's path disagrees with where the tree lists it");
                if node.is_symlink {
                    assert!(
                        !node.is_dir && index.list(&path).is_none_or(|children| children.is_empty()),
                        "a link is a folder too, or holds something: {path:?}"
                    );
                    links.push(path);
                } else if node.is_dir {
                    pending.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        for path in links.iter().take(LINKS_ASKED) {
            assert!(
                index
                    .open_read(path, Arc::clone(&source), password, runtime.handle())
                    .is_err(),
                "a link opens like a file: {path:?}"
            );
            match index
                .link_target(path, Arc::clone(&source), password, runtime.handle())
                .await
            {
                Ok(Some(LinkPointsAt::Target(target))) => assert!(
                    !target.is_empty() && target.len() <= MAX_TARGET_BYTES && !target.contains('\0'),
                    "a link's target is one no link can hold: {path:?} -> {target:?}"
                ),
                Ok(None) => panic!("a listed link says it's no link: {path:?}"),
                Ok(Some(LinkPointsAt::Unreadable)) | Err(_) => {}
            }
        }
        // The formats with parsers of ours around every byte.
        let is_ours = matches!(format, ArchiveFormat::Tar(_) | ArchiveFormat::Pkg);
        let mut read_alone = HashMap::new();
        for path in files.into_iter().take(FILES_READ) {
            let Ok(mut reader) = index.open_read(&path, Arc::clone(&source), password, runtime.handle()) else {
                continue;
            };
            let mut bytes = Vec::new();
            let mut ended = false;
            while reader.bytes_read() < BYTES_PER_FILE {
                match reader.next_chunk().await {
                    Some(Ok(chunk)) => bytes.extend_from_slice(&chunk),
                    Some(Err(_)) => break,
                    None => {
                        ended = true;
                        break;
                    }
                }
            }
            if is_ours && ended {
                assert_eq!(
                    index.get(&path).and_then(|node| node.size),
                    Some(bytes.len() as u64),
                    "a file read to its end isn't as long as it's listed: {path:?}"
                );
            }
            read_alone.insert(path, bytes);
        }
        // A format read out of order (a zip) has no one-pass extract: it's empty.
        let mut extract = index.open_members_extract(&[""], source, password, runtime.handle());
        for _ in 0..if is_ours { FILES_EXTRACTED } else { FILES_READ } {
            let Ok(Some(member)) = extract.next_member().await else {
                break;
            };
            assert!(
                index
                    .get(&member.inner_path)
                    .is_some_and(|node| !node.is_symlink && !node.is_dir),
                "the one-pass extract hands out a link or a folder as a file: {:?}",
                member.inner_path
            );
            let mut bytes = Vec::new();
            while (bytes.len() as u64) < BYTES_PER_FILE
                && let Ok(Some(chunk)) = extract.next_chunk().await
            {
                bytes.extend_from_slice(&chunk);
            }
            if is_ours && let Some(alone) = read_alone.get(&member.inner_path) {
                let both = alone.len().min(bytes.len());
                assert!(
                    alone[..both] == bytes[..both],
                    "the one-pass extract gives a file other bytes than reading it: {:?}",
                    member.inner_path
                );
            }
        }
    });
    }
);
