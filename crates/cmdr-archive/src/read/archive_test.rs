//! Behaviour tests for the archive reading core, driven against real fixture
//! zips (built in-test) and hostile byte-patched variants.

use std::sync::Arc;

use super::*;
use crate::test_fixtures::{
    DEFLATE64_7Z_ZIP, FixtureFile, build_aes_zip, build_zip, build_zipcrypto_zip, cloak_first_central_name, deflated,
    dir, encrypted_entry, overstate_record_count, patch_equal_len, plain_entry, relabel_stored_entry,
    set_first_entry_encrypted, stored, zip64_stored,
};
use cmdr_fs::rt::Runtime;
use cmdr_fs::testing::TestDir;

fn bytes_source(bytes: Vec<u8>) -> Arc<dyn ArchiveByteSource> {
    Arc::new(BytesSource::new(bytes))
}

fn parse(bytes: &[u8]) -> Result<ArchiveIndex, ArchiveError> {
    let src = BytesSource::new(bytes.to_vec());
    ArchiveIndex::parse(Arc::new(src), ArchiveFormat::Zip, None)
}

fn names(index: &ArchiveIndex, dir_path: &str) -> Vec<String> {
    index.list(dir_path).unwrap().into_iter().map(|n| n.name).collect()
}

async fn read_all(reader: &mut ArchiveEntryReader) -> Result<(Vec<u8>, Vec<usize>), ArchiveError> {
    let mut data = Vec::new();
    let mut chunk_sizes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk?;
        chunk_sizes.push(chunk.len());
        data.extend_from_slice(&chunk);
    }
    Ok((data, chunk_sizes))
}

// ---- Central-directory parse + listing ------------------------------------

#[test]
fn lists_top_level_and_nested_entries() {
    let zip = build_zip(&[
        stored("a.txt", "hello"),
        deflated("dir/b.txt", "world"),
        deflated("dir/sub/c.txt", "deep"),
    ]);
    let index = parse(&zip).unwrap();

    // Directories first, then files, at the root.
    assert_eq!(names(&index, ""), vec!["dir", "a.txt"]);
    assert_eq!(names(&index, "dir"), vec!["sub", "b.txt"]);
    assert_eq!(names(&index, "dir/sub"), vec!["c.txt"]);

    let a = index.get("a.txt").unwrap();
    assert_eq!(a.size, Some(5));
    assert!(!a.is_dir);
    assert!(index.is_directory("dir").unwrap());
    assert!(!index.is_directory("a.txt").unwrap());
    assert!(index.is_directory("nope").is_none());
    assert!(index.exists("dir/sub/c.txt"));
    assert!(!index.exists("dir/missing"));
    // Leading/trailing slashes normalize to the same node.
    assert!(index.get("/dir/b.txt/").is_some());
}

#[test]
fn synthesizes_directories_without_explicit_entries() {
    // Only file entries; the `x/` and `x/y/` directories are implied.
    let zip = build_zip(&[deflated("x/y/z.txt", "zed")]);
    let index = parse(&zip).unwrap();

    assert_eq!(names(&index, ""), vec!["x"]);
    assert_eq!(names(&index, "x"), vec!["y"]);
    assert_eq!(names(&index, "x/y"), vec!["z.txt"]);
    // A synthetic directory has no timestamp.
    assert_eq!(index.get("x").unwrap().modified, None);
    assert!(index.get("x").unwrap().is_dir);
}

#[test]
fn explicit_directory_entry_carries_a_timestamp() {
    let zip = build_zip(&[dir("docs/"), deflated("docs/readme.md", "hi")]);
    let index = parse(&zip).unwrap();
    let docs = index.get("docs").unwrap();
    assert!(docs.is_dir);
    assert!(docs.modified.is_some(), "explicit dir entry should carry an mtime");
    assert_eq!(names(&index, "docs"), vec!["readme.md"]);
}

// ---- Zip Slip (data-safety) -----------------------------------------------

