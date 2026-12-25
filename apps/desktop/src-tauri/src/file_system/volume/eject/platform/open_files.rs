//! Which processes have something open under a folder, from `/proc`.
//!
//! Every read here is of a link's text or of `/proc` itself, ❌ never of what a link points at, so a
//! share whose server is gone can't block the walk. It sees what this account may look into: its
//! own processes, sandboxed ones included, but not the few that shut themselves off from others
//! (`prctl(PR_SET_DUMPABLE)`, as `ssh-agent` does). A file that's only memory-mapped goes unseen, as
//! in macOS's walk: listing a process's mappings can block on a process that's stuck in one. On a
//! GVFS share neither is lost, only nameless: GVFS says how many files are open ([`Unseen`]).

use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cmdr_local::linux_mounts;

use super::super::super::holders::{HolderKind, VolumeHolder};
use super::gvfs_clients;

/// What the kernel puts after the path of an open file that was deleted.
const DELETED: &[u8] = b" (deleted)";

/// The processes with a file or folder open under `root`, working in it, or running a program
/// from it: whatever keeps a drive from unmounting. `None` when `/proc` can't be listed.
pub(super) fn pids_under(root: &Path) -> Option<Vec<u32>> {
    pids_where(|pid| targets_of(pid).any(|target| target.starts_with(root)))
}

/// How long the scan that names a refusal's holders lets the session bus take: it has 1.5 s in all
/// (`deadlines::HOLDER_BUDGET`), and the walk through `/proc` needs its part.
const SCAN_BUS_LIMIT: Duration = Duration::from_secs(1);

/// What an unmount of a GVFS share would cut off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShareUse {
    /// The processes with something open there: [`pids_under`] the share, under any other place a
    /// sandbox or a container sees it at, and those with a file open through GVFS itself, without
    /// its FUSE mount.
    ///
    /// ❗ Cmdr itself counts only for a file it's WRITING. Everything else it holds is read-only and
    /// can last: a viewer window keeps its file open for as long as it's up, and a listing stuck on
    /// a dead share never ends. Either would keep the share mounted for good, and cutting it off
    /// loses nothing.
    pub(super) pids: Vec<u32>,
    /// Asked only when `pids` is empty: one app is enough to wait for.
    pub(super) unseen: Unseen,
}

/// Whether GVFS has a file of the share open for a process the walk can't see into: one that hides
/// from others, that only has the file memory-mapped, or that hasn't picked its socket up yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unseen {
    Nobody,
    /// Nobody anymore: GVFS keeps a file open for a while after it's closed when the share's server
    /// stopped answering. `gio` won't unmount the share either until it lets go, so what helps is to
    /// wait, ❌ not to close an app.
    LettingGo,
    Somebody,
    /// GVFS or the kernel didn't say.
    CouldntTell,
}

impl ShareUse {
    /// Whether an unmount has to wait. ❌ Never over a "couldn't tell", which would keep the share
    /// mounted for good.
    pub(super) fn is_in_use(&self) -> bool {
        !self.pids.is_empty() || matches!(self.unseen, Unseen::Somebody | Unseen::LettingGo)
    }

    /// The processes to name, or `None` when naming nobody wouldn't mean that nobody is there.
    fn nameable(self) -> Option<Vec<u32>> {
        (!self.pids.is_empty() || matches!(self.unseen, Unseen::Nobody | Unseen::LettingGo)).then_some(self.pids)
    }
}

/// The processes using the GVFS share at `share_root`, for naming them. `None` for "couldn't tell".
pub(super) fn pids_using_share(share_root: &Path) -> Option<Vec<u32>> {
    share_use(share_root, SCAN_BUS_LIMIT)?.nameable()
}

/// Who uses the GVFS share at `share_root`. `None` when `/proc` can't be listed. The session bus
/// gets `bus_limit` to say which process serves the share.
pub(super) fn share_use(share_root: &Path, bus_limit: Duration) -> Option<ShareUse> {
    use_through(
        share_root,
        gvfs_clients::open_file_sockets(share_root, bus_limit),
        |mount| mount.is_some_and(gvfs_clients::fuse_mount_awaits_an_answer),
    )
}

