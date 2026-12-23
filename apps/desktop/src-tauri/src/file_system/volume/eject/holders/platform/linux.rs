//! Linux: the walk through `/proc` (`eject/platform/open_files.rs`), which a GVFS share's unmount
//! runs first too. A walk that couldn't tell answers `Unreadable`, ❌ never "nobody is holding it".

use std::path::Path;
use std::time::Instant;

use super::super::facts::{self, Surroundings};
use super::super::{PathScan, scan_path_with};
use super::RecordKind;
use crate::file_system::volume::eject::platform;

pub(in crate::file_system::volume::eject::holders) fn scan_path(path: &Path) -> PathScan {
    scan_path_with(
        || platform::mount_device(path),
        || platform::pids_holding(path),
        platform::holder,
    )
}

/// The shared rules, which know no kinds here: a holder keeps the walk's own.
pub(in crate::file_system::volume::eject::holders) fn name_the_kinds(
    pids: &[u32],
    about: &Surroundings,
    deadline: Instant,
    record: RecordKind<'_>,
) {
    facts::name_the_kinds(pids, about, deadline, record);
}
