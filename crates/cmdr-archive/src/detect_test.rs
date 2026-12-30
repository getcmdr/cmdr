//! Detection by bytes for a name the person added: every format with a signature,
//! a compressed tar told from one compressed file, and the files that stay plain.

use std::io::Write;

use cmdr_fs::app_path;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::*;
use crate::test_fixtures::{
    build_solid_7z, build_stored_rar, build_zip, cab_fixture, compressed_fixture, compressed_tar_fixture, lha_fixture,
    stored,
};

/// A ustar tar of one file, built with the `tar` crate.
fn tar_of(name: &str, data: &[u8]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_ustar();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(1_700_000_000);
    header.set_cksum();
    builder.append_data(&mut header, name, data).expect("append");
    builder.into_inner().expect("finish tar")
}

/// `plain` wrapped in `compression`, by each codec's encoder (dev-only).
fn compress(compression: Compression, plain: &[u8]) -> Vec<u8> {
    match compression {
        Compression::Gzip => {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(plain).expect("gz");
            enc.finish().expect("gz")
        }
        Compression::Bzip2 => {
            let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
            enc.write_all(plain).expect("bz2");
            enc.finish().expect("bz2")
        }
        Compression::Xz => {
            let mut out = Vec::new();
            let mut enc = lzma_rust2::XzWriter::new(&mut out, lzma_rust2::XzOptions::with_preset(6)).expect("xz");
            enc.write_all(plain).expect("xz");
            enc.finish().expect("xz");
            out
        }
        Compression::Zstd => zstd::encode_all(plain, 3).expect("zstd"),
        Compression::Lz4 => {
            let mut enc = lz4rip::frame::FrameEncoder::new(Vec::new());
            enc.write_all(plain).expect("lz4");
            enc.finish().expect("lz4")
        }
        Compression::Lzw => {
            let mut enc = compcol::io::EncoderWriter::new(Vec::new(), compcol::lzw::Encoder::new());
            enc.write_all(plain).expect("lzw");
            enc.finish().expect("lzw")
        }
        Compression::Brotli => {
            let mut enc = compcol::io::EncoderWriter::new(Vec::new(), compcol::brotli::Encoder::new());
            enc.write_all(plain).expect("br");
            enc.finish().expect("br")
        }
    }
}

/// Bytes no compressor shrinks, deterministic.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect()
}

/// Detection over an in-memory file, as the local confirm reads one.
fn detect(bytes: &[u8]) -> Option<ArchiveFormat> {
    detect_format_with(|len| Ok(bytes[..len.min(bytes.len())].to_vec()))
}

#[test]
fn every_format_with_a_signature_is_found() {
    let cases: Vec<(&str, Vec<u8>, ArchiveFormat)> = vec![
        ("zip", build_zip(&[stored("a.txt", "fake")]), ArchiveFormat::Zip),
        ("empty zip", b"PK\x05\x06".repeat(6), ArchiveFormat::Zip),
        ("rar", build_stored_rar(&[("a.txt", b"fake")]), ArchiveFormat::Rar),
        ("7z", build_solid_7z(&[("a.txt", b"fake")]), ArchiveFormat::SevenZ),
        ("cab", cab_fixture("1").to_vec(), ArchiveFormat::Cab),
        ("pkg", b"xar!\0\x1c\0\x01".to_vec(), ArchiveFormat::Pkg),
        ("lha", lha_fixture("header0").to_vec(), ArchiveFormat::Lha),
        ("tar", tar_of("a.txt", b"fake"), ArchiveFormat::Tar(TarCodec::Plain)),
    ];
    for (what, bytes, format) in cases {
        assert_eq!(detect(&bytes), Some(format), "{what}");
    }
}

#[test]
fn a_compressed_tar_is_told_from_one_compressed_file_in_every_detectable_codec() {
    let tar = tar_of("docs/readme.txt", b"fake readme");
    for compression in DETECTABLE_COMPRESSIONS {
        assert_eq!(
            detect(&compress(compression, &tar)),
            Some(ArchiveFormat::Tar(tar_codec(compression))),
            "tar in {compression:?}"
        );
        assert_eq!(
            detect(&compress(compression, &b"fake notes, not a tar\n".repeat(40))),
            Some(ArchiveFormat::Compressed(compression)),
            "one file in {compression:?}"
        );
        assert_eq!(
            detect(&compress(compression, b"tiny")),
            Some(ArchiveFormat::Compressed(compression)),
            "a stream that ends before a tar block could, in {compression:?}"
        );
    }
}