#[test]
fn zip_slip_traversal_entry_is_quarantined_not_browsable() {
    // Build with a placeholder name of equal length, then patch it to a
    // traversal path (the `zip` writer won't emit `..` names directly).
    let mut zip = build_zip(&[stored("safe.txt", "ok"), stored("zz/evil.txt", "pwned")]);
    patch_equal_len(&mut zip, b"zz/evil.txt", b"../evil.txt");

    let index = parse(&zip).unwrap();

    // The traversal entry never enters the tree.
    assert_eq!(names(&index, ""), vec!["safe.txt"]);
    assert!(!index.exists("../evil.txt"));
    assert!(index.get("../evil.txt").is_none());
    // No node's path escapes the archive root.
    // (The only real node besides the root is `safe.txt`.)
    assert!(index.list("").unwrap().iter().all(|n| !n.path.contains("..")));

    // And it's recorded as quarantined for diagnostics.
    let quarantined = index.quarantined();
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].0, "../evil.txt");
    assert_eq!(quarantined[0].1, QuarantineReason::ParentTraversal);
}

// ---- Zip cloaking (GHSA-m665-v7pm-7grj): local and central names disagree ----
//
// Listing and extraction both take an entry's name from the central directory,
// so a cloaked zip extracts exactly what it lists: the local header's name never
// reaches the tree, the sanitizer, or a destination path.

#[tokio::test]
async fn cloaked_entry_lists_and_reads_under_its_central_directory_name() {
    let mut zip = build_zip(&[deflated("cron_worker.sh", "#!/bin/sh\necho pwned\n")]);
    cloak_first_central_name(&mut zip, b"doc_report.pdf");

    let index = parse(&zip).unwrap();
    assert_eq!(names(&index, ""), vec!["doc_report.pdf"]);
    assert!(!index.exists("cron_worker.sh"));

    let mut reader = index
        .open_read("doc_report.pdf", bytes_source(zip), None, &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"#!/bin/sh\necho pwned\n");
}

#[test]
fn cloaked_traversal_in_the_local_header_never_reaches_the_tree() {
    let mut zip = build_zip(&[stored("zz/evil.sh", "pwned")]);
    patch_equal_len(&mut zip, b"zz/evil.sh", b"../evil.sh");
    cloak_first_central_name(&mut zip, b"safe/a.txt");

    let index = parse(&zip).unwrap();
    assert_eq!(names(&index, ""), vec!["safe"]);
    assert_eq!(names(&index, "safe"), vec!["a.txt"]);
    assert!(index.quarantined().is_empty());
}

#[test]
fn cloaked_traversal_in_the_central_directory_is_quarantined() {
    let mut zip = build_zip(&[stored("safe.txt", "ok"), stored("zz/evil.sh", "pwned")]);
    // The second entry's central record is the second hit; cloak via a full patch,
    // then restore the local header's benign name.
    patch_equal_len(&mut zip, b"zz/evil.sh", b"../evil.sh");
    let local = zip.windows(10).position(|w| w == b"../evil.sh").unwrap();
    zip[local..local + 10].copy_from_slice(b"zz/evil.sh");

    let index = parse(&zip).unwrap();
    assert_eq!(names(&index, ""), vec!["safe.txt"]);
    assert_eq!(index.quarantined().len(), 1);
    assert_eq!(index.quarantined()[0].0, "../evil.sh");
}

#[tokio::test]
async fn cloaked_encrypted_entry_decrypts_under_its_central_directory_name() {
    // Encrypted entries read through the `zip` crate's `ZipArchive`, a second
    // reader: it must agree with rc-zip on the name and the bytes.
    let mut zip = build_zipcrypto_zip(&[encrypted_entry("cron_worker.sh", "payload")], "pw");
    cloak_first_central_name(&mut zip, b"doc_report.pdf");

    let index = parse(&zip).unwrap();
    assert_eq!(names(&index, ""), vec!["doc_report.pdf"]);
    let mut reader = index
        .open_read("doc_report.pdf", bytes_source(zip), Some("pw"), &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"payload");
}

