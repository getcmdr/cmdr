//! The byte scan: where two files first differ. Shared by the compare window's byte
//! verdict and, later, anything else that asks "are these two files the same bytes"
//! (#778, #871).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::ignore_poison::IgnorePoison;

use crate::ViewerError;
use crate::source::ByteSource;

use super::{ByteVerdict, CompareError, CompareSide, READ_CHUNK};

/// The first offset below `len` where `a` and `b` differ, or `None` when their first
/// `len` bytes match. Reads both in [`READ_CHUNK`] pieces, tells `on_progress` how far
/// it got after each, and stops with `Cancelled` once `cancel` is set. A source that
/// ends early differs at its end.
pub fn first_difference(
    a: &dyn ByteSource,
    b: &dyn ByteSource,
    len: u64,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<Option<u64>, ViewerError> {
    let mut left = vec![0u8; READ_CHUNK.min(len as usize)];
    let mut right = vec![0u8; left.len()];
    let mut offset = 0u64;
    while offset < len {
        if cancel.load(Ordering::Relaxed) {
            return Err(ViewerError::Cancelled);
        }
        let want = (len - offset).min(READ_CHUNK as u64) as usize;
        let got_left = a.read_at(offset, &mut left[..want])?;
        let got_right = b.read_at(offset, &mut right[..want])?;
        let common = got_left.min(got_right);
        if let Some(at) = left[..common].iter().zip(&right[..common]).position(|(x, y)| x != y) {
            return Ok(Some(offset + at as u64));
        }
        if common < want {
            return Ok(Some(offset + common as u64));
        }
        offset += want as u64;
        on_progress(offset);
    }
    Ok(None)
}

/// Scans the common prefix of two files of `left_size` and `right_size` bytes. A size
/// mismatch is known up front, but where the bytes first differ is still worth saying.
/// A read that fails names its side.
pub(crate) fn byte_verdict(
    left: &dyn ByteSource,
    right: &dyn ByteSource,
    sizes: (u64, u64),
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<ByteVerdict, CompareError> {
    let (left_size, right_size) = sizes;
    let failed = Mutex::new(None);
    let left = Tagged {
        source: left,
        side: CompareSide::Left,
        failed: &failed,
    };
    let right = Tagged {
        source: right,
        side: CompareSide::Right,
        failed: &failed,
    };
    match first_difference(&left, &right, left_size.min(right_size), cancel, on_progress) {
        Ok(first) => Ok(ByteVerdict {
            left_size,
            right_size,
            first_difference: first,
        }),
        Err(ViewerError::Cancelled) => Err(CompareError::Cancelled),
        Err(error) => Err(CompareError::Side {
            side: (*failed.lock_ignore_poison()).unwrap_or(CompareSide::Left),
            error,
        }),
    }
}

/// A source that remembers its side when a read fails.
struct Tagged<'a> {
    source: &'a dyn ByteSource,
    side: CompareSide,
    failed: &'a Mutex<Option<CompareSide>>,
}

impl ByteSource for Tagged<'_> {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ViewerError> {
        self.source.read_at(offset, buf).inspect_err(|_| {
            self.failed.lock_ignore_poison().get_or_insert(self.side);
        })
    }
}
