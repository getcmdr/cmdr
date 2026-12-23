//! The resource-fork answers on an OS with no resource forks (every one but macOS): every
//! xattr is read whole, so no source leaves a fork behind to stream.

use std::fs::File;

use super::super::ClassOutcome;
use super::super::items::{StagedItem, Xattr};

/// No resource forks here: every xattr is read whole.
pub(crate) fn local_xattrs_leaving_large_fork(file: &File) -> (Vec<Xattr>, Option<u64>) {
    (super::imp::local_xattrs(file), None)
}

/// Never reached: no source here leaves a fork behind.
pub(crate) fn stream_fork(_source: &File, _len: u64, _item: StagedItem<'_>) -> ClassOutcome {
    ClassOutcome::NotApplicable
}

/// Never reached: no file here lists a fork.
#[cfg(cmdr_host)]
pub(crate) fn measure_fork(_file: &File) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Never reached: no file here lists a fork.
#[cfg(cmdr_host)]
pub(crate) fn read_fork_at(_file: &File, _buf: &mut [u8], _position: usize) -> std::io::Result<usize> {
    Err(std::io::ErrorKind::Unsupported.into())
}
