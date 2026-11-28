//! Archive browsing and reading: `ArchiveIndex::parse_named` over an in-memory archive in
//! each format (zip via rc-zip, tar under every codec, 7z, LZH, a cabinet, a single
//! compressed file under every codec), the synthetic-tree walk,
//! and a bounded read of the first few files. Checks the index-level Zip Slip
//! guarantee on every node the tree lists.
#![no_main]

use std::sync::Arc;

use cmdr_archive::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource, TarCodec, format_for_name};

/// Files read per input, and bytes drained from each. Enough to drive every
/// decoder through its first blocks without letting a bomb dominate the run.
const FILES_READ: usize = 3;
const BYTES_PER_FILE: u64 = 256 * 1024;

/// ❗ Append only: a seed's first byte picks its format by index here (and past
/// the end, a [`COMPRESSED_NAMES`] entry), so an insertion re-routes every
/// committed seed after it. An append shifts only the compressed names, which no
/// committed seed picks.
const FORMATS: [ArchiveFormat; 12] = [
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

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&selector, archive)) = data.split_first() else {
        return;
    };
    let choice = usize::from(selector) % (FORMATS.len() + COMPRESSED_NAMES.len());
    let (format, name) = match FORMATS.get(choice) {
        Some(format) => (*format, "fuzzed.archive"),
        None => {
            let name = COMPRESSED_NAMES[choice - FORMATS.len()];
            (format_for_name(name).expect("a compressed suffix"), name)
        }
    };
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(archive.to_vec()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime with no drivers always builds");
    // The parse reads through the source synchronously, but the tar and 7z stores
    // hand decoding to `spawn_blocking`, so everything runs inside the runtime.
    runtime.block_on(async {
        let Ok(index) = ArchiveIndex::parse_named(Arc::clone(&source), format, None, name, None) else {
            return;
        };
        let mut files = Vec::new();
        let mut pending = vec![String::new()];
        while let Some(dir) = pending.pop() {
            for node in index.list(&dir).unwrap_or_default() {
                let path = node.path;
                assert!(
                    !path.split('/').any(|c| matches!(c, "" | "." | "..")),
                    "the tree lists an unsafe path: {path:?}"
                );
                let expected = if dir.is_empty() {
                    node.name
                } else {
                    format!("{dir}/{}", node.name)
                };
                assert_eq!(path, expected, "a node's path disagrees with where the tree lists it");
                if node.is_dir {
                    pending.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        for path in files.into_iter().take(FILES_READ) {
            let Ok(mut reader) = index.open_read(&path, Arc::clone(&source), None, runtime.handle()) else {
                continue;
            };
            while reader.bytes_read() < BYTES_PER_FILE {
                match reader.next_chunk().await {
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break,
                }
            }
        }
    });
});
