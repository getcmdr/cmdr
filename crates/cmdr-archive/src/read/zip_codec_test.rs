//! The zip compression methods past Deflate: zstd (93), Deflate64 (9), PPMd
//! (98), and xz (95), each decoded in the vendored `rc-zip`
//! (`vendor/rc-zip/CMDR-PATCH.md`) and, encrypted, through the `zip` crate.
//! Round trips against fixtures foreign tools wrote, plus corrupt, truncated,
//! and oversized streams, which must fail typed and never panic or hang.

use super::archive_test::{bytes_source, parse, read_all};
use super::multiformat_test::xz_naming_dictionary;
use super::*;
use crate::test_fixtures::{
    DEFLATE64_7Z_ZIP, FixtureFile, PPMD_XZ_7Z_ZIP, build_zip, build_zipcrypto_zip, deflated, encrypted_entry,
    relabel_stored_entry, stored,
};
use cmdr_fs::rt::Runtime;

#[tokio::test]
async fn reads_zstd_compressed_entry() {
    // Method 93: rc-zip's zstd decoder, the one the vendored rc-zip moved onto
    // `zstd` 0.14 (`vendor/rc-zip/CMDR-PATCH.md`).
    let content: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
    let zip = build_zip(&[FixtureFile {
        method: ::zip::CompressionMethod::Zstd,
        ..deflated("data.bin", content.clone())
    }]);
    let method = u16::from_le_bytes([zip[8], zip[9]]);
    assert_eq!(method, 93, "the fixture's local header must name zstd");
    assert!(zip.len() < content.len() / 10, "the entry must actually be compressed");
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    let mut reader = index.open_read("data.bin", src, None, &Runtime::current()).unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, content);
}

/// A zstd frame of `content`, carrying the optional content checksum when asked.
fn zstd_frame(content: &[u8], checksum: bool) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
    encoder.include_checksum(checksum).unwrap();
    encoder.write_all(content).unwrap();
    encoder.finish().unwrap()
}

/// A one-entry zip whose entry is `stream` labeled as `method`, decoding to `content`.
fn zip_of_raw_stream(stream: Vec<u8>, method: u16, content: &[u8]) -> Vec<u8> {
    let mut zip = build_zip(&[stored("data.bin", stream)]);
    relabel_stored_entry(&mut zip, method, content);
    zip
}

async fn read_entry(zip: Vec<u8>, name: &str) -> Result<Vec<u8>, ArchiveError> {
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    let mut reader = index.open_read(name, src, None, &Runtime::current())?;
    read_all(&mut reader).await.map(|(data, _)| data)
}

#[tokio::test]
async fn reads_zstd_entry_of_several_frames() {
    // Zstd's spec reads concatenated frames as one stream, skippable frames
    // skipped, the way libzstd does. One frame here carries a content checksum.
    let first: Vec<u8> = (0..150_000).map(|i| (i % 241) as u8).collect();
    let second = b"the second frame".repeat(500);
    let mut stream = zstd_frame(&first, true);
    stream.extend_from_slice(&[0x50, 0x2a, 0x4d, 0x18, 5, 0, 0, 0, 1, 2, 3, 4, 5]); // a skippable frame
    stream.extend_from_slice(&zstd_frame(&second, false));
    let content = [first, second].concat();

    let data = read_entry(zip_of_raw_stream(stream, 93, &content), "data.bin")
        .await
        .unwrap();
    assert_eq!(data, content);
}

#[tokio::test]
async fn reads_zstd_entry_with_one_stray_trailing_byte() {
    // Some writers count one byte past the frame into the entry's compressed
    // size (rc-zip's `found-me-zstd.zip` corpus case); libzstd never looked at it.
    let content = b"a zstd entry with a trailer".repeat(100);
    let mut stream = zstd_frame(&content, false);
    stream.push(0);
    let data = read_entry(zip_of_raw_stream(stream, 93, &content), "data.bin")
        .await
        .unwrap();
    assert_eq!(data, content);
}

#[tokio::test]
async fn reads_highly_compressible_zstd_entry_in_bounded_chunks() {
    // 4 MB of zeros compresses to a few hundred bytes: the decoder must still
    // hand it out in bounded chunks rather than inflating it whole.
    let content = vec![0u8; 4_000_000];
    let zip = build_zip(&[FixtureFile {
        method: ::zip::CompressionMethod::Zstd,
        ..deflated("zeros.bin", content.clone())
    }]);
    assert!(
        zip.len() < 2_000,
        "the entry must be tiny compressed: {} bytes",
        zip.len()
    );
    let index = parse(&zip).unwrap();
    let mut reader = index
        .open_read("zeros.bin", bytes_source(zip), None, &Runtime::current())
        .unwrap();
    let (data, chunk_sizes) = read_all(&mut reader).await.unwrap();
    assert!(data == content, "decompressed content must match");
    assert!(chunk_sizes.iter().all(|&n| n <= 128 * 1024), "{chunk_sizes:?}");
}

