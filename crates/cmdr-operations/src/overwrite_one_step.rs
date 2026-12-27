//! Whether an Overwrite may go by one replacing rename, and what its refusal
//! means: what `overwrite::stage_and_land_file` asks before it sets anything
//! aside. Why two steps at all: `DETAILS.md` § "When an Overwrite takes two steps".

use std::path::Path;

use cmdr_fs::disk as fs;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_error::OsErrorClass;

/// How [`replace_in_one_step`] went.
pub(super) enum OneStep {
    /// The new file is at the name.
    Landed,
    /// Refused, with both files where they were, in a way setting the original
    /// aside may get past.
    TakesTwo,
    /// It didn't land and two steps wouldn't help: the old file stays at its name.
    Failed(std::io::Error),
}

/// Whether one rename may replace what's at `dest`: a file or a link, on a disk
/// that promises it ([`crate::local_disk::replaces_in_one_step`]), under the very
/// name it's stored by.
///
/// ❗ The name, because a disk that ignores case keeps the OLD file's capitals
/// through a replacing rename (verified on APFS, macOS 27.2.1, `rename(2)`,
/// 2026-12-27), and an Overwrite gives the new one's. Anything that can't be told
/// is a no: two steps are right everywhere.
pub(super) fn goes_in_one_step(dest: &Path) -> bool {
    let (Ok(there), Some(folder), Some(name)) = (fs::symlink_metadata(dest), dest.parent(), dest.file_name()) else {
        return false;
    };
    // A folder on any OS, a Windows junction included.
    if there.is_dir() || !crate::local_disk::replaces_in_one_step(folder) {
        return false;
    }
    if there.is_symlink() {
        // Resolving it would name its target, so the folder says.
        return cmdr_fs::dir_read::read_dir(folder)
            .is_ok_and(|mut entries| entries.any(|entry| entry.is_ok_and(|entry| entry.file_name() == name)));
    }
    fs::canonicalize(dest).is_ok_and(|stored| stored.file_name() == Some(name))
}

/// Runs `land`, the rename of `temp` over `dest`: the name holds the whole old
/// file until it holds the whole new one.
///
/// ❗ Only a refusal that's about the replacing itself earns the two steps (a
/// file another program holds open on Windows, which they word as in use, or a
/// filesystem without the call), and only while the temp is still there to land. A full disk or a failing drive
/// would refuse the second of them too, with the original already off its name.
pub(super) fn replace_in_one_step(temp: &Path, dest: &Path, land: impl FnOnce() -> std::io::Result<()>) -> OneStep {
    let refused = match land() {
        Ok(()) => return OneStep::Landed,
        Err(e) => e,
    };
    let about_replacing = refused.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(
            OsErrorClass::of_io(&refused),
            Some(
                OsErrorClass::InUseByAnotherApp
                    | OsErrorClass::Busy
                    | OsErrorClass::AlreadyExists
                    | OsErrorClass::InvalidArgument
                    | OsErrorClass::NotImplemented
                    | OsErrorClass::Unsupported
                    | OsErrorClass::OperationNotSupported
            )
        );
    if about_replacing && fs::symlink_metadata(temp).is_ok() {
        log::debug!(
            target: "copy",
            "{} can't be replaced in one step ({refused}), so it goes aside first",
            LogPrivate::file_path(dest)
        );
        OneStep::TakesTwo
    } else {
        OneStep::Failed(refused)
    }
}
