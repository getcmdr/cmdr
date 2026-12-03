//! A side read whole, decoded, and split into lines.

use std::sync::Arc;

use super::text::{TextSide, check_size, read_side};
use super::{CompareError, CompareSide, LineEnding, TEXT_COMPARE_MAX_BYTES, TEXT_COMPARE_MAX_LINES};
use crate::ViewerError;
use crate::encoding::FileEncoding;
use crate::source::{ByteSource, OpenedFile};

/// A file held in memory.
pub(super) struct Bytes(pub Vec<u8>);

impl ByteSource for Bytes {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ViewerError> {
        let start = (offset as usize).min(self.0.len());
        let len = buf.len().min(self.0.len() - start);
        buf[..len].copy_from_slice(&self.0[start..start + len]);
        Ok(len)
    }
}

pub(super) fn opened(bytes: &[u8]) -> OpenedFile {
    OpenedFile {
        source: Arc::new(Bytes(bytes.to_vec())),
        total_bytes: bytes.len() as u64,
        file_name: "test.txt".into(),
    }
}

fn read(bytes: &[u8]) -> TextSide {
    read_side(&opened(bytes), CompareSide::Left, &|| false, &mut |_| {}).expect("reads")
}

fn lines(side: &TextSide) -> Vec<(&str, LineEnding)> {
    (0..side.len()).map(|i| (side.line(i), side.ending(i))).collect()
}

#[test]
fn lines_keep_how_they_ended_and_no_empty_line_follows_a_final_break() {
    let side = TextSide::from_text("one\r\ntwo\nthree\r\n".into(), FileEncoding::Utf8);
    assert_eq!(
        lines(&side),
        vec![
            ("one", LineEnding::CrLf),
            ("two", LineEnding::Lf),
            ("three", LineEnding::CrLf)
        ]
    );
}

#[test]
fn a_last_line_without_a_break_ends_in_none_and_a_lone_cr_is_text() {
    let side = TextSide::from_text("a\rb\n\nend".into(), FileEncoding::Utf8);
    assert_eq!(
        lines(&side),
        vec![
            ("a\rb", LineEnding::Lf),
            ("", LineEnding::Lf),
            ("end", LineEnding::None)
        ]
    );
}

#[test]
fn an_empty_file_has_no_lines() {
    assert_eq!(read(b"").len(), 0);
}

#[test]
fn a_utf16_file_with_a_bom_decodes_without_it() {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in "héllo\r\nwörld".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let side = read(&bytes);
    assert_eq!(side.encoding, FileEncoding::Utf16Le);
    assert_eq!(
        lines(&side),
        vec![("héllo", LineEnding::CrLf), ("wörld", LineEnding::None)]
    );
}

#[test]
fn reading_reports_progress_and_stops_when_cancelled() {
    let big = vec![b'x'; 3 * 1024 * 1024 + 7];
    let mut seen = Vec::new();
    read_side(&opened(&big), CompareSide::Left, &|| false, &mut |done| seen.push(done)).expect("reads");
    assert_eq!(seen, vec![1 << 20, 2 << 20, 3 << 20, big.len() as u64]);

    let result = read_side(&opened(&big), CompareSide::Left, &|| true, &mut |_| {});
    assert!(matches!(result, Err(CompareError::Cancelled)), "got {:?}", result.err());
}

#[test]
fn a_side_over_the_size_cap_is_refused_with_both_numbers_before_any_read() {
    let result = check_size(CompareSide::Right, TEXT_COMPARE_MAX_BYTES + 1);
    match result {
        Err(CompareError::TooLargeForText {
            side,
            size,
            lines,
            max_bytes,
            max_lines,
        }) => {
            assert_eq!(side, CompareSide::Right);
            assert_eq!(size, TEXT_COMPARE_MAX_BYTES + 1);
            assert_eq!(lines, None);
            assert_eq!(max_bytes, TEXT_COMPARE_MAX_BYTES);
            assert_eq!(max_lines, TEXT_COMPARE_MAX_LINES);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(check_size(CompareSide::Left, TEXT_COMPARE_MAX_BYTES).is_ok());
}

#[test]
fn a_side_over_the_line_cap_is_refused_with_its_line_count() {
    let many = vec![b'\n'; TEXT_COMPARE_MAX_LINES as usize + 1];
    let result = read_side(&opened(&many), CompareSide::Left, &|| false, &mut |_| {});
    match result {
        Err(CompareError::TooLargeForText { side, size, lines, .. }) => {
            assert_eq!(side, CompareSide::Left);
            assert_eq!(size, many.len() as u64);
            assert_eq!(lines, Some(TEXT_COMPARE_MAX_LINES + 1));
        }
        other => panic!("expected a refusal, got {:?}", other.err()),
    }
}

#[test]
fn a_failed_read_names_its_side() {
    struct Broken;
    impl ByteSource for Broken {
        fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<usize, ViewerError> {
            Err(ViewerError::FileInUse)
        }
    }
    let file = OpenedFile {
        source: Arc::new(Broken),
        total_bytes: 10,
        file_name: "x".into(),
    };
    let result = read_side(&file, CompareSide::Right, &|| false, &mut |_| {});
    assert!(
        matches!(
            result,
            Err(CompareError::Side {
                side: CompareSide::Right,
                error: ViewerError::FileInUse
            })
        ),
        "got {:?}",
        result.err()
    );
}