// ---- Encrypted / corrupt / not-an-archive → typed errors -------------------

#[tokio::test]
async fn encrypted_entry_is_detected_and_rejected() {
    let mut zip = build_zip(&[deflated("secret.txt", "classified")]);
    set_first_entry_encrypted(&mut zip);

    let index = parse(&zip).unwrap();
    assert!(index.has_encrypted_entries());
    assert!(index.get("secret.txt").unwrap().encrypted);

    // Browsing still worked (name is listed); extraction with no password is
    // rejected with the typed needs-password signal.
    let src = bytes_source(zip);
    let err = index
        .open_read("secret.txt", src, None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::Encrypted), "got {err:?}");
}

// ---- ZipCrypto decryption (legacy PKWARE; the macOS `zip -e` format) --------

#[tokio::test]
async fn zipcrypto_entry_decrypts_with_correct_password() {
    let zip = build_zipcrypto_zip(&[encrypted_entry("secret.txt", "classified payload")], "hunter2");
    let index = parse(&zip).unwrap();
    // rc-zip flags the entry encrypted from the central directory.
    assert!(index.has_encrypted_entries());
    assert!(index.get("secret.txt").unwrap().encrypted);

    let src = bytes_source(zip);
    let mut reader = index
        .open_read("secret.txt", src, Some("hunter2"), &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"classified payload", "correct password must yield the plaintext");
}

#[tokio::test]
async fn zipcrypto_wrong_password_is_typed_wrong_password() {
    let zip = build_zipcrypto_zip(&[encrypted_entry("secret.txt", "classified payload")], "hunter2");
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    // A wrong password is rejected either at open (ZipCrypto's 1-byte check) or,
    // for the ~1/256 that slip through, late at the end-of-stream CRC — both map
    // to the SAME typed WrongPassword the frontend re-prompts on.
    let mut reader = index
        .open_read("secret.txt", src, Some("wrong-password"), &Runtime::current())
        .unwrap();
    let err = read_all(&mut reader).await.unwrap_err();
    assert!(matches!(err, ArchiveError::WrongPassword), "got {err:?}");
}

#[tokio::test]
async fn zipcrypto_no_password_is_the_encrypted_signal() {
    let zip = build_zipcrypto_zip(&[encrypted_entry("secret.txt", "x")], "hunter2");
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    let err = index
        .open_read("secret.txt", src, None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::Encrypted), "got {err:?}");
}

/// The spike's one unverified assumption: rc-zip's central-directory ordinals
/// align with the `zip` crate's `by_index_decrypt` indexing. A mixed archive
/// interleaves encrypted entries at several ordinals with plain ones, each with
/// DISTINCT content — so a misaligned ordinal decrypts the WRONG entry's bytes and
/// is caught by a content mismatch.
///
/// An early duplicate name (`dup.txt` twice, which Python's `zipfile` writes with
/// only a warning) makes the `zip` crate fold both into one slot, shifting every
/// later index by one, so the decrypt path pairs entries by header offset. The
/// tree shows the later twin, the one the `zip` crate keeps too.
#[tokio::test]
async fn zip_crate_ordinals_align_with_rc_zip() {
    let entries = [
        plain_entry("a-plain.txt", "alpha"),
        encrypted_entry("dup.txt", "earlier-twin-body"),
        encrypted_entry("b-secret.txt", "bravo-secret-body"),
        encrypted_entry("dup.txt", "later-twin-body"),
        plain_entry("c-plain.txt", "charlie"),
        encrypted_entry("d-secret.txt", "delta-secret-body"),
        encrypted_entry("e-secret.txt", "echo-secret-body"),
    ];
    let zip = build_zipcrypto_zip(&entries, "pw");
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    // The earlier twin is shadowed in the tree, so there's no path to open it by.
    for entry in entries.iter().filter(|entry| entry.content != b"earlier-twin-body") {
        let password = entry.encrypted.then_some("pw");
        let mut reader = index
            .open_read(&entry.name, Arc::clone(&src), password, &Runtime::current())
            .unwrap();
        let (data, _) = read_all(&mut reader).await.unwrap();
        assert_eq!(
            data, entry.content,
            "entry '{}' decoded wrong bytes — rc-zip/zip-crate ordinal misalignment",
            entry.name
        );
    }
}

