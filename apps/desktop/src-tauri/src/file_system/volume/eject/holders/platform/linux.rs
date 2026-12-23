//! Linux has no walk to run, so every refusal there is "couldn't tell", ❌ never "nobody is holding
//! it".

use std::path::Path;
use std::time::Instant;

use super::super::facts::{self, Surroundings};
use super::super::{PathScan, root_device, scan_path_with};
use super::RecordKind;

/// Still goes through `scan_path_with`, so the answer has ONE shape whatever the platform, and the
/// `Unreadable` comes from a walk that couldn't run rather than from a second code path.
pub(in crate::file_system::volume::eject::holders) fn scan_path(path: &Path) -> PathScan {
    scan_path_with(|| root_device(path), || None, |_| None)
}

/// The shared rules, which no pid reaches while there's no walk.
pub(in crate::file_system::volume::eject::holders) fn name_the_kinds(
    pids: &[u32],
    about: &Surroundings,
    deadline: Instant,
    record: RecordKind<'_>,
) {
    facts::name_the_kinds(pids, about, deadline, record);
}