#[tokio::test]
async fn corrupt_zstd_entry_errors_typed() {
    let content: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
    let mut stream = zstd_frame(&content, false);
    let mid = stream.len() / 2;
    for byte in &mut stream[mid..mid + 16] {
        *byte ^= 0x55;
    }
    let result = read_entry(zip_of_raw_stream(stream, 93, &content), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

#[tokio::test]
async fn truncated_zstd_stream_errors_typed() {
    // The entry's bytes end mid-frame: every byte the zip promises arrived, the
    // frame just isn't complete.
    let content: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
    let mut stream = zstd_frame(&content, true);
    stream.truncate(stream.len() / 2);
    let result = read_entry(zip_of_raw_stream(stream, 93, &content), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

// ---- Deflate64 (method 9) --------------------------------------------------

/// `lines.txt` in [`DEFLATE64_7Z_ZIP`].
fn deflate64_lines() -> Vec<u8> {
    (1..=2000)
        .flat_map(|n| format!("line {n} of a Deflate64 fixture\n").into_bytes())
        .collect()
}

/// `run.bin` in [`DEFLATE64_7Z_ZIP`].
fn deflate64_run() -> Vec<u8> {
    b"cmdr deflate64 ".iter().copied().cycle().take(200_000).collect()
}

fn le16(bytes: &[u8], at: usize) -> usize {
    u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize
}

/// The offset of `name`'s local header.
fn local_header(zip: &[u8], name: &str) -> usize {
    let mut from = 0;
    loop {
        let header = from
            + zip[from..]
                .windows(4)
                .position(|w| w == [0x50, 0x4b, 0x03, 0x04])
                .expect("a local header for the entry");
        let name_len = le16(zip, header + 26);
        if &zip[header + 30..header + 30 + name_len] == name.as_bytes() {
            return header;
        }
        from = header + 4;
    }
}

/// The byte range of `name`'s compressed data, read off its local header.
fn entry_data_range(zip: &[u8], name: &str) -> std::ops::Range<usize> {
    let header = local_header(zip, name);
    let compressed = u32::from_le_bytes(zip[header + 18..header + 22].try_into().unwrap()) as usize;
    let start = header + 30 + le16(zip, header + 26) + le16(zip, header + 28);
    start..start + compressed
}

#[tokio::test]
async fn reads_deflate64_entries() {
    let zip = DEFLATE64_7Z_ZIP.to_vec();
    for (name, content) in [("lines.txt", deflate64_lines()), ("run.bin", deflate64_run())] {
        assert_eq!(le16(&zip, local_header(&zip, name) + 8), 9, "{name} must be Deflate64");
        assert_eq!(read_entry(zip.clone(), name).await.unwrap(), content, "{name}");
    }

    // Plain Deflate can't read `lines.txt`, so the fixture really leans on what
    // only Deflate64 defines. 7-Zip happened to write `run.bin` in the subset the
    // two share.
    let data = entry_data_range(&zip, "lines.txt");
    let mut plain = Vec::new();
    let inflated = std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(&zip[data]), &mut plain);
    assert!(
        inflated.is_err() || plain != deflate64_lines(),
        "plain Deflate must not decode it"
    );
}

#[tokio::test]
async fn reads_encrypted_deflate64_entry() {
    // The decrypt path runs through the `zip` crate, which needs Deflate64 of its own.
    let zip = DEFLATE64_7Z_ZIP.to_vec();
    let index = parse(&zip).unwrap();
    assert!(index.get("secret.txt").unwrap().encrypted);
    let mut reader = index
        .open_read("secret.txt", bytes_source(zip), Some("fixture-pw"), &Runtime::current())
        .unwrap();
    let expected: Vec<u8> = (1..=300)
        .flat_map(|n| format!("secret line {n} of a Deflate64 fixture\n").into_bytes())
        .collect();
    assert_eq!(read_all(&mut reader).await.unwrap().0, expected);
}

#[tokio::test]
async fn encrypted_entry_of_a_method_the_decrypt_path_lacks_is_unsupported() {
    // The `zip` crate decrypts, but decodes only the methods it was built with
    // (no zstd in a shipped build, and no LZMA, method 14, in any): a method this
    // build can't read, not an I/O fault.
    let mut zip = build_zipcrypto_zip(&[encrypted_entry("secret.lzma", "payload")], "pw");
    let central = zip.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    for at in [8, central + 10] {
        zip[at..at + 2].copy_from_slice(&14u16.to_le_bytes());
    }
    let index = parse(&zip).unwrap();
    let result = match index.open_read("secret.lzma", bytes_source(zip), Some("pw"), &Runtime::current()) {
        Ok(mut reader) => read_all(&mut reader).await.map(|_| ()),
        Err(err) => Err(err),
    };
    assert!(matches!(result, Err(ArchiveError::Unsupported(_))), "got {result:?}");
}

#[tokio::test]
async fn corrupt_deflate64_entry_errors_typed() {
    let mut zip = DEFLATE64_7Z_ZIP.to_vec();
    let data = entry_data_range(&zip, "lines.txt");
    let mid = data.start + data.len() / 2;
    for byte in &mut zip[mid..mid + 16] {
        *byte ^= 0x55;
    }
    let result = read_entry(zip, "lines.txt").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

#[tokio::test]
async fn truncated_deflate64_entry_errors_typed() {
    // The file ends inside the entry's data.
    let zip = DEFLATE64_7Z_ZIP.to_vec();
    let index = parse(&zip).unwrap();
    let data = entry_data_range(&zip, "lines.txt");
    let src = bytes_source(zip[..data.start + data.len() / 2].to_vec());
    let mut reader = index.open_read("lines.txt", src, None, &Runtime::current()).unwrap();
    let result = read_all(&mut reader).await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");

    // Every promised byte arrives, but the Deflate64 stream inside stops halfway.
    let stream = zip[data.start..data.start + data.len() / 2].to_vec();
    let result = read_entry(zip_of_raw_stream(stream, 9, &deflate64_lines()), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

// ---- PPMd (method 98) and xz (method 95) -----------------------------------

/// `ppmd-o4.txt`, `ppmd-o8.txt`, `ppmd-o12.txt`, and `xz.txt` in [`PPMD_XZ_7Z_ZIP`].
fn ppmd_xz_lines() -> Vec<u8> {
    (1..=600)
        .flat_map(|n| format!("line {n} of a PPMd fixture\n").into_bytes())
        .collect()
}

/// `secret-ppmd.txt` and `secret-xz.txt` in [`PPMD_XZ_7Z_ZIP`].
fn ppmd_xz_secret() -> Vec<u8> {
    (1..=300)
        .flat_map(|n| format!("secret line {n} of a PPMd fixture\n").into_bytes())
        .collect()
}

/// Text whose contexts rarely repeat (hex digits of a multiplicative hash), so a
/// PPMd model fills fast.
fn hash_lines(count: u32) -> Vec<u8> {
    (1..=count)
        .flat_map(|n| format!("{:08x}\n", n.wrapping_mul(2_654_435_761)).into_bytes())
        .collect()
}

/// A zip of one `data.bin` entry the `zip` crate wrote with `method` at `level`.
/// For PPMd, level 1 is model order 4 in 1 MiB.
fn zip_written_as(method: ::zip::CompressionMethod, level: i64, content: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let options = ::zip::write::SimpleFileOptions::default()
        .compression_method(method)
        .compression_level(Some(level));
    let mut writer = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer.start_file("data.bin", options).unwrap();
    writer.write_all(content).unwrap();
    writer.finish().unwrap().into_inner()
}

#[tokio::test]
async fn reads_ppmd_entries_7zip_wrote() {
    // 7-Zip's levels pick the model order and restore method: -mx=1 is order 4
    // restart, -mx=5 order 8 restart, -mx=9 order 12 cut-off.
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    for (name, props) in [
        ("ppmd-o4.txt", 0x0003),
        ("ppmd-o8.txt", 0x0007),
        ("ppmd-o12.txt", 0x100b),
    ] {
        assert_eq!(le16(&zip, local_header(&zip, name) + 8), 98, "{name} must be PPMd");
        assert_eq!(le16(&zip, entry_data_range(&zip, name).start), props, "{name}'s model");
        assert_eq!(read_entry(zip.clone(), name).await.unwrap(), ppmd_xz_lines(), "{name}");
    }
}

#[tokio::test]
async fn reads_xz_entry_7zip_wrote() {
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    assert_eq!(le16(&zip, local_header(&zip, "xz.txt") + 8), 95, "xz.txt must be xz");
    assert_eq!(read_entry(zip, "xz.txt").await.unwrap(), ppmd_xz_lines());
}

#[tokio::test]
async fn reads_encrypted_ppmd_and_xz_entries_7zip_wrote() {
    // WinZip AES (method 99) over PPMd and xz: the `zip` crate decrypts and
    // decodes them with its own `ppmd` and `xz` features.
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    let index = parse(&zip).unwrap();
    for name in ["secret-ppmd.txt", "secret-xz.txt"] {
        assert!(index.get(name).unwrap().encrypted, "{name}");
        let mut reader = index
            .open_read(name, bytes_source(zip.clone()), Some("fixture-pw"), &Runtime::current())
            .unwrap();
        assert_eq!(read_all(&mut reader).await.unwrap().0, ppmd_xz_secret(), "{name}");
    }
}

#[tokio::test]
async fn reads_ppmd_entry_whose_model_fills_and_restarts() {
    // The `zip` crate's level 1 is order 4 in a 1 MiB model, which this hash
    // text outgrows, so the model restarts mid-entry. Its compressed bytes also
    // outnumber what the entry fsm buffers (256 KiB), so the decoder runs on
    // partial input for most of the entry.
    let content = hash_lines(80_000);
    let zip = zip_written_as(::zip::CompressionMethod::Ppmd, 1, &content);
    let data = entry_data_range(&zip, "data.bin");
    assert_eq!(le16(&zip, data.start), 0x0003, "order 4, 1 MiB");
    assert!(data.len() > 256 * 1024, "{} compressed bytes", data.len());
    assert!(read_entry(zip.clone(), "data.bin").await.unwrap() == content);

    // Until a model fills, its size changes nothing; a 2 MiB one misreading the
    // stream proves the 1 MiB one filled.
    let mut bigger_model = zip[data.clone()].to_vec();
    bigger_model[..2].copy_from_slice(&0x0013u16.to_le_bytes());
    let result = read_entry(zip_of_raw_stream(bigger_model, 98, &content), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

#[tokio::test]
async fn reads_highly_compressible_ppmd_and_xz_entries_in_bounded_chunks() {
    // 4 MB of zeros compresses to a few KB: the decoders must still hand it out
    // in bounded chunks.
    let content = vec![0u8; 4_000_000];
    for method in [::zip::CompressionMethod::Ppmd, ::zip::CompressionMethod::Xz] {
        let zip = zip_written_as(method, 1, &content);
        assert!(
            zip.len() < 20_000,
            "{method:?} must be tiny compressed: {} bytes",
            zip.len()
        );
        let index = parse(&zip).unwrap();
        let mut reader = index
            .open_read("data.bin", bytes_source(zip), None, &Runtime::current())
            .unwrap();
        let (data, chunk_sizes) = read_all(&mut reader).await.unwrap();
        assert!(data == content, "{method:?} content must match");
        assert!(
            chunk_sizes.iter().all(|&n| n <= 128 * 1024),
            "{method:?}: {chunk_sizes:?}"
        );
    }
}

#[tokio::test]
async fn corrupt_ppmd_and_xz_entries_error_typed() {
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    for name in ["ppmd-o8.txt", "xz.txt"] {
        let mut zip = zip.clone();
        let data = entry_data_range(&zip, name);
        let mid = data.start + data.len() / 2;
        for byte in &mut zip[mid..mid + 16] {
            *byte ^= 0x55;
        }
        let result = read_entry(zip, name).await;
        assert!(
            matches!(result, Err(ArchiveError::Corrupt(_))),
            "{name}: got {result:?}"
        );
    }
}

#[tokio::test]
async fn truncated_ppmd_and_xz_streams_error_typed() {
    // Every byte the zip promises arrives, but the stream inside stops halfway.
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    for (name, method) in [("ppmd-o12.txt", 98), ("xz.txt", 95)] {
        let data = entry_data_range(&zip, name);
        let stream = zip[data.start..data.start + data.len() / 2].to_vec();
        let result = read_entry(zip_of_raw_stream(stream, method, &ppmd_xz_lines()), "data.bin").await;
        assert!(
            matches!(result, Err(ArchiveError::Corrupt(_))),
            "{name}: got {result:?}"
        );
    }
}

#[tokio::test]
async fn ppmd_entry_with_hostile_properties_errors_typed() {
    // Order 1 (below PPMd's minimum of 2), an unknown restore method, and a
    // stream that ends inside its own header.
    for stream in [vec![0x00, 0x00, 1, 2, 3, 4], vec![0x03, 0x20, 1, 2, 3, 4], vec![0x03]] {
        let result = read_entry(zip_of_raw_stream(stream.clone(), 98, b"payload"), "data.bin").await;
        assert!(
            matches!(result, Err(ArchiveError::Corrupt(_))),
            "{stream:?}: got {result:?}"
        );
    }
}

#[tokio::test]
async fn xz_entry_naming_a_dictionary_past_the_cap_is_too_large() {
    // The same cap as `.tar.xz` (`format::XZ_MEMORY_LIMIT_KIB`), refused before allocating.
    let stream = xz_naming_dictionary(40);
    let result = read_entry(zip_of_raw_stream(stream, 95, b"payload"), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::TooLarge(_))), "got {result:?}");
}

#[tokio::test]
async fn xz_entry_with_data_after_its_stream_errors_typed() {
    let zip = PPMD_XZ_7Z_ZIP.to_vec();
    let data = entry_data_range(&zip, "xz.txt");
    let mut stream = zip[data].to_vec();
    stream.extend_from_slice(b"junk");
    let result = read_entry(zip_of_raw_stream(stream, 95, &ppmd_xz_lines()), "data.bin").await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}