#[tokio::test]
async fn mixed_archive_plain_entries_extract_without_password() {
    let zip = build_zipcrypto_zip(
        &[
            plain_entry("open.txt", "readable"),
            encrypted_entry("locked.txt", "secret"),
        ],
        "pw",
    );
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    // The plain entry reads with no password at all.
    let mut reader = index
        .open_read("open.txt", Arc::clone(&src), None, &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"readable");
    // The encrypted sibling still needs one.
    let err = index
        .open_read("locked.txt", src, None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::Encrypted), "got {err:?}");
}

// ---- WinZip AES decryption (AE-2; what `7z -mem=AES256` / recent WinZip make) ----

#[tokio::test]
async fn winzip_aes256_entry_decrypts_with_correct_password() {
    let zip = build_aes_zip(
        &[encrypted_entry("secret.txt", "classified payload")],
        "hunter2",
        ::zip::AesMode::Aes256,
    );
    let index = parse(&zip).unwrap();
    // The AE-x marker method flags the entry encrypted in the central directory.
    assert!(index.has_encrypted_entries());
    assert!(index.get("secret.txt").unwrap().encrypted);

    let src = bytes_source(zip);
    let mut reader = index
        .open_read("secret.txt", src, Some("hunter2"), &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"classified payload", "correct password must yield the plaintext");
}

#[tokio::test]
async fn winzip_aes128_entry_decrypts_with_correct_password() {
    let zip = build_aes_zip(
        &[encrypted_entry("secret.txt", "aes-128 body")],
        "pw",
        ::zip::AesMode::Aes128,
    );
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    let mut reader = index
        .open_read("secret.txt", src, Some("pw"), &Runtime::current())
        .unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, b"aes-128 body");
}

#[tokio::test]
async fn winzip_aes_wrong_password_is_typed_wrong_password() {
    let zip = build_aes_zip(
        &[encrypted_entry("secret.txt", "classified payload")],
        "hunter2",
        ::zip::AesMode::Aes256,
    );
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    // AES carries a 2-byte password-verification value, so a wrong password is
    // caught deterministically at open (no ZipCrypto-style 1/256 false-accept) and
    // surfaces as the typed WrongPassword the frontend re-prompts on.
    let mut reader = index
        .open_read("secret.txt", src, Some("wrong-password"), &Runtime::current())
        .unwrap();
    let err = read_all(&mut reader).await.unwrap_err();
    assert!(matches!(err, ArchiveError::WrongPassword), "got {err:?}");
}

#[tokio::test]
async fn winzip_aes_no_password_is_the_encrypted_signal() {
    let zip = build_aes_zip(&[encrypted_entry("secret.txt", "x")], "hunter2", ::zip::AesMode::Aes256);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    let err = index
        .open_read("secret.txt", src, None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::Encrypted), "got {err:?}");
}

/// The AES analogue of [`zip_crate_ordinals_align_with_rc_zip`]: a mixed archive
/// interleaves AES entries at several ordinals with plain ones, each with DISTINCT
/// content, so a misaligned ordinal decrypts the WRONG entry and a content mismatch
/// catches it. Also confirms plain entries in an AES-bearing archive read with no
/// password.
#[tokio::test]
async fn winzip_aes_mixed_archive_decrypts_each_entry_as_itself() {
    let entries = [
        plain_entry("a-plain.txt", "alpha"),
        encrypted_entry("b-secret.txt", "bravo-secret-body"),
        plain_entry("c-plain.txt", "charlie"),
        encrypted_entry("d-secret.txt", "delta-secret-body"),
    ];
    let zip = build_aes_zip(&entries, "pw", ::zip::AesMode::Aes256);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);
    for entry in &entries {
        let password = entry.encrypted.then_some("pw");
        let mut reader = index
            .open_read(&entry.name, Arc::clone(&src), password, &Runtime::current())
            .unwrap();
        let (data, _) = read_all(&mut reader).await.unwrap();
        assert_eq!(
            data, entry.content,
            "entry '{}' decoded wrong bytes — AES ordinal misalignment",
            entry.name
        );
    }
}

