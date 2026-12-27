//! The one-frame write's condition and limit. What a failed one leaves is
//! `small_write_test.rs`. End-to-end writes are `write_stream_integration_test.rs`; the
//! frames they cost are `wire_shape_integration_test.rs`.

use super::*;
use crate::volume::test_support::*;

/// The one-frame write's condition: the boundary is inclusive, and an empty file is
/// NOT single-shot (it has no WRITE to compound with, so it takes the streaming
/// writer's create+finish).
#[test]
fn only_a_write_that_fits_one_compound_frame_is_single_shot() {
    assert!(!fits_one_compound_write(65_536, 0), "an empty file has no WRITE");
    assert!(fits_one_compound_write(65_536, 1));
    assert!(fits_one_compound_write(65_536, 65_536), "the limit itself fits");
    assert!(
        !fits_one_compound_write(65_536, 65_537),
        "one byte over needs two WRITEs"
    );
    assert!(
        fits_one_compound_write(8 * 1024 * 1024, 65_537),
        "a server that negotiated a bigger WRITE takes bigger files in one shot"
    );
}

/// A small file never streams at a real name, even after smb2's `quick_write_limit`
/// moved (the upload rate changed or expired, or the credit window shrank), so that
/// name keeps `max_write`; a staging temp follows the limit as it is now.
#[test]
fn a_small_file_never_streams_at_a_real_name() {
    let max_write = 8 * 1024 * 1024;
    let shrunk = 29 * 65_536;

    assert_eq!(one_frame_write_limit(false, max_write, shrunk), max_write);
    assert_eq!(one_frame_write_limit(true, max_write, shrunk), shrunk);
    assert_eq!(one_frame_write_limit(true, max_write, max_write), max_write);
    assert_eq!(
        one_frame_write_limit(true, max_write, 0),
        0,
        "a tiny window streams every temp"
    );
}

/// No live session means no promise. ❌ Never answer from the size alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disconnected_share_promises_nothing_about_single_shot_writes() {
    let vol = make_test_volume();
    assert!(!vol.write_is_single_shot(StreamLength::Known(10)).await);
    assert!(vol.supports_unknown_length_writes());
    assert!(!vol.write_is_single_shot(StreamLength::Unknown).await);
}
