//! Resolving a path to its OS filesystem-type string.
//!
//! The platform-specific half of filesystem identity. The classification itself
//! (`FilesystemKind`, `MaxFileSize`, `FilesystemInfo`, and the kind → limit map)
//! is platform-free and lives in `cmdr_fs::filesystem_kind`; callers name it
//! there. Also the "is this on a network mount?" question asked of the same
//! probe.

use cmdr_fs::filesystem_kind::{FilesystemInfo, mount_is_local_disk};
#[cfg(doc)]
use cmdr_fs::filesystem_kind::{FilesystemKind, MaxFileSize};

/// One mount probe: the filesystem a path lives on, plus the mount's source
/// (`/dev/disk3s1`, `//me@nas/share`, whatever a FUSE mount chose). `None`
/// source when the probe couldn't resolve the mount.
pub struct MountProbe {
    /// The filesystem the path lives on.
    pub info: FilesystemInfo,
    /// The mount's source, `None` when the probe couldn't resolve the mount.
    pub source: Option<String>,
    /// A Windows `DRIVE_REMOVABLE` drive (a USB stick, an SD card). Always `false` on macOS
    /// and Linux, which don't ask: a listing watch's coverage is the one reader.
    pub on_removable_drive: bool,
}

/// Detects the filesystem at `path` by resolving its mount and reading the OS
/// filesystem-type string, then classifying it.
///
/// Returns [`FilesystemKind::Other`] / [`MaxFileSize::Unknown`] when the type
/// can't be resolved, so the write guard never blocks on a guess.
///
/// macOS resolves via `statfs.f_fstypename`; other Unix via `/proc/mounts`, at the path with its
/// links resolved (`statfs` follows them itself).
/// The single `statfs` is fast on local mounts (the only ones that reach the
/// local-FS copy/move path); a hung network mount would already have stalled the
/// preceding free-space query on the same destination.
pub fn detect_filesystem_for_path(path: &std::path::Path) -> FilesystemInfo {
    probe_mount_for_path(path).info
}

/// [`detect_filesystem_for_path`] plus the mount's source, from the same single probe.
#[cfg(target_os = "macos")]
pub fn probe_mount_for_path(path: &std::path::Path) -> MountProbe {
    let mount = super::statfs::get_mount_info(&path.to_string_lossy());
    let (raw, source) = match mount {
        Some(m) => (Some(m.fs_type), Some(m.source)),
        None => (None, None),
    };
    MountProbe {
        info: FilesystemInfo::from_raw_type(raw),
        source,
        on_removable_drive: false,
    }
}

/// [`detect_filesystem_for_path`] plus the mount's source, from the same single probe.
#[cfg(target_os = "linux")]
pub fn probe_mount_for_path(path: &std::path::Path) -> MountProbe {
    // The table is matched by the path's text, so `~/stick` linking to `/media/me/STICK` would
    // answer for the home folder's disk.
    let resolved = path.canonicalize();
    let entry = super::linux_mounts::mount_entry_for_path(resolved.as_deref().unwrap_or(path));
    let (raw, source) = match entry {
        Some(e) => (Some(e.fstype), Some(e.device)),
        None => (None, None),
    };
    MountProbe {
        info: FilesystemInfo::from_raw_type(raw),
        source,
        on_removable_drive: false,
    }
}