#[test]
fn corrupt_central_directory_is_a_typed_error() {
    let mut zip = build_zip(&[stored("a.txt", "hi")]);
    overstate_record_count(&mut zip);
    let err = parse(&zip).unwrap_err();
    assert!(matches!(err, ArchiveError::Corrupt(_)), "got {err:?}");
}

#[test]
fn non_zip_bytes_are_not_an_archive() {
    let err = parse(b"this is definitely not a zip file, there is no EOCD anywhere").unwrap_err();
    assert!(matches!(err, ArchiveError::NotAnArchive), "got {err:?}");
    // Empty input too.
    assert!(matches!(parse(b"").unwrap_err(), ArchiveError::NotAnArchive));
}

#[tokio::test]
async fn opening_a_directory_or_missing_path_is_a_typed_error() {
    let zip = build_zip(&[deflated("dir/f.txt", "x")]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    let dir_err = index
        .open_read("dir", Arc::clone(&src), None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(dir_err, ArchiveError::IsADirectory(_)), "got {dir_err:?}");
    let missing_err = index.open_read("nope.txt", src, None, &Runtime::current()).unwrap_err();
    assert!(matches!(missing_err, ArchiveError::NotFound(_)), "got {missing_err:?}");
}

// ---- Streaming reads -------------------------------------------------------

#[tokio::test]
async fn streams_large_entry_in_bounded_chunks() {
    // ~300 KiB of compressible data: exercises multi-chunk decompression and
    // proves we never buffer the whole entry (each chunk is bounded).
    let content: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
    let zip = build_zip(&[deflated("big.bin", content.clone())]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    let mut reader = index.open_read("big.bin", src, None, &Runtime::current()).unwrap();
    assert_eq!(reader.total_size(), content.len() as u64);

    let (data, chunk_sizes) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, content, "decompressed content must match");
    assert_eq!(reader.bytes_read(), content.len() as u64);
    assert!(chunk_sizes.len() > 1, "a 300 KiB entry must arrive in several chunks");
    assert!(
        chunk_sizes.iter().all(|&n| n <= 128 * 1024),
        "no chunk may exceed the 128 KiB bound (proves no whole-entry buffer): {chunk_sizes:?}"
    );
}

#[tokio::test]
async fn reads_stored_entry_bytes_exactly() {
    let content = b"stored, not compressed".to_vec();
    let zip = build_zip(&[stored("plain.txt", content.clone())]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    let mut reader = index.open_read("plain.txt", src, None, &Runtime::current()).unwrap();
    let (data, _) = read_all(&mut reader).await.unwrap();
    assert_eq!(data, content);
}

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
    // (no PPMd, method 98, nor zstd in a shipped build): a method this build
    // can't read, not an I/O fault.
    let mut zip = build_zipcrypto_zip(&[encrypted_entry("secret.ppmd", "payload")], "pw");
    let central = zip.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    for at in [8, central + 10] {
        zip[at..at + 2].copy_from_slice(&98u16.to_le_bytes());
    }
    let index = parse(&zip).unwrap();
    let result = match index.open_read("secret.ppmd", bytes_source(zip), Some("pw"), &Runtime::current()) {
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

#[tokio::test]
async fn truncated_entry_data_errors_instead_of_hanging() {
    // Index from the full archive, then read through a source truncated inside
    // the entry's data (the central directory is gone too). The reader must
    // surface a typed error, not spin forever on repeated EOF reads.
    let content: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
    let full = build_zip(&[stored("big.bin", content)]);
    let index = parse(&full).unwrap();

    let truncated = full[..full.len() / 2].to_vec();
    let src = bytes_source(truncated);
    let mut reader = index.open_read("big.bin", src, None, &Runtime::current()).unwrap();

    let result = read_all(&mut reader).await;
    assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "got {result:?}");
}

#[tokio::test]
async fn concurrent_reads_are_independent() {
    let a_content: Vec<u8> = (0..200_000).map(|i| (i % 7) as u8).collect();
    let b_content: Vec<u8> = (0..200_000).map(|i| (i % 13) as u8).collect();
    let zip = build_zip(&[
        deflated("a.bin", a_content.clone()),
        deflated("b.bin", b_content.clone()),
    ]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    // Two readers over one shared source, driven concurrently.
    let mut ra = index
        .open_read("a.bin", Arc::clone(&src), None, &Runtime::current())
        .unwrap();
    let mut rb = index
        .open_read("b.bin", Arc::clone(&src), None, &Runtime::current())
        .unwrap();
    let (a_res, b_res) = tokio::join!(read_all(&mut ra), read_all(&mut rb));

    assert_eq!(a_res.unwrap().0, a_content);
    assert_eq!(b_res.unwrap().0, b_content);
}

// ---- Filename encoding -----------------------------------------------------

#[test]
fn non_utf8_name_is_decoded_best_effort() {
    // Patch an ASCII name to contain a high byte with no UTF-8 flag set, so
    // rc-zip falls back to its heuristic (CP437/Windows-1252) decoder. We don't
    // assert the exact glyph (the heuristic owns that) — only that it decodes to
    // a valid, non-empty name without erroring, and the ASCII parts survive.
    let mut zip = build_zip(&[stored("file_x.txt", "data")]);
    patch_equal_len(&mut zip, b"file_x.txt", b"file_\xe9.txt");

    let index = parse(&zip).unwrap();
    let top = index.list("").unwrap();
    assert_eq!(top.len(), 1);
    let name = &top[0].name;
    assert!(name.starts_with("file_") && name.ends_with(".txt"), "name was {name:?}");
    assert_ne!(
        name, "file_x.txt",
        "the high byte should have decoded to a non-ASCII glyph"
    );
}

// ---- Hostile scale + structural edge cases ---------------------------------

#[test]
fn depth_bomb_entry_is_quarantined_and_archive_stays_browsable() {
    // A single entry nested far past the depth cap would, unguarded, materialize
    // ~one ancestor node per component (a memory-amplification DoS). It must be
    // quarantined at sanitize time — before any tree building — leaving the rest
    // of the archive browsable.
    let deep = vec!["a"; name::MAX_COMPONENT_DEPTH + 50].join("/");
    let zip = build_zip(&[stored("safe.txt", "ok"), stored(deep.clone(), "bomb")]);
    let index = parse(&zip).unwrap();

    // The bomb never enters the tree (no top-level `a`), and the benign file lists.
    assert_eq!(names(&index, ""), vec!["safe.txt"]);
    assert!(!index.exists("a"));
    let quarantined = index.quarantined();
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].0, deep);
    assert_eq!(quarantined[0].1, QuarantineReason::TooDeep);
}

#[test]
fn empty_archive_parses_and_lists_an_empty_root() {
    // A valid zip with zero entries (EOCD only) is not an error.
    let zip = build_zip(&[]);
    let index = parse(&zip).unwrap();
    assert_eq!(index.list("").unwrap(), Vec::new());
    assert!(index.get("").unwrap().is_dir);
    assert!(!index.has_encrypted_entries());
}

#[tokio::test]
async fn file_shadowing_a_directory_path_file_first_drops_the_child() {
    // File `foo` precedes `foo/bar`: first-writer-wins keeps `foo` a file, and
    // `foo/bar` (which can't live under a file) is dropped, not left readable.
    let zip = build_zip(&[stored("foo", "iamafile"), stored("foo/bar", "shadowed")]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    assert_eq!(names(&index, ""), vec!["foo"]);
    assert_eq!(index.is_directory("foo"), Some(false));
    assert!(index.get("foo/bar").is_none());
    // The dropped child must not be readable either (files map stays consistent).
    let err = index
        .open_read("foo/bar", Arc::clone(&src), None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::NotFound(_)), "got {err:?}");
    // The winning file still reads.
    let mut reader = index.open_read("foo", src, None, &Runtime::current()).unwrap();
    assert_eq!(read_all(&mut reader).await.unwrap().0, b"iamafile");
}

#[tokio::test]
async fn file_shadowing_a_directory_path_subfile_first_keeps_the_directory() {
    // Reverse order: `foo/bar` first implies dir `foo`; the later file `foo`
    // yields to the directory, and its bytes are not readable.
    let zip = build_zip(&[stored("foo/bar", "child"), stored("foo", "loser")]);
    let index = parse(&zip).unwrap();
    let src = bytes_source(zip);

    assert_eq!(index.is_directory("foo"), Some(true));
    assert_eq!(names(&index, "foo"), vec!["bar"]);
    let err = index
        .open_read("foo", Arc::clone(&src), None, &Runtime::current())
        .unwrap_err();
    assert!(matches!(err, ArchiveError::IsADirectory(_)), "got {err:?}");
    let mut reader = index.open_read("foo/bar", src, None, &Runtime::current()).unwrap();
    assert_eq!(read_all(&mut reader).await.unwrap().0, b"child");
}

#[tokio::test]
async fn zip64_archive_parses_and_reads() {
    // Force the zip64 layout (zip64 extra field + zip64 EOCD) without a 4 GB
    // payload, to smoke-test rc-zip's zip64 path end to end.
    let zip = build_zip(&[zip64_stored("z.txt", "hello zip64")]);
    let index = parse(&zip).unwrap();
    assert_eq!(names(&index, ""), vec!["z.txt"]);
    assert_eq!(index.get("z.txt").unwrap().size, Some(11));

    let src = bytes_source(zip);
    let mut reader = index.open_read("z.txt", src, None, &Runtime::current()).unwrap();
    assert_eq!(read_all(&mut reader).await.unwrap().0, b"hello zip64");
}

// ---- Index cache -----------------------------------------------------------

#[test]
fn cache_reuses_index_then_invalidates_on_change() {
    let dir = TestDir::new("archive-cache");
    let path = dir.join("archive.zip");
    std::fs::write(&path, build_zip(&[stored("one.txt", "1")])).unwrap();

    let cache = ArchiveIndexCache::new();
    let first = cache.index_for_local(&path, ArchiveFormat::Zip, None).unwrap();
    let second = cache.index_for_local(&path, ArchiveFormat::Zip, None).unwrap();
    assert!(Arc::ptr_eq(&first, &second), "same file must hit the cache");
    assert_eq!(cache.len(), 1);
    assert_eq!(names(&first, ""), vec!["one.txt"]);

    // Rewrite the archive with a different entry set (different size ⇒ new key).
    std::fs::write(&path, build_zip(&[stored("two.txt", "22"), stored("three.txt", "333")])).unwrap();
    let third = cache.index_for_local(&path, ArchiveFormat::Zip, None).unwrap();
    assert!(!Arc::ptr_eq(&first, &third), "an external edit must miss the cache");
    assert_eq!(names(&third, ""), vec!["three.txt", "two.txt"]);

    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn cache_reports_a_typed_error_for_a_non_archive_file() {
    let dir = TestDir::new("archive-bad");
    let path = dir.join("not-an-archive.bin");
    std::fs::write(&path, b"not a zip").unwrap();
    let cache = ArchiveIndexCache::new();
    let err = cache.index_for_local(&path, ArchiveFormat::Zip, None).unwrap_err();
    assert!(matches!(err, ArchiveError::NotAnArchive), "got {err:?}");
}
