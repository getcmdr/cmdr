//! Tells a file its drive can't read from every other way a local copy fails, for an operation that
//! carries on past a failure (`../carry_on.rs`). A copy that stops at its first failure never asks.
//!
//! The copy itself can't say: `copy_file_range`, `copyfile`, and `CopyFileExW` read one drive and write
//! another in one call, and their `EIO` may be either's. So the source is read once more, on its own,
//! from where the copy got to. ❗ Only a read that fails the same way again is a bad spot: one that goes
//! through this time was a drive that's wavering, or the other end.

use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use cmdr_fs::os_error::OsErrorClass;

use crate::state::WriteOperationState;
use crate::types::WriteOperationError;
use crate::wire_paths::engine_text;

/// How much one look at the source reads at once, asking for a cancel in between.
const CHUNK: usize = 256 * 1024;

/// `error`, or the same failure as [`WriteOperationError::SourceDamaged`] when the drive `source` is on
/// can't read the file, which was read up to `read_so_far`.
pub(super) fn told_apart(
    error: WriteOperationError,
    source: &Path,
    read_so_far: u64,
    state: &WriteOperationState,
) -> WriteOperationError {
    let message = match &error {
        WriteOperationError::ReadError { path, message } | WriteOperationError::IoError { path, message }
            if is_about(path, source) =>
        {
            message.clone()
        }
        _ => return error,
    };
    if !cant_be_read(source, read_so_far, state) {
        return error;
    }
    WriteOperationError::SourceDamaged {
        path: engine_text(source),
        message,
    }
}

/// Whether a failure's `path` is `source`. ❗ In either spelling: the app has one of its own for a name that
/// isn't text (`cmdr_fs::app_path::escape`), and the chunked copy names its source as the disk does.
fn is_about(path: &str, source: &Path) -> bool {
    cmdr_fs::native_text::os_path(path) == source || path == engine_text(source)
}

/// Whether the drive answers a read of `source` from the byte `from` on with an I/O failure of its own.
/// ❗ `false` where the OS only passes on what a server said: a share that's going away answers `EIO` too.
fn cant_be_read(source: &Path, from: u64, state: &WriteOperationState) -> bool {
    if crate::local_disk::is_on_network_mount(source) {
        return false;
    }
    let is_the_drives = |error: &std::io::Error| OsErrorClass::of_io(error) == Some(OsErrorClass::Io);
    let mut file = match cmdr_fs::disk::open(source) {
        Ok(file) => file,
        Err(error) => return is_the_drives(&error),
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return false;
    }
    let mut buffer = vec![0u8; CHUNK];
    #[cfg(test)]
    let mut at = from;
    loop {
        if state.stop_or_park_sync() {
            return false;
        }
        #[cfg(test)]
        if let Err(error) = state.scope().host().misread(source, at, CHUNK as u64) {
            return is_the_drives(&error);
        }
        match file.read(&mut buffer) {
            Ok(0) => return false,
            Ok(_read) => {
                #[cfg(test)]
                {
                    at += _read as u64;
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return is_the_drives(&error),
        }
    }
}
