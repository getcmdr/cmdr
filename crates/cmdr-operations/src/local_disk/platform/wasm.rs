//! The browser build: the answers of a host with no local disk. Nothing reaches
//! them there (`OperationVolumes::local_disk` is `None`, `host/DETAILS.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;

use super::super::{WriteProbe, no_local_disk};
use super::LinkCopyFailure;

pub(crate) const HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES: bool = false;

pub(crate) fn mode_of(permissions: &std::fs::Permissions) -> u32 {
    if permissions.readonly() { 0o444 } else { 0o644 }
}

/// `std` reads no change time here.
pub(crate) fn change_time(_metadata: &std::fs::Metadata) -> Option<(i64, i64)> {
    None
}

pub(crate) fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Err(no_local_disk())
}

pub(crate) fn create_dir_with_mode(dir: &Path, _mode: u32) -> std::io::Result<()> {
    cmdr_fs::disk::create_dir(dir)
}

pub(crate) fn with_mode(options: &mut std::fs::OpenOptions, _mode: u32) -> &mut std::fs::OpenOptions {
    options
}

pub(crate) fn copy_link(_source: &Path, _link: &Path) -> Result<(), LinkCopyFailure> {
    Err(LinkCopyFailure::Make(no_local_disk()))
}

pub(crate) fn link_needs_privilege(_e: &std::io::Error) -> bool {
    false
}

pub(crate) fn link_refused_by_a_fat_driver(_e: &std::io::Error, _link: &Path) -> bool {
    false
}

pub(crate) fn remove_leaf(_path: &Path) -> std::io::Result<()> {
    Err(no_local_disk())
}

pub(crate) fn is_ours(_path: &Path) -> Option<bool> {
    None
}

pub(crate) fn removal_probe(_path: &Path) -> super::RemovalProbe {
    super::RemovalProbe::Allowed
}

pub(crate) fn write_probe(_path: &Path) -> WriteProbe {
    WriteProbe::Unknown
}

pub(crate) fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

pub(crate) fn important_free_bytes(_path: &Path) -> Option<u64> {
    None
}

pub(crate) fn is_locked_item(_path: &Path) -> bool {
    false
}

pub(crate) fn has_owner_lock(_path: &Path) -> bool {
    false
}

pub(crate) fn locked_against_removal(_path: &Path) -> bool {
    false
}

pub(crate) const ASKS_ABOUT_LOCKS: bool = false;

pub(crate) const ASKS_BEFORE_REMOVING: bool = false;

/// No local disk here.
pub(crate) const NTFS_KEEPS_NODE_IDENTITY: bool = false;

/// No disk in the browser.
pub(crate) const NTFS_KEEPS_NAMES_WIN32_REWRITES: bool = false;

/// Unreachable there (archive edits refuse on a host with no local disk); an
/// empty in-memory folder is the honest stand-in for "no disk here".
pub(crate) fn folder_volume(name: &str, root: PathBuf, _host: VolumeHost) -> Arc<dyn Volume> {
    Arc::new(cmdr_fs::volume::InMemoryVolume::new(name).with_root(root))
}
