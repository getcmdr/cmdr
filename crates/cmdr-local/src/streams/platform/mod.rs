//! The local streams' per-OS half: the version a resumed read compares, the positional read,
//! the owner-only create mode, and how an error names its path. The stream bodies stay in
//! `streams.rs`, the same on every OS.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::VolumeError;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Which version of a local file a read saw, what a resumed read compares
/// (`Volume::resume_read_stream`).
pub(super) use imp::LocalVersion;
/// Makes a new file owner-only while it streams (`0o600` on POSIX). Windows has no mode, so
/// a new file takes its folder's inherited access there.
pub(super) use imp::owner_only;
/// One positional read at `offset` (`pread`; `ReadFile` with an offset on Windows), which
/// may come back short.
pub(super) use imp::read_at;
/// The path an error or a refusal names: the OS path's text on POSIX, the app path on
/// Windows (`C:/x`, never the `\\?\` form a body opens).
pub(super) use imp::shown;

const _: fn(&File, &Metadata, &Path) -> LocalVersion = LocalVersion::of;
const _: fn(&File, &mut [u8], u64) -> io::Result<usize> = read_at;
const _: fn(&mut OpenOptions) = owner_only;
const _: fn(&Path) -> String = shown;

/// `err` as a `VolumeError` naming [`shown`]`(os)`. An unreachable server keeps its code, so
/// the engine waits for it or stops, ❌ never `NotFound` ([`server_is_out`]).
pub(super) fn error_at(err: &io::Error, os: &Path) -> VolumeError {
    if server_is_out(err) {
        return VolumeError::from_io_without_path(err);
    }
    VolumeError::from_io_at(err, shown(os))
}

/// Whether `err` says a server can't be reached rather than that something is gone. ❗ Rust reads
/// Windows' `ERROR_BAD_NETPATH`, what a link onto a dropped `\\server\share` answers, as
/// `ErrorKind::NotFound` (std's `sys/io/error/windows.rs`, read 2026-12-23), and a link that
/// leads to an absent target is one a transfer quietly leaves out (#2287).
pub(crate) fn server_is_out(err: &io::Error) -> bool {
    OsErrorClass::of_io(err).is_some_and(OsErrorClass::is_transport)
}

#[cfg(all(test, windows))] // Win32 error codes, meaningless elsewhere.
mod windows_error_test {
    use super::*;

    /// `ERROR_BAD_NETPATH` is a server that can't be reached; `ERROR_FILE_NOT_FOUND` and
    /// `ERROR_PATH_NOT_FOUND` are targets that are gone.
    #[test]
    fn an_unreachable_server_is_never_a_missing_file() {
        let at = |code| error_at(&io::Error::from_raw_os_error(code), Path::new(r"C:\link"));
        assert_eq!(io::Error::from_raw_os_error(53).kind(), io::ErrorKind::NotFound);
        assert!(matches!(at(53), VolumeError::IoError { .. }));
        assert!(matches!(at(2), VolumeError::NotFound(_)));
        assert!(matches!(at(3), VolumeError::NotFound(_)));
    }
}
