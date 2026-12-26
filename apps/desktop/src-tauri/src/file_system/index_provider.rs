//! The app's answer to the index's questions about mounted volumes.
//!
//! The index subsystems are being extracted into a crate that can't reach
//! `VolumeManager`, the platform mount probes, or the MTP session layer, so they
//! ask through `indexing::host::volumes::VolumeProvider` and this is what the app
//! installs at startup. A pure adapter: every decision below already lived
//! somewhere in `file_system/`, `volumes/`, or `mtp/`, and stays there.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{Volume, VolumeId};

use cmdr_index::host::volumes::{
    EnsureDirectSmbFut, MountFacts, MountIdentity, MountPoint, ResolveMtpFut, ResolvedMtpObject, SmbUpgradeRefusal,
    VolumeProvider,
};
use cmdr_local::filesystem_kind::{is_network, probe_mount_for_path};

/// Answers the index from the app's real volume registry and platform probes.
pub struct AppVolumeProvider;

impl VolumeProvider for AppVolumeProvider {
    fn get(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        crate::volume_registry::get_volume_manager().get(volume_id)
    }

    fn volume_ids(&self) -> Vec<VolumeId> {
        crate::volume_registry::get_volume_manager()
            .list_volumes()
            .into_iter()
            .map(|(id, _name)| id)
            .collect()
    }

    fn mount_id_for_path(&self, path: &str) -> Option<VolumeId> {
        crate::volume_registry::get_volume_manager().mount_id_for_path(path)
    }

    fn mount_facts(&self, path: &Path) -> MountFacts {
        // ONE `probe_mount_for_path` probe answers both questions: it can block on
        // a wedged mount, so don't grow this into two.
        let probe = probe_mount_for_path(path);
        MountFacts {
            is_network: is_network(&probe),
            inodes_trustworthy: probe.info.kind.has_stable_inodes(),
        }
    }

    // Both read the non-blocking mount table discovery and eject already read, so a
    // hung or dead drive can't stall the answer.
    fn mount_identity(&self, root: &Path) -> Option<MountIdentity> {
        crate::volumes::mount_identity_at(&root.to_string_lossy()).map(MountIdentity::from_raw)
    }

    fn is_mounted(&self, identity: MountIdentity) -> Option<bool> {
        crate::volumes::has_mount_identity(identity.raw())
    }

    fn mount_points(&self) -> Option<Vec<MountPoint>> {
        // The whole table, ❌ never `registrable_mount_roots`: the boot scan has to
        // stop at another account's mount too, which the registry leaves out.
        crate::volumes::mount_rows().map(|rows| {
            rows.into_iter()
                .map(|(path, source, fs_type)| MountPoint {
                    path: path.into(),
                    source: Some(source),
                    fs_type: Some(fs_type),
                })
                .collect()
        })
    }

    fn smb_volume_id_for_path(&self, path: &str) -> Option<VolumeId> {
        crate::volumes::smb_volume_id_for_path(path)
    }

    fn volume_used_bytes(&self, path: &Path) -> Option<u64> {
        cmdr_local::space::get_space_info_for_path(path)
            .map(|info| info.used_bytes())
            .map_err(|e| {
                log::warn!(
                    "Failed to read volume used bytes (tier-2 will degrade): {}",
                    LogError(&e)
                )
            })
            .ok()
    }

