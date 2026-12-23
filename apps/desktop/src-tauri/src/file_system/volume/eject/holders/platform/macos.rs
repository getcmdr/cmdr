//! macOS: the `proc_listpidspath` walk (`holders/scan.rs`) and the rules over LaunchServices, the
//! process tree, and code signing (`holders/facts.rs`).

use std::path::Path;
use std::time::Instant;

use super::super::facts::{self, Surroundings};
use super::super::{PathScan, scan};
use super::RecordKind;

pub(in crate::file_system::volume::eject::holders) fn scan_path(path: &Path) -> PathScan {
    scan::scan_path(path)
}

pub(in crate::file_system::volume::eject::holders) fn name_the_kinds(
    pids: &[u32],
    about: &Surroundings,
    deadline: Instant,
    record: RecordKind<'_>,
) {
    facts::name_the_kinds(pids, about, deadline, record);
}
