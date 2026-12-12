//! The stream decoders against what the real CLIs write, concatenations
//! included, and the zstd frame walk's hostile cases.

use std::io::{Read, Write};

use super::*;
use crate::test_fixtures::{COMPRESSED_NOTES, COMPRESSED_TAIL, compressed_fixture};

fn decode(compression: Compression, bytes: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let mut decoder = open_decoder(compression, Box::new(std::io::Cursor::new(bytes.to_vec())))?;
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

fn concatenated() -> Vec<u8> {
    [COMPRESSED_NOTES, COMPRESSED_TAIL].concat()
}

#[test]
fn every_codec_decodes_what_its_cli_wrote() {
    for (name, compression) in [
        ("notes.txt.gz", Compression::Gzip),
        ("nameless.gz", Compression::Gzip),
        ("notes.txt.bz2", Compression::Bzip2),
        ("notes.txt.xz", Compression::Xz),
        ("notes.txt.zst", Compression::Zstd),
        ("no-size.zst", Compression::Zstd),
        ("notes.txt.lz4", Compression::Lz4),
        ("sized.lz4", Compression::Lz4),
        ("notes.txt.br", Compression::Brotli),
        ("notes.txt.Z", Compression::Lzw),
    ] {
        let decoded = decode(compression, compressed_fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(decoded, COMPRESSED_NOTES, "{name}");
    }
}

#[test]
fn a_concatenation_decodes_whole_as_its_cli_reads_it() {
    // `gunzip`, `xz -d`, `zstd -d`, and `lz4 -d` all read on past the first
    // member; stopping there would silently drop the tail.
    for (name, compression) in [
        ("two-members.txt.gz", Compression::Gzip),
        ("two-streams.txt.xz", Compression::Xz),
        ("two-frames.txt.zst", Compression::Zstd),
        ("two-frames.txt.lz4", Compression::Lz4),
    ] {
        let decoded = decode(compression, compressed_fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(decoded, concatenated(), "{name}");
    }
}

#[test]
fn a_zstd_skippable_frame_is_skipped() {
    // A skippable frame (magic 0x184D2A5?, a length, that many bytes) before the
    // real one, as `pzstd` and some writers put metadata.
    let mut bytes = vec![0x50, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, 0xaa, 0xbb, 0xcc];
    bytes.extend_from_slice(compressed_fixture("notes.txt.zst"));
    assert_eq!(decode(Compression::Zstd, &bytes).expect("decodes"), COMPRESSED_NOTES);
}

#[test]
fn a_zstd_frame_with_a_bad_checksum_fails() {
    // `zstd` writes an XXH64-derived checksum as the frame's last four bytes.
    let mut bytes = compressed_fixture("notes.txt.zst").to_vec();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    assert!(decode(Compression::Zstd, &bytes).is_err());
}

#[test]
fn a_zstd_frame_asking_for_a_huge_window_is_refused_as_too_large() {
    // Magic, a descriptor with no single-segment flag, then a window descriptor
    // of exponent 30 (1 GiB), past the 128 MiB cap, before any allocation.
    let bytes = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0xa0, 0x00, 0x00, 0x00];
    assert!(matches!(
        decode(Compression::Zstd, &bytes),
        Err(ArchiveError::TooLarge(_))
    ));
}

#[test]
fn an_empty_zstd_input_is_corrupt_not_an_empty_file() {
    assert!(matches!(decode(Compression::Zstd, &[]), Err(ArchiveError::Corrupt(_))));
}

#[test]
fn a_truncated_stream_fails_as_corrupt_rather_than_ending_short() {
    for (name, compression) in [
        ("notes.txt.gz", Compression::Gzip),
        ("notes.txt.bz2", Compression::Bzip2),
        ("notes.txt.xz", Compression::Xz),
        ("notes.txt.zst", Compression::Zstd),
        ("notes.txt.lz4", Compression::Lz4),
        ("notes.txt.br", Compression::Brotli),
    ] {
        // Cut at several points (inside the header, mid-data, just before the
        // trailer): wherever the stream ends early, the data is damaged, not the
        // I/O, so it's `Corrupt`.
        let bytes = compressed_fixture(name);
        for cut in [bytes.len() / 3, bytes.len() / 2, bytes.len() - 6, bytes.len() - 1] {
            let err =
                decode(compression, &bytes[..cut]).expect_err(&format!("{name} cut at {cut} decoded without an error"));
            assert!(matches!(err, ArchiveError::Corrupt(_)), "{name} cut at {cut}: {err:?}");
        }
    }
}

/// Delivers `bytes` up to `fails_from`, then fails as a live source would (a
/// share dropping mid-read).
struct FailingReader {
    bytes: std::io::Cursor<Vec<u8>>,
    fails_from: u64,
}

impl Read for FailingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.bytes.position() >= self.fails_from {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let room = (self.fails_from - self.bytes.position()) as usize;
        let len = buf.len().min(room);
        self.bytes.read(&mut buf[..len])
    }
}

#[test]
fn a_source_failure_mid_stream_stays_an_io_fault() {
    // The other half of the damage seam: a decoder whose input failed reports
    // that fault, whatever kind the decoder wraps it in.
    for (name, compression) in [
        ("notes.txt.gz", Compression::Gzip),
        ("notes.txt.bz2", Compression::Bzip2),
        ("notes.txt.xz", Compression::Xz),
        ("notes.txt.zst", Compression::Zstd),
        ("notes.txt.lz4", Compression::Lz4),
        ("notes.txt.br", Compression::Brotli),
        ("notes.txt.Z", Compression::Lzw),
    ] {
        let bytes = compressed_fixture(name).to_vec();
        for fails_from in [0, bytes.len() as u64 / 2] {
            let reader = FailingReader {
                bytes: std::io::Cursor::new(bytes.clone()),
                fails_from,
            };
            let result = open_decoder(compression, Box::new(reader)).and_then(|mut decoder| {
                let mut out = Vec::new();
                decoder.read_to_end(&mut out)?;
                Ok(out)
            });
            assert!(
                matches!(result, Err(ArchiveError::Io { .. })),
                "{name} failing from {fails_from}: {result:?}"
            );
        }
    }
}

#[test]
fn a_tar_decoder_is_the_same_decoder() {
    // `.tar.gz` and a `.gz` share one decoder set; a plain tar passes through.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(b"tar bytes").expect("write");
    let bytes = gz.finish().expect("finish");
    let mut out = Vec::new();
    open_tar_decoder(TarCodec::Gzip, Box::new(std::io::Cursor::new(bytes)))
        .expect("opens")
        .read_to_end(&mut out)
        .expect("decodes");
    assert_eq!(out, b"tar bytes");
    assert_eq!(TarCodec::Plain.compressions(), []);
}
