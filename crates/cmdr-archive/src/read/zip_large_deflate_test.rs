//! A known-good Deflate entry of several hundred MB decodes whole through the
//! vendored `rc-zip`, to rule out a decoder bug behind two reports of a large
//! audio entry in a freshly downloaded zip failing to inflate (ERR-C48MB,
//! ERR-K44ST). Small entries can't reach what only a long stream does: the
//! 32 KiB window wrapping millions of times, and output past every 32-bit
//! boundary a counter could have.
//!
//! The data is made at test time (nothing big in git) and never held whole:
//! the zip is built from a generator, and the read is checked against the
//! same generator's CRC-32 and length, chunk by chunk.
//!
//! `#[ignore]`d: unoptimized `miniz_oxide` takes ~75 s for the round trip
//! (measured 2026-12-09, M-series laptop, `cargo test`), far past the suite's
//! two-second standard (`docs/testing.md`), and a smaller entry no longer
//! tests what it's for. Run it by hand after touching `vendor/rc-zip`'s
//! Deflate path: `cargo nextest run -p cmdr-archive --run-ignored only
//! reads_a_deflate_entry_of_several_hundred_mb_whole`. It passed on the
//! commit that added it, ruling out a decoder bug for ERR-C48MB.

use super::archive_test::{bytes_source, parse};
use cmdr_fs::rt::Runtime;
use std::io::Write as _;

/// How big the entry is: the reports' entries were ~500 MB.
const ENTRY_BYTES: u64 = 512 * 1024 * 1024;

/// What the generator hands out at a time.
const BLOCK: usize = 64 * 1024;

/// Deterministic bytes shaped like a real file to a compressor: runs of
/// words from a small vocabulary (matches at every distance inside the window,
/// so dynamic-Huffman blocks with back-references) between stretches of noise
/// (which the encoder stores or codes as literals, like already-compressed
/// audio).
struct Generator {
    state: u64,
    left: u64,
}

impl Generator {
    fn new(len: u64) -> Self {
        Self {
            state: 0x9E37_79B9_7F4A_7C15,
            left: len,
        }
    }

    fn next_u64(&mut self) -> u64 {
        // xorshift64*: cheap, and the same sequence every run.
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_block(&mut self) -> Option<Vec<u8>> {
        const WORDS: [&[u8]; 8] = [
            b"chapter ",
            b"the ",
            b"audiobook ",
            b"narrator ",
            b"silence\n",
            b"and ",
            b"of ",
            b"track ",
        ];
        if self.left == 0 {
            return None;
        }
        let len = BLOCK.min(usize::try_from(self.left).unwrap_or(BLOCK));
        let mut block = Vec::with_capacity(len + 16);
        let noisy = self.next_u64().is_multiple_of(3);
        while block.len() < len {
            let roll = self.next_u64();
            if noisy {
                block.extend_from_slice(&roll.to_le_bytes());
            } else {
                block.extend_from_slice(WORDS[(roll % 8) as usize]);
            }
        }
        block.truncate(len);
        self.left -= len as u64;
        Some(block)
    }
}

/// A one-entry zip holding `ENTRY_BYTES` of [`Generator`] output, deflated by
/// the `zip` crate (`flate2`, a foreign encoder to rc-zip's decoder), and the
/// entry's CRC-32.
fn large_deflate_zip() -> (Vec<u8>, u32) {
    let mut writer = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Deflated)
        .large_file(false);
    writer.start_file("book.m4b", options).unwrap();
    let mut crc = crc32fast::Hasher::new();
    let mut generator = Generator::new(ENTRY_BYTES);
    while let Some(block) = generator.next_block() {
        crc.update(&block);
        writer.write_all(&block).unwrap();
    }
    (writer.finish().unwrap().into_inner(), crc.finalize())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "slow (~75 s in a debug build): deflates and inflates 512 MiB; run by hand with `--run-ignored only`"]
async fn reads_a_deflate_entry_of_several_hundred_mb_whole() {
    let (zip, expected_crc) = large_deflate_zip();
    let method = u16::from_le_bytes([zip[8], zip[9]]);
    assert_eq!(method, 8, "the fixture's local header must name Deflate");
    assert!(
        (zip.len() as u64) < ENTRY_BYTES,
        "the entry must actually be compressed: {} bytes",
        zip.len()
    );
    let index = parse(&zip).unwrap();
    let mut reader = index
        .open_read("book.m4b", bytes_source(zip), None, &Runtime::current())
        .unwrap();

    let mut crc = crc32fast::Hasher::new();
    let mut read = 0_u64;
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk.unwrap_or_else(|e| panic!("inflate failed at byte {read}: {e:?}"));
        crc.update(&chunk);
        read += chunk.len() as u64;
    }
    assert_eq!(read, ENTRY_BYTES, "every byte comes out");
    assert_eq!(crc.finalize(), expected_crc, "and they're the bytes that went in");
}