/// [`share_use`], given the `sockets` that each stand for a file open on the share, or `None` when
/// they couldn't be asked for, and whether GVFS's one mount, by its device, `awaits_an_answer`.
fn use_through(
    share_root: &Path,
    sockets: Option<HashSet<u32>>,
    awaits_an_answer: impl Fn(Option<u64>) -> bool,
) -> Option<ShareUse> {
    let ours = std::process::id();
    let our_mounts = fs::read_link("/proc/self/ns/mnt").ok();
    let gvfs = share_root
        .parent()
        .and_then(Path::to_str)
        .and_then(linux_mounts::mount_device_at);
    // ❗ Before the walk: a file of ours that closes meanwhile takes `gvfsd-fuse` a moment to let go of.
    let files_we_read = files_we_have_open_under(share_root);
    let is_open_through_gvfs = |target: &Path| {
        let inode = gvfs_clients::socket_inode(target)?;
        sockets.as_ref()?.contains(&inode).then_some(inode)
    };
    // The sockets whose file is somebody's we've seen, or of no concern here.
    let mut accounted = HashSet::new();
    let mut for_the_fuse_mount = HashSet::new();
    let pids = pids_where(|pid| {
        if pid == ours {
            accounted.extend(targets_of(pid).filter_map(|target| is_open_through_gvfs(&target)));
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
        let mut is_there = false;
        for target in targets_of(pid) {
            is_there |= target.starts_with(share_root) || elsewhere.iter().any(|place| target.starts_with(place));
            if let Some(inode) = is_open_through_gvfs(&target) {
                is_there |= !gvfs_clients::is_gvfs_itself(pid);
                // The one part of GVFS that has files open for others.
                if gvfs_clients::is_the_fuse_mount(pid) {
                    for_the_fuse_mount.insert(inode);
                } else {
                    accounted.insert(inode);
                }
            }
        }
        is_there
    })?;
    let unseen = sockets.as_ref().map_or(Unseen::CouldntTell, |sockets| {
        // With nobody seen, only our own files explain what `gvfsd-fuse` has open. Asked again, since
        // what closed its file during the walk isn't there to be found.
        let unexplained = gvfs_clients::still_open(sockets.difference(&accounted).copied());
        if !pids.is_empty() || unexplained.len() <= files_we_read {
            Unseen::Nobody
        } else if unexplained.is_subset(&for_the_fuse_mount) && awaits_an_answer(gvfs) {
            Unseen::LettingGo
        } else {
            Unseen::Somebody
        }
    });
    Some(ShareUse { pids, unseen })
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

fn pids_where(mut counts: impl FnMut(u32) -> bool) -> Option<Vec<u32>> {
    let pids = cmdr_fs::dir_read::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    Some(pids.filter(|&pid| counts(pid)).collect())
}

/// What a process works in, runs, and has open, as the kernel spells it.
fn targets_of(pid: u32) -> impl Iterator<Item = PathBuf> + use<> {
    let process = PathBuf::from(format!("/proc/{pid}"));
    let descriptors = open_descriptors(&process);
    [process.join("cwd"), process.join("exe")]
        .into_iter()
        .chain(descriptors)
        .filter_map(|link| fs::read_link(link).ok())
}

fn we_write_under(root: &Path) -> bool {
    our_open_flags_under(root).any(is_for_writing)
}

/// How many files Cmdr has open under `root`, ❌ not counting a folder's listing or a mere place in
/// the tree (`O_PATH`), which GVFS has no file open for.
fn files_we_have_open_under(root: &Path) -> usize {
    our_open_flags_under(root)
        .filter(|flags| flags.is_none_or(|flags| flags & (libc::O_DIRECTORY | libc::O_PATH) == 0))
        .count()
}

/// The [`open_flags`] of each of our own descriptors under `root`, but for one closed meanwhile.
fn our_open_flags_under(root: &Path) -> impl Iterator<Item = Option<i32>> + use<'_> {
    open_descriptors(Path::new("/proc/self"))
        .filter(|descriptor| links_under(descriptor, root))
        .filter_map(|descriptor| {
            let fdinfo = Path::new("/proc/self/fdinfo").join(descriptor.file_name()?);
            Some(open_flags(&fs::read_to_string(fdinfo).ok()?))
        })
}

/// The flags a `/proc/<pid>/fdinfo` entry prints in octal, if it has any.
fn open_flags(fdinfo: &str) -> Option<i32> {
    let flags = fdinfo.lines().find_map(|line| line.strip_prefix("flags:"))?;
    i32::from_str_radix(flags.trim(), 8).ok()
}

/// Whether `flags` are of a file open for writing. No flags count: ❌ never cut off what can't be
/// told.
fn is_for_writing(flags: Option<i32>) -> bool {
    flags.is_none_or(|flags| flags & libc::O_ACCMODE != libc::O_RDONLY)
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
