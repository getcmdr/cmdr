//! Which processes have something open under a folder, from `/proc`.
//!
//! Every read here is of a link's text or of `/proc` itself, ❌ never of what a link points at, so a
//! share whose server is gone can't block the walk. It sees what this account may look into: its
//! own processes. A file that's only memory-mapped goes unseen, as in macOS's walk: listing a
//! process's mappings can block on a process that's stuck in one.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::super::super::holders::{HolderKind, VolumeHolder};

/// What the kernel puts after the path of an open file that was deleted.
const DELETED: &[u8] = b" (deleted)";

/// The processes with a file or folder open under `root`, working in it, or running a program
/// from it. `None` when `/proc` can't be listed.
///
/// ❗ Cmdr itself counts only for an open FILE. It lists folders all the time, which an unmount
/// cuts short at no loss, and a listing stuck on a dead share would otherwise keep it mounted.
pub(super) fn pids_under(root: &Path) -> Option<Vec<u32>> {
    let ours = std::process::id();
    let pids = cmdr_fs::dir_read::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    Some(
        pids.filter(|&pid| {
            if pid == ours {
                we_have_a_file_under(root)
            } else {
                is_under(pid, root)
            }
        })
        .collect(),
    )
}

fn is_under(pid: u32, root: &Path) -> bool {
    let process = PathBuf::from(format!("/proc/{pid}"));
    ["cwd", "exe"].iter().any(|link| links_under(&process.join(link), root))
        || open_descriptors(&process).any(|descriptor| links_under(&descriptor, root))
}

fn we_have_a_file_under(root: &Path) -> bool {
    open_descriptors(Path::new("/proc/self")).any(|descriptor| {
        links_under(&descriptor, root)
            && descriptor
                .file_name()
                .and_then(|number| fs::read_to_string(Path::new("/proc/self/fdinfo").join(number)).ok())
                // Closed in the meantime.
                .is_some_and(|info| !is_folder(&info))
    })
}

/// Whether a `/proc/<pid>/fdinfo` entry, which prints the open flags in octal, is of a folder a
/// listing opened.
fn is_folder(fdinfo: &str) -> bool {
    fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
        .is_some_and(|flags| flags & libc::O_DIRECTORY != 0)
}

/// A process's descriptors, or none for one that's gone or another account's.
fn open_descriptors(process: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    cmdr_fs::dir_read::read_dir(process.join("fd"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

fn links_under(link: &Path, root: &Path) -> bool {
    fs::read_link(link).is_ok_and(|target| target.starts_with(root))
}

/// What to call the process: its program's file name, or the kernel's short name for it. `None`
/// once it's gone.
pub(super) fn holder(pid: u32) -> Option<VolumeHolder> {
    let program = fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|exe| {
        let name = exe.file_name()?.as_bytes();
        let name = name.strip_suffix(DELETED).unwrap_or(name);
        Some(String::from_utf8_lossy(name).into_owned())
    });
    let name = match program {
        Some(name) => name,
        None => fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()?
            .trim_end()
            .to_string(),
    };
    Some(VolumeHolder {
        pid,
        name,
        bundle_id: None,
        kind: if pid == std::process::id() {
            HolderKind::Cmdr
        } else {
            HolderKind::Unclassified
        },
    })
}

#[cfg(test)]
#[path = "open_files_test.rs"]
mod tests;