#[test]
fn the_checked_in_cli_fixtures_detect_as_their_formats() {
    assert_eq!(
        detect(compressed_tar_fixture("sample.tar.lz4")),
        Some(ArchiveFormat::Tar(TarCodec::Lz4))
    );
    assert_eq!(
        detect(compressed_tar_fixture("sample.tar.Z")),
        Some(ArchiveFormat::Tar(TarCodec::Lzw))
    );
    assert_eq!(
        detect(compressed_tar_fixture("sample.taz")),
        Some(ArchiveFormat::Tar(TarCodec::Gzip))
    );
    for (name, compression) in [
        ("notes.txt.gz", Compression::Gzip),
        ("notes.txt.bz2", Compression::Bzip2),
        ("notes.txt.xz", Compression::Xz),
        ("notes.txt.zst", Compression::Zstd),
        ("notes.txt.lz4", Compression::Lz4),
        ("notes.txt.Z", Compression::Lzw),
    ] {
        assert_eq!(
            detect(compressed_fixture(name)),
            Some(ArchiveFormat::Compressed(compression)),
            "{name}"
        );
    }
}

#[test]
fn brotli_has_no_signature_so_a_brotli_file_stays_plain() {
    assert_eq!(detect(compressed_fixture("notes.txt.br")), None);
    assert_eq!(detect(compressed_tar_fixture("sample.tar.br")), None);
}

#[test]
fn text_an_empty_file_and_a_corrupt_stream_behind_real_magic_stay_plain() {
    assert_eq!(detect(b"plain text that names no archive format at all\n"), None);
    assert_eq!(detect(b""), None);
    let mut fake_gzip = vec![0x1f, 0x8b];
    fake_gzip.extend(b"not deflate at all, only a look-alike header".repeat(20));
    assert_eq!(detect(&fake_gzip), None);
}

#[test]
fn a_codec_that_emits_whole_blocks_reads_a_bigger_prefix_and_still_decides() {
    // Noise keeps each block about as big as its input, so the first block spans past
    // the 512-byte first step: the ladder reads on until it decodes.
    let tar = tar_of("noise.bin", &noise(200_000));
    for compression in [Compression::Bzip2, Compression::Zstd] {
        let bytes = compress(compression, &tar);
        let mut asked = Vec::new();
        let found = detect_format_with(|len| {
            asked.push(len);
            Ok(bytes[..len.min(bytes.len())].to_vec())
        });
        assert_eq!(
            found,
            Some(ArchiveFormat::Tar(tar_codec(compression))),
            "{compression:?}"
        );
        assert!(asked.len() > 1, "{compression:?} needed more than one step: {asked:?}");
        assert!(asked.iter().all(|len| DETECT_PREFIX_STEPS.contains(len)));
    }
}

#[test]
fn a_prefix_that_runs_dry_asks_for_more_and_a_read_that_fails_is_no_archive() {
    let bytes = compress(Compression::Bzip2, &tar_of("noise.bin", &noise(200_000)));
    assert_eq!(
        sniff_format(&bytes[..ARCHIVE_MAGIC_PREFIX_LEN], false),
        Sniffed::NeedMore {
            fallback: ArchiveFormat::Compressed(Compression::Bzip2)
        }
    );
    assert_eq!(
        detect_format_with(|_| Err(std::io::Error::other("the read failed"))),
        None
    );
}

#[tokio::test]
async fn detection_through_a_volume_reads_by_position_or_from_a_stream() {
    let path = app_path!("/device/mod.bin");
    let parent = InMemoryVolume::new("Remote");
    parent
        .create_file(path, &build_zip(&[stored("a.txt", "fake")]))
        .await
        .expect("seed");
    assert_eq!(
        detect_format_on(&parent, path, &tokio::runtime::Handle::current()).await,
        Some(ArchiveFormat::Zip)
    );

    let text = app_path!("/device/notes.bin");
    parent.create_file(text, b"plain fake notes").await.expect("seed");
    assert_eq!(
        detect_format_on(&parent, text, &tokio::runtime::Handle::current()).await,
        None
    );

    // An entry of another archive has no positioned reads: the stream's start decides.
    let outer_bytes = build_zip(&[stored("inner.bin", tar_of("a.txt", b"fake"))]);
    let outer_path = app_path!("/device/outer.zip");
    parent.create_file(outer_path, &outer_bytes).await.expect("seed");
    let outer = crate::ArchiveVolume::new_at(
        std::sync::Arc::new(parent) as std::sync::Arc<dyn Volume>,
        outer_path.to_owned(),
        ArchiveFormat::Zip,
        cmdr_fs::volume::host::VolumeHost::detached(),
    );
    let inner = crate::testing::at(outer_path, "inner.bin");
    assert_eq!(
        detect_format_on(&outer, &inner, &tokio::runtime::Handle::current()).await,
        Some(ArchiveFormat::Tar(TarCodec::Plain))
    );
}
