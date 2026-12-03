//! The byte scan.

use std::sync::atomic::AtomicBool;

use super::READ_CHUNK;
use super::bytes::{byte_verdict, first_difference};
use super::text_test::Bytes;
use super::{ByteVerdict, CompareError, CompareSide};
use crate::ViewerError;
use crate::source::ByteSource;

fn scan(a: &[u8], b: &[u8]) -> Option<u64> {
    let len = a.len().min(b.len()) as u64;
    first_difference(
        &Bytes(a.to_vec()),
        &Bytes(b.to_vec()),
        len,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect("scans")
}

#[test]
fn identical_bytes_have_no_difference() {
    let data = vec![7u8; 3 * READ_CHUNK + 11];
    assert_eq!(scan(&data, &data), None);
    assert_eq!(scan(b"", b""), None);
}

#[test]
fn a_difference_either_side_of_a_chunk_seam_is_found_at_its_offset() {
    for at in [0, READ_CHUNK - 1, READ_CHUNK, READ_CHUNK + 1, 2 * READ_CHUNK + 5] {
        let a = vec![0u8; 2 * READ_CHUNK + 10];
        let mut b = a.clone();
        b[at] = 1;
        assert_eq!(scan(&a, &b), Some(at as u64), "at {at}");
    }
}

#[test]
fn progress_is_reported_per_chunk() {
    let data = vec![1u8; 2 * READ_CHUNK + 3];
    let mut seen = Vec::new();
    first_difference(
        &Bytes(data.clone()),
        &Bytes(data.clone()),
        data.len() as u64,
        &AtomicBool::new(false),
        &mut |done| seen.push(done),
    )
    .expect("scans");
    assert_eq!(seen, vec![READ_CHUNK as u64, 2 * READ_CHUNK as u64, data.len() as u64]);
}

#[test]
fn a_cancelled_scan_stops() {
    let data = vec![1u8; 10];
    let result = first_difference(
        &Bytes(data.clone()),
        &Bytes(data),
        10,
        &AtomicBool::new(true),
        &mut |_| {},
    );
    assert!(matches!(result, Err(ViewerError::Cancelled)), "got {result:?}");
}

#[test]
fn a_source_that_ends_early_differs_at_its_end() {
    // Claimed 10 bytes each, but one side only holds 6.
    let result = first_difference(
        &Bytes(b"abcdefghij".to_vec()),
        &Bytes(b"abcdef".to_vec()),
        10,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert_eq!(result.expect("scans"), Some(6));
}

#[test]
fn a_size_mismatch_still_scans_the_common_prefix() {
    let verdict = byte_verdict(
        &Bytes(b"same prefix".to_vec()),
        &Bytes(b"same prefix and more".to_vec()),
        (11, 20),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect("scans");
    assert_eq!(
        verdict,
        ByteVerdict {
            left_size: 11,
            right_size: 20,
            first_difference: None,
        }
    );

    let differing = byte_verdict(
        &Bytes(b"abcX".to_vec()),
        &Bytes(b"abcYmore".to_vec()),
        (4, 8),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect("scans");
    assert_eq!(differing.first_difference, Some(3));
}

#[test]
fn a_read_that_fails_names_its_side() {
    struct Broken;
    impl ByteSource for Broken {
        fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<usize, ViewerError> {
            Err(ViewerError::ColdStorage)
        }
    }
    let result = byte_verdict(
        &Bytes(vec![0; 4]),
        &Broken,
        (4, 4),
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(
        matches!(
            result,
            Err(CompareError::Side {
                side: CompareSide::Right,
                error: ViewerError::ColdStorage
            })
        ),
        "got {result:?}"
    );
}