    fn ensure_direct_smb(&self, volume_id: &VolumeId) -> EnsureDirectSmbFut<'_> {
        use crate::network::smb_connect_directly::{
            DirectConnectionOff, UpgradeResult, connect_directly_unless_switched_off,
        };
        let volume_id = volume_id.clone();
        Box::pin(async move {
            // ❌ Never `connect_directly`: turning drive indexing back on, or a reconnect, resumes a
            // share's index with nobody asking for a direct connection.
            let answer =
                match connect_directly_unless_switched_off(crate::network_host::network(), volume_id.as_str()).await {
                    Ok(answer) => answer,
                    Err(DirectConnectionOff) => return Err(SmbUpgradeRefusal::DirectConnectionOff),
                };
            match answer {
                UpgradeResult::Success => Ok(()),
                UpgradeResult::SwitchedOff => Err(SmbUpgradeRefusal::DirectConnectionOff),
                UpgradeResult::CredentialsNeeded { .. } => Err(SmbUpgradeRefusal::CredentialsNeeded),
                UpgradeResult::NetworkError { reason, display_name } => Err(SmbUpgradeRefusal::Failed(
                    format!("couldn't reach {display_name} ({reason:?})").into(),
                )),
                UpgradeResult::VolumeGone => Err(SmbUpgradeRefusal::Failed(
                    "the volume isn't mounted anymore".to_string().into(),
                )),
                UpgradeResult::NotSmbMount => Err(SmbUpgradeRefusal::Failed(
                    "the volume isn't an SMB mount".to_string().into(),
                )),
                UpgradeResult::MountNotResponding => Err(SmbUpgradeRefusal::Failed(
                    "the volume's mount isn't responding".to_string().into(),
                )),
            }
        })
    }

    fn resolve_mtp_object(&self, device_id: &str, storage_id: u32, handle: u32) -> ResolveMtpFut<'_> {
        let device_id = device_id.to_string();
        Box::pin(async move {
            crate::mtp::connection_manager()
                .resolve_object_for_index(&device_id, storage_id, handle)
                .await
                .map(|obj| ResolvedMtpObject {
                    path: obj.path,
                    is_directory: obj.is_directory,
                    size: obj.size,
                    modified_at: obj.modified_at,
                })
                .map_err(|e| format!("{e:?}").into())
        })
    }
}

#[cfg(all(test, target_os = "macos"))]
mod real_image;

#[cfg(test)]
mod tests {
    use super::*;

    /// The local disk must never classify as a network mount, or the local scanner
    /// would refuse to walk it. Its inodes are also trustworthy, which is what lets
    /// the rename pre-pass match files across a rename.
    #[test]
    fn the_local_disk_is_a_trustworthy_non_network_mount() {
        let facts = AppVolumeProvider.mount_facts(Path::new("/"));
        assert!(!facts.is_network);
        assert!(facts.inodes_trustworthy);
    }

    /// The index's presence seam reads the kernel mount table by filesystem: the boot
    /// volume's root names its filesystem and that filesystem reads mounted, a plain
    /// folder names none (how a drive's lingering mount-point folder reads once the
    /// drive is gone), and an identity nothing has is mounted nowhere.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn presence_answers_from_the_mount_table() {
        let boot = AppVolumeProvider
            .mount_identity(Path::new("/"))
            .expect("`/` is a mount point");
        assert_eq!(AppVolumeProvider.is_mounted(boot), Some(true));
        let folder = cmdr_fs::testing::TestDir::new("index-provider-presence");
        assert_eq!(
            AppVolumeProvider.mount_identity(&folder),
            None,
            "a plain folder isn't a mount point"
        );
        assert_eq!(
            AppVolumeProvider.is_mounted(MountIdentity::from_raw(u64::MAX)),
            Some(false)
        );
    }

    /// The index's boot-tree cut reads the real kernel table through this: it lists
    /// the boot disk's own `/` (which the index then leaves out), so an empty answer
    /// can only mean the read went wrong.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn mount_points_come_from_the_kernel_table() {
        let points = AppVolumeProvider.mount_points().expect("the mount table reads");
        let root = points
            .iter()
            .find(|p| p.path == Path::new("/"))
            .unwrap_or_else(|| panic!("`/` is mounted: {points:?}"));
        assert!(
            root.fs_type.as_deref().is_some_and(|t| !t.is_empty()),
            "each row carries its type, which the Linux cut decides by: {root:?}"
        );
    }

    /// The negative half, against a REAL filesystem: a FAT32 mount's inodes are
    /// derived rather than stored, so the rename pre-pass must not trust them. This
    /// is the mapping the index-side scan tests take as given.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "attaches a disk image; run with --run-ignored all"]
    fn a_real_fat32_mount_detects_as_inode_untrusted() {
        use cmdr_index::testing::external_drive_fixture::{DiskImageFilesystem, DiskImageFixture};

        let fixture = DiskImageFixture::attach(DiskImageFilesystem::Fat32, "CMDRFACTS").expect("attach FAT32");
        let facts = AppVolumeProvider.mount_facts(fixture.mount_point());
        assert!(
            !facts.inodes_trustworthy,
            "a real FAT32 mount must detect as inode-untrusted"
        );
    }
}
