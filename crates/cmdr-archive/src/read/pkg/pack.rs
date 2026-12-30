//! Puts a list and a heap together into a xar archive, for the tests and the fuzz target.

use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

pub(super) fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("packs");
    encoder.finish().expect("packs")
}

/// A package with `document` for a list, whose header says it unpacks to `claimed` bytes.
pub(super) fn with_document(document: &[u8], claimed: u64, heap: &[u8]) -> Vec<u8> {
    let packed = zlib(document);
    let mut package = b"xar!\0\x1c\0\x01".to_vec();
    package.extend((packed.len() as u64).to_be_bytes());
    package.extend(claimed.to_be_bytes());
    package.extend(1_u32.to_be_bytes());
    package.extend(packed);
    package.extend_from_slice(heap);
    package
}

/// The package `data` stands for, for [`crate::fuzzing::package`]: the text of its list, a zero
/// byte, then its heap.
#[cfg(feature = "fuzzing")]
pub(crate) fn of_parts(data: &[u8]) -> Vec<u8> {
    let list = data.iter().position(|byte| *byte == 0).unwrap_or(data.len());
    let heap = data.get(list + 1..).unwrap_or_default();
    with_document(&data[..list], list as u64, heap)
}
