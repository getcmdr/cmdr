//! Whether an `umount` that was turned down could ever have worked for this account.
//!
//! `umount` exits 32 for a busy mount and for one it may not touch alike, and says which only in
//! prose (util-linux 2.39.3, both refusals run as a plain user, 2026-12-23), so the answer comes
//! from who may unmount instead: root, and whoever `/etc/fstab` lets.

use cmdr_local::linux_mounts;

/// The `/etc/fstab` options that let someone who isn't root take a mount away (`mount(8)`).
const USER_OPTIONS: [&str; 4] = ["user", "users", "owner", "group"];

/// Whether only root may unmount the kernel SMB mount at `mount_path`, and we aren't root. `false`
/// for anything else: a drive goes through `udisks2` or a FUSE helper, which have rules of their
/// own. Reads `/proc/mounts` and `/etc/fstab`, ❌ never the mount.
pub(crate) fn only_root_may_unmount(mount_path: &str) -> bool {
    // SAFETY: `geteuid` takes no arguments, touches no memory of ours, and can't fail.
    if unsafe { libc::geteuid() } == 0 {
        return false;
    }
    let is_smb = linux_mounts::mount_entry_for_path(crate::volumes::os_mount_path(mount_path))
        .is_some_and(|mount| crate::volumes::is_smb_fs_type(Some(&mount.fstype)));
    is_smb && !users_may_unmount(&std::fs::read_to_string("/etc/fstab").unwrap_or_default(), mount_path)
}

/// Whether `fstab` lets someone who isn't root unmount `mount_path`.
fn users_may_unmount(fstab: &str, mount_path: &str) -> bool {
    // As the file spells a space, which separates its fields.
    let spelled = mount_path.replace(' ', "\\040");
    fstab
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .any(|line| {
            let mut fields = line.split_whitespace().skip(1);
            fields.next() == Some(&spelled)
                && fields
                    .nth(1)
                    .is_some_and(|options| options.split(',').any(|option| USER_OPTIONS.contains(&option)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FSTAB: &str = "\
# //testnas.local/commented /mnt/commented cifs user 0 0
//testnas.local/media\t/mnt/media\tcifs\tcredentials=/etc/test,uid=1000\t0 0
//testnas.local/photos  /mnt/my\\040photos  cifs  rw,user,noauto  0 0
//testnas.local/docs /mnt/docs cifs users 0 0
//testnas.local/named /mnt/named cifs username=user 0 0
";

    #[test]
    fn a_share_only_root_mounted_is_only_roots_to_unmount() {
        for path in ["/mnt/media", "/mnt/named", "/mnt/commented", "/mnt/by-hand"] {
            assert!(!users_may_unmount(FSTAB, path), "{path}");
        }
    }

    /// There a refusal can be about an open file, so it must not read as missing rights.
    #[test]
    fn a_share_fstab_lets_users_mount_is_theirs_to_unmount() {
        for path in ["/mnt/my photos", "/mnt/docs"] {
            assert!(users_may_unmount(FSTAB, path), "{path}");
        }
    }

    #[test]
    fn a_mount_that_isnt_smb_is_never_a_question_of_rights() {
        assert!(!only_root_may_unmount("/proc"));
    }
}
