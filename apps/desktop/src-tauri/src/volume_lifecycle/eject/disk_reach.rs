//! How much of a physical disk one eject takes down.
//!
//! Finder's model: Eject takes one volume down and leaves the disk attached while others stay
//! mounted, and the last one takes the disk with it. "Eject all" is the separate request for the
//! whole disk.

use std::path::Path;

use super::EjectScope;
use crate::volumes::disk_units::MountedVolume;

/// What this eject takes down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiskReach {
    /// One volume, with `diskutil unmount`. The disk stays attached.
    ThisVolume,
    /// Everything on the disk, with `diskutil eject`, which powers it down.
    WholeDisk,
}

/// What an eject of the volume at `clicked` takes down, given what's mounted on its disk. Pure.
///
/// `has_a_row` says whether a mount earns a switcher row. ❗ Only those keep the disk up: a mount
/// nobody can see has no row to eject it from, so counting one would leave the person's last
/// visible volume unable to power the disk down. `diskutil eject` takes it along, and if it's held,
/// the eject refuses honestly.
pub(super) fn reach_of(
    scope: EjectScope,
    clicked: &Path,
    mounted: &[MountedVolume],
    has_a_row: impl Fn(&Path) -> bool,
) -> DiskReach {
    let has_another = mounted
        .iter()
        .any(|volume| volume.path != clicked && has_a_row(&volume.path));
    match scope {
        EjectScope::Volume if has_another => DiskReach::ThisVolume,
        EjectScope::Volume | EjectScope::Disk => DiskReach::WholeDisk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounted(path: &str) -> MountedVolume {
        MountedVolume {
            bsd_name: "disk7s1".to_string(),
            whole_unit: 7,
            volume_uuid: None,
            path: crate::volumes::os_mount_path(path).to_path_buf(),
        }
    }

    const A: &str = "/Volumes/A";

    #[test]
    fn eject_takes_one_volume_while_the_disk_keeps_another() {
        let disk = [mounted(A), mounted("/Volumes/B")];
        assert_eq!(
            reach_of(EjectScope::Volume, Path::new(A), &disk, |_| true),
            DiskReach::ThisVolume
        );
    }

    #[test]
    fn eject_of_the_last_volume_takes_the_disk() {
        assert_eq!(
            reach_of(EjectScope::Volume, Path::new(A), &[mounted(A)], |_| true),
            DiskReach::WholeDisk
        );
    }

    #[test]
    fn eject_all_takes_the_disk_however_many_volumes_are_on_it() {
        let disk = [mounted(A), mounted("/Volumes/B")];
        assert_eq!(
            reach_of(EjectScope::Disk, Path::new(A), &disk, |_| true),
            DiskReach::WholeDisk
        );
        assert_eq!(
            reach_of(EjectScope::Disk, Path::new(A), &[mounted(A)], |_| true),
            DiskReach::WholeDisk
        );
    }

    #[test]
    fn a_mount_with_no_row_doesnt_keep_the_disk_up() {
        // The person's last visible volume has to be able to power the disk down: nothing else in
        // the app can reach a hidden mount.
        let disk = [mounted(A), mounted("/Volumes/.hidden")];
        assert_eq!(
            reach_of(EjectScope::Volume, Path::new(A), &disk, |path| path == Path::new(A)),
            DiskReach::WholeDisk
        );
    }
}
