//! The lz4, brotli, and `compress` tar codecs against what their CLIs wrote
//! (`test-fixtures/compressed-tar/`): a real tar listing, member reads, the
//! one-pass extract, and typed failures on broken streams.

use std::collections::HashMap;

use super::*;
use crate::test_fixtures::{COMPRESSED_TAR_README, COMPRESSED_TAR_TOP, compressed_tar_fixture};
use crate::{ArchiveFormat, ArchiveIndex, BytesSource};

/// Every fixture and the codec its name routes to. `two-frames.tar.lz4` is two
/// LZ4 frames whose boundary falls inside `docs/readme.txt`'s data, so a decoder
/// that stopped at the first frame would cut that member short.
const FIXTURES: [(&str, TarCodec); 4] = [
    ("sample.tar.lz4", TarCodec::Lz4),
    ("two-frames.tar.lz4", TarCodec::Lz4),
    ("sample.tar.br", TarCodec::Brotli),
    ("sample.tar.Z", TarCodec::Lzw),
];

fn parse(codec: TarCodec, bytes: &[u8]) -> Result<(ArchiveIndex, Arc<dyn ArchiveByteSource>), ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Tar(codec), None)?;
    Ok((index, source))
}

async fn read_all(
    index: &ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
    inner: &str,
) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(inner, source, None, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// Parses `bytes` and reads every file in it, returning the first failure. What a
/// user browsing and then copying everything out would hit.
async fn browse_and_read(codec: TarCodec, bytes: &[u8]) -> Result<(), ArchiveError> {
    let (index, source) = parse(codec, bytes)?;
    for inner in ["top.txt", "docs/readme.txt"] {
        read_all(&index, Arc::clone(&source), inner).await?;
    }
    Ok(())
}

#[test]
fn each_name_routes_to_its_tar_codec() {
    for (name, codec) in FIXTURES {
        assert_eq!(crate::format_for_name(name), Some(ArchiveFormat::Tar(codec)), "{name}");
    }
}

#[tokio::test]
async fn each_cli_written_tar_lists_its_members_and_reads_them() {
    for (name, codec) in FIXTURES {
        let (index, source) = parse(codec, compressed_tar_fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let names = |path: &str| -> Vec<String> { index.list(path).unwrap().into_iter().map(|n| n.name).collect() };
        assert_eq!(names(""), ["docs", "top.txt"], "{name}");
        assert_eq!(names("docs"), ["readme.txt"], "{name}");
        assert_eq!(
            index.get("docs/readme.txt").unwrap().size,
            Some(COMPRESSED_TAR_README.len() as u64),
            "{name}: a tar records every member's size"
        );
        assert_eq!(
            read_all(&index, Arc::clone(&source), "docs/readme.txt")
                .await
                .expect(name),
            COMPRESSED_TAR_README,
            "{name}"
        );
        assert_eq!(
            read_all(&index, source, "top.txt").await.expect(name),
            COMPRESSED_TAR_TOP,
            "{name}"
        );
    }
}

#[tokio::test]
async fn each_tar_extracts_whole_in_one_pass() {
    for (name, codec) in FIXTURES {
        let (index, source) = parse(codec, compressed_tar_fixture(name)).expect(name);
        let mut reader = index.open_subtree_extract("", source, None, &Runtime::current());
        let mut got: HashMap<String, Vec<u8>> = HashMap::new();
        while let Some(member) = reader.next_member().await.expect("next_member") {
            let mut data = Vec::new();
            while let Some(chunk) = reader.next_chunk().await.expect("next_chunk") {
                data.extend_from_slice(&chunk);
            }
            got.insert(member.inner_path, data);
        }
        assert_eq!(got.len(), 2, "{name}: {:?}", got.keys());
        assert_eq!(got["docs/readme.txt"], COMPRESSED_TAR_README, "{name}");
        assert_eq!(got["top.txt"], COMPRESSED_TAR_TOP, "{name}");
    }
}

#[tokio::test]
async fn a_truncated_tar_stream_fails_typed_instead_of_ending_short() {
    // Cut mid-`readme.txt`: every codec must surface the short member, `.Z`
    // included, where the tar layer catches it (LZW has no end marker, so its
    // decoder ends quietly). LZ4 types it `Corrupt`; brotli's decoder and the
    // `tar` crate's skip say it as a non-EOF io error, so `Io`. Both reach the user
    // as the same `VolumeError::IoError`.
    for (name, codec) in FIXTURES {
        let bytes = compressed_tar_fixture(name);
        let cut = &bytes[..bytes.len() / 2];
        let err = browse_and_read(codec, cut)
            .await
            .expect_err(&format!("{name} truncated read without an error"));
        assert!(
            matches!(err, ArchiveError::Corrupt(_) | ArchiveError::Io(_)),
            "{name}: got {err:?}"
        );
    }
}

#[tokio::test]
async fn a_corrupt_tar_stream_fails_typed() {
    // Garbage where the stream starts: the decoder refuses it, or decodes it into
    // a tar header that fails its checksum. Never a panic, never a listing.
    for (name, codec) in FIXTURES {
        let mut bytes = compressed_tar_fixture(name).to_vec();
        for byte in &mut bytes[..16] {
            *byte ^= 0x5a;
        }
        let err = browse_and_read(codec, &bytes)
            .await
            .expect_err(&format!("{name} corrupted read without an error"));
        assert!(
            matches!(err, ArchiveError::Corrupt(_) | ArchiveError::Io(_)),
            "{name}: got {err:?}"
        );
    }
}

#[tokio::test]
async fn non_stream_bytes_fail_typed_for_every_new_codec() {
    for codec in [TarCodec::Lz4, TarCodec::Brotli, TarCodec::Lzw] {
        let err = browse_and_read(codec, b"plain text, definitely not a compressed tar")
            .await
            .expect_err(&format!("{codec:?} accepted plain text"));
        assert!(
            matches!(err, ArchiveError::Corrupt(_) | ArchiveError::Io(_)),
            "{codec:?}: got {err:?}"
        );
        // An empty file never routes here (the boundary's magic check refuses
        // it); parsed anyway, it's an empty tar or a typed failure, never a panic.
        match parse(codec, b"") {
            Ok((index, _)) => assert!(index.list("").unwrap().is_empty(), "{codec:?}"),
            Err(err) => assert!(
                matches!(err, ArchiveError::Corrupt(_) | ArchiveError::Io(_)),
                "{codec:?}: got {err:?}"
            ),
        }
    }
}
