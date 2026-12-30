//! macOS, Linux, and the browser: no alternate data streams. (An extended attribute has its own
//! carrying, `crate::metadata`.)

use std::fs::File;
use std::path::Path;

/// No item holds one here.
#[inline]
pub fn holds_extra_stream(_file: &File) -> bool {
    false
}

/// No item holds one here.
#[inline]
pub fn holds_extra_stream_at(_path: &Path) -> bool {
    false
}

/// No item holds one here.
#[inline]
pub fn holds_another_programs_stream(_file: &File) -> bool {
    false
}

/// No item holds one here.
#[inline]
pub fn holds_another_programs_stream_at(_path: &Path) -> bool {
    false
}

/// No item holds one here, so there's nothing to fail at.
///
/// # Errors
///
/// Never here.
#[inline]
pub fn try_holds_extra_stream_at(_path: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// No item holds one here, so there's nothing to fail at.
///
/// # Errors
///
/// Never here.
#[inline]
pub fn try_holds_another_programs_stream_at(_path: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// No item holds one here, so none stays behind.
#[inline]
pub fn carry_other_streams(_from: &File, _to: &File) -> bool {
    true
}

/// No item holds one here, so none stays behind.
#[inline]
pub fn carry_other_streams_at(_from: &Path, _to: &Path) -> bool {
    true
}

/// No item holds one here, so a copy lacks none.
#[inline]
pub fn wears_every_stream_of(_copy: &Path, _original: &Path) -> bool {
    true
}

/// No volume keeps them here.
pub fn volume_of_open_keeps_extra_streams(_file: &File) -> Option<bool> {
    None
}

pub(crate) fn keeps_extra_streams(_path: &Path) -> Option<bool> {
    None
}