/// [`detect_filesystem_for_path`] on Windows: the volume's filesystem name (`NTFS`, `FAT32`,
/// `exFAT`, `ReFS`) from `GetVolumeInformationW`, for a fixed or removable drive only. A mapped
/// network drive reports the server's `NTFS` too, so it stays unknown (`Other`, and network to
/// [`is_network`]); no source string, since Windows has no mount device to name.
#[cfg(target_os = "windows")]
pub fn probe_mount_for_path(path: &std::path::Path) -> MountProbe {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW};

    /// `GetDriveTypeW`'s `DRIVE_REMOVABLE` and `DRIVE_FIXED` (`WindowsProgramming`'s
    /// constants, a feature this crate doesn't otherwise need).
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    /// The NUL-terminated root (`Q:\`) of the drive letter `path` starts with, in either
    /// spelling or verbatim (`Q:\x`, `Q:/x`, `\\?\Q:\x`); `None` for a UNC path.
    fn drive_letter_root(path: &Path) -> Option<Vec<u16>> {
        let text = path.to_str()?;
        let text = text.strip_prefix(r"\\?\").unwrap_or(text);
        let mut chars = text.chars();
        let letter = chars.next().filter(char::is_ascii_alphabetic)?;
        (chars.next() == Some(':')).then(|| format!("{letter}:\\").encode_utf16().chain(Some(0)).collect())
    }

    /// The filesystem name of the local volume holding `path` and whether it's a removable
    /// drive; `None` for a network or optical drive, or when Windows can't say.
    fn local_filesystem_name(path: &Path) -> Option<(String, bool)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // The volume root is never longer than the path itself (plus its trailing `\`).
        let mut root = vec![0u16; wide.len().max(261) + 1];
        let root_len = u32::try_from(root.len()).ok()?;
        // SAFETY: `wide` is NUL-terminated and `root` holds `root_len` units.
        if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root_len) } == 0 {
            // A `subst` drive has no volume path (`ERROR_INVALID_PARAMETER`), yet its letter
            // answers `GetDriveTypeW` and `GetVolumeInformationW` as its target drive does
            // (`DRIVE_FIXED`, `NTFS`, verified on Windows 10 22H2 with `subst Q:` over a `C:`
            // folder, 2026-11-21), so the letter's root stands in.
            root = drive_letter_root(path)?;
        }
        // SAFETY: `root` is the NUL-terminated root `GetVolumePathNameW` wrote.
        let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
        if drive_type != DRIVE_FIXED && drive_type != DRIVE_REMOVABLE {
            return None;
        }
        // `MAX_PATH + 1`, the documented maximum for the filesystem name.
        let mut name = [0u16; 261];
        let name_len = u32::try_from(name.len()).ok()?;
        // SAFETY: every out pointer is null (not wanted) except `name`, which holds its length.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name_len,
            )
        };
        if ok == 0 {
            return None;
        }
        let len = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
        Some((String::from_utf16_lossy(&name[..len]), drive_type == DRIVE_REMOVABLE))
    }

    let local = cmdr_fs::disk::openable(path)
        .ok()
        .and_then(|path| local_filesystem_name(&path));
    let on_removable_drive = local.as_ref().is_some_and(|(_, removable)| *removable);
    MountProbe {
        info: FilesystemInfo::from_raw_type(local.map(|(name, _)| name)),
        source: None,
        on_removable_drive,
    }
}

#[cfg(all(test, target_os = "windows"))] // A Windows drive and `GetDriveTypeW`, the probe's Windows arm.
mod windows_tests {
    use super::*;
    use std::path::Path;

    /// A listing watch's coverage asks this of the folder in every spelling it may hold.
    #[test]
    fn a_folder_on_the_system_drive_probes_local_in_every_spelling() {
        let windows = std::env::var("SystemRoot").expect("SystemRoot is set on Windows");
        assert!(!path_is_on_network_mount(Path::new(&windows)));
        assert!(!path_is_on_network_mount(Path::new(&windows.replace('\\', "/"))));
        assert!(!path_is_on_network_mount(Path::new(&format!(r"\\?\{windows}"))));
    }
}

/// Whether `path` sits on anything but a known local disk: a network share (SMB,
/// NFS, AFP, WebDAV, ...), a FUSE or cloud mount (`pcloudfs`, rclone, sshfs), or a
/// mount the probe couldn't resolve.
///
/// One `statfs` (a `/proc/mounts` read on Linux), so ❌ never call it in a loop
/// over entries or on a hot read path: it can block for as long as the mount
/// takes to answer. The index's `mount_facts` is one caller (the walker
/// choice); `watcher::start_watching` asks the same probe (plus its removable flag),
/// deciding a watch's [`WatchCoverage`](cmdr_fs::volume::WatchCoverage) once at arm time
/// rather than per query. Both want the same answer: a remote tree can't be walked at local
/// speed, and its other writers never reach FSEvents.
pub fn path_is_on_network_mount(path: &std::path::Path) -> bool {
    is_network(&probe_mount_for_path(path))
}

/// "Network" here means "not a known local disk" (`cmdr_fs::filesystem_kind::mount_is_local_disk`), so
/// FUSE and cloud mounts count too. Split out so one probe can answer both of
/// the index's `mount_facts` questions.
pub fn is_network(probe: &MountProbe) -> bool {
    !mount_is_local_disk(probe.source.as_deref(), probe.info.raw_type.as_deref())
}

#[cfg(all(test, target_os = "linux"))] // `/proc/mounts`, matched by the path's text.
mod linux_tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    #[test]
    fn a_path_through_a_link_answers_for_the_disk_it_leads_to() {
        let dir = TestDir::new("probe-through-a-link");
        let link = dir.join("link");
        std::os::unix::fs::symlink("/proc", &link).unwrap();
        for path in [link.clone(), link.join("self")] {
            assert_eq!(
                detect_filesystem_for_path(&path).raw_type.as_deref(),
                Some("proc"),
                "{path:?}"
            );
        }
        // One that leads nowhere answers for the disk the link is on.
        let dangling = dir.join("dangling");
        std::os::unix::fs::symlink("/nowhere/at/all", &dangling).unwrap();
        assert_eq!(
            detect_filesystem_for_path(&dangling).raw_type,
            detect_filesystem_for_path(&dir).raw_type
        );
    }
}
