//! Which processes have something open under a folder, from `/proc`.
//!
//! Every read here is of a link's text or of `/proc` itself, ❌ never of what a link points at, so a
//! share whose server is gone can't block the walk. It sees what this account may look into: its
//! own processes, sandboxed ones included, but not the few that shut themselves off from others
//! (`prctl(PR_SET_DUMPABLE)`, as `ssh-agent` does). A file that's only memory-mapped goes unseen, as
//! in macOS's walk: listing a process's mappings can block on a process that's stuck in one.

use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use cmdr_local::linux_mounts;

use super::super::super::holders::{HolderKind, VolumeHolder};
use super::gvfs_clients;

/// What the kernel puts after the path of an open file that was deleted.
const DELETED: &[u8] = b" (deleted)";

/// The processes with a file or folder open under `root`, working in it, or running a program
/// from it: whatever keeps a drive from unmounting. `None` when `/proc` can't be listed.
pub(super) fn pids_under(root: &Path) -> Option<Vec<u32>> {
    pids_where(|pid| is_under(pid, |link| links_under(link, root)))
}

/// The processes an unmount of the GVFS share at `share_root` would cut off: [`pids_under`] it,
/// under any other place a sandbox or a container sees the share at, and those with a file there
/// open through GVFS itself, without its FUSE mount. `None` when `/proc` can't be listed.
///
/// ❗ Cmdr itself counts only for a file it's WRITING. Everything else it holds is read-only and
/// can last: a viewer window keeps its file open for as long as it's up, and a listing stuck on a
/// dead share never ends. Either would keep the share mounted for good, and cutting it off loses
/// nothing.
pub(super) fn pids_using_share(share_root: &Path) -> Option<Vec<u32>> {
    pids_using(share_root, &gvfs_clients::open_file_sockets(share_root))
}

/// [`pids_using_share`], given the `sockets` that stand for a file open through GVFS itself.
fn pids_using(share_root: &Path, sockets: &HashSet<u32>) -> Option<Vec<u32>> {
    let ours = std::process::id();
    let our_mounts = fs::read_link("/proc/self/ns/mnt").ok();
    let gvfs = share_root
        .parent()
        .and_then(Path::to_str)
        .and_then(linux_mounts::mount_device_at);
    pids_where(|pid| {
        if pid == ours {
            return we_write_under(share_root);
        }
        let elsewhere = match gvfs {
            Some(gvfs) if fs::read_link(format!("/proc/{pid}/ns/mnt")).ok() != our_mounts => {
                // Text the kernel makes up, so a dead share can't hold this up either.
                let mounts = fs::read_to_string(format!("/proc/{pid}/mountinfo")).unwrap_or_default();
                places_of(share_root, gvfs, &linux_mounts::parse_mountinfo_from_content(&mounts))
            }
            _ => Vec::new(),
        };
        let is_there =
            |target: &Path| target.starts_with(share_root) || elsewhere.iter().any(|place| target.starts_with(place));
        let is_open_through_gvfs = |target: &Path| {
            gvfs_clients::socket_inode(target).is_some_and(|inode| sockets.contains(&inode))
                && !gvfs_clients::is_gvfs_itself(pid)
        };
        is_under(pid, |link| {
            fs::read_link(link).is_ok_and(|target| is_there(&target) || is_open_through_gvfs(&target))
        })
    })
}

/// Where a process with a mount table of its own sees the share at `share_root`, given the device
/// of GVFS's one mount. Bubblewrap and rootless containers put the share, or a folder of it,
/// wherever they like, and the kernel spells their open files their way.
fn places_of(share_root: &Path, gvfs: u64, mounts: &[linux_mounts::MountDevice]) -> Vec<PathBuf> {
    let Some(share) = share_root.file_name().map(|name| Path::new("/").join(name)) else {
        return Vec::new();
    };
    mounts
        .iter()
        .filter(|mount| mount.device == gvfs)
        .filter_map(|mount| {
            let mountpoint = Path::new(&mount.mountpoint);
            // All of GVFS, or the share itself, is mounted there.
            if let Ok(below) = share.strip_prefix(&mount.root) {
                return Some(mountpoint.join(below));
            }
            // A folder of the share is.
            Path::new(&mount.root)
                .starts_with(&share)
                .then(|| mountpoint.to_path_buf())
        })
        .collect()
}

fn pids_where(counts: impl Fn(u32) -> bool) -> Option<Vec<u32>> {
    let pids = cmdr_fs::dir_read::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    Some(pids.filter(|&pid| counts(pid)).collect())
}

fn is_under(pid: u32, is_there: impl Fn(&Path) -> bool) -> bool {
    let process = PathBuf::from(format!("/proc/{pid}"));
    ["cwd", "exe"].iter().any(|link| is_there(&process.join(link)))
        || open_descriptors(&process).any(|descriptor| is_there(&descriptor))
}

fn we_write_under(root: &Path) -> bool {
    open_descriptors(Path::new("/proc/self")).any(|descriptor| {
        links_under(&descriptor, root)
            && descriptor
                .file_name()
                .and_then(|number| fs::read_to_string(Path::new("/proc/self/fdinfo").join(number)).ok())
                // Closed in the meantime.
                .is_some_and(|info| is_for_writing(&info))
    })
}

/// Whether a `/proc/<pid>/fdinfo` entry, which prints the open flags in octal, is of a file open
/// for writing. One without flags counts: ❌ never cut off what can't be told.
fn is_for_writing(fdinfo: &str) -> bool {
    fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
        .is_none_or(|flags| flags & libc::O_ACCMODE != libc::O_RDONLY)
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
