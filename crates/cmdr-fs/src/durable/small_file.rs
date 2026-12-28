//! Replacing one small file (a settings store, a note) so that a crash or a power cut leaves the old
//! content or the new one, never a torn file.

use std::io::Write;
use std::path::Path;

use crate::log_private::LogPrivate;

/// Writes `content` to `path` durably: write the bytes to `tmp`, fsync the temp file, rename
/// it over `path`, then fsync the parent directory so the rename itself survives a power loss.
///
/// `fs::write(tmp) + fs::rename(tmp, path)` alone is atomic against *process* death (the rename
/// swaps the directory entry as a unit) but NOT against a power loss / hard crash: the rename can
/// land in the filesystem journal while the temp's data blocks are still only in the page cache,
/// leaving the destination zero-length or torn. The two fsyncs close that window. This mirrors the
/// data-loss-class write discipline in `LocalPosixVolume::write_from_stream` (the
/// copy/move path that survives eject/sleep/power-loss).
///
/// A rename refused because another program may hold `path` open is retried for
/// about 300 ms (`RENAME_RETRY_PAUSES`), so a scanner's brief look doesn't drop the save; a hold
/// that outlasts it comes back as the rename's `Err`. That wait is on the caller's thread.
///
/// The caller owns the temp-path convention (it picks `tmp`) so each store keeps its existing
/// stale-temp recovery (`state_recovery::remove_leftover_temp`). The parent-directory fsync is best-effort: some
/// filesystems reject opening a directory for fsync, so a failure there is logged and ignored
/// rather than failing the whole write (the file's data is already durable at that point).
pub fn durable_write_json(path: &Path, tmp: &Path, content: &str) -> std::io::Result<()> {
    {
        let mut file = std::fs::File::create(tmp)?;
        file.write_all(content.as_bytes())?;
        // fsync the temp's data + metadata before the rename so the bytes are on disk, not just
        // in the page cache, when the directory entry swaps.
        file.sync_all()?;
    }

    retry_while(
        || std::fs::rename(tmp, path),
        held_by_another_program,
        &RENAME_RETRY_PAUSES,
    )?;

    // Best-effort: fsync the parent directory so the rename (the new directory entry) is durable
    // too. Logged and ignored on failure, matching `LocalPosixVolume`'s parent-dir fsync.
    if let Some(parent) = path.parent() {
        match super::open_dir_to_sync(parent).and_then(|dir| dir.sync_all()) {
            Ok(()) => {}
            Err(e) => log::debug!(
                target: "write_durability",
                "durable_write_json: parent dir fsync skipped for {}: {e}",
                LogPrivate::dir_path(parent)
            ),
        }
    }

    Ok(())
}

/// The pauses between tries of `durable_write_json`'s rename while another program holds the
/// destination open, about 300 ms in all. On Windows, an indexer, a backup tool, or an antivirus
/// scanner often opens a freshly changed file without delete sharing for a moment, and a rename
/// over it is refused meanwhile; on POSIX a rename over an open file goes through (#1502).
const RENAME_RETRY_PAUSES: [std::time::Duration; 5] = [
    std::time::Duration::from_millis(10),
    std::time::Duration::from_millis(20),
    std::time::Duration::from_millis(40),
    std::time::Duration::from_millis(80),
    std::time::Duration::from_millis(160),
];

/// Whether `err` may be another program holding the file open: Windows' sharing and lock
/// violations (`InUseByAnotherApp`, a class only Windows produces), and `ERROR_ACCESS_DENIED`,
/// which a replace over a file held without delete sharing answers. On Unix that class is a
/// lasting `EACCES`, retried anyway: asking per OS would put a cfg outside a platform seam, and
/// a refused save in Cmdr's own data dir costs the pauses once.
fn held_by_another_program(err: &std::io::Error) -> bool {
    use crate::os_error::OsErrorClass;
    matches!(
        OsErrorClass::of_io(err),
        Some(OsErrorClass::InUseByAnotherApp | OsErrorClass::AccessDenied)
    )
}

/// Runs `attempt`, and again after each of `pauses` while it fails in a way `transient` calls
/// passing. Answers the first success, the first lasting failure, or the last failure once the
/// pauses run out.
fn retry_while(
    mut attempt: impl FnMut() -> std::io::Result<()>,
    transient: fn(&std::io::Error) -> bool,
    pauses: &[std::time::Duration],
) -> std::io::Result<()> {
    let mut pauses = pauses.iter();
    loop {
        match attempt() {
            Err(e) if transient(&e) => match pauses.next() {
                Some(pause) => std::thread::sleep(*pause),
                None => return Err(e),
            },
            done => return done,
        }
    }
}

#[cfg(test)]
#[path = "small_file_test.rs"]
mod tests;
