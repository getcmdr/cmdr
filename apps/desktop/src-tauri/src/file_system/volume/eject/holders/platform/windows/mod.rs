//! Windows: a walk of the open file handles for who holds the drive, then the Restart Manager for
//! what each one is called.
//!
//! - **The walk** (`open_files.rs`) finds the processes with a file or folder open on the volume, a
//!   terminal's current folder included, and the ones running from it.
//! - **The names** come from one process snapshot (`CreateToolhelp32Snapshot`), which lists every
//!   process without opening any.
//! - **The kinds** come second (`restart_manager.rs`), and can run out of budget without costing a
//!   name.
//!
//! Nothing here needs elevation, opens a file on the drive, or closes anybody's program.

use std::collections::HashMap;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

use super::super::facts::{Classified, Surroundings};
use super::super::{HolderKind, PathScan, VolumeHolder, scan_path_with};
use super::RecordKind;
use crate::volumes::storage::volume_device;

mod open_files;
mod restart_manager;
#[cfg(test)]
mod tests;

/// How long the walk gets. ❗ Under `deadlines::HOLDER_BUDGET`, so a walk cut short still hands over
/// who it found, and the names of a unit's later volumes and the kinds have some left.
const WALK_LIMIT: Duration = Duration::from_millis(900);

/// Who holds the volume at the app root `path`, `Unreadable` when nobody could be named: the
/// refusal is a fact, so an empty list means the scan missed the holder (a service, a program run
/// as administrator), ❌ never that there's none.
pub(in crate::file_system::volume::eject::holders) fn scan_path(path: &Path) -> PathScan {
    let root = path.to_string_lossy();
    let running = process_names();
    let scanned = scan_path_with(
        // The volume's GUID path: a letter that names another volume by the end discards the answer.
        || volume_device(&root),
        || {
            let pids: Vec<u32> = running.keys().copied().collect();
            let started = Instant::now();
            let walk = open_files::holders_of(&volume_device(&root)?, &pids, WALK_LIMIT)?;
            log::debug!(
                target: "eject",
                "Asked {} file handles who holds the drive in {:?} ({} left behind, finished: {})",
                walk.asked,
                started.elapsed(),
                walk.stalls,
                walk.finished
            );
            Some(walk.pids)
        },
        |pid| {
            Some(VolumeHolder {
                pid,
                name: running.get(&pid)?.clone(),
                bundle_id: None,
                kind: HolderKind::Unclassified,
            })
        },
    );
    if scanned.named().is_empty() {
        return PathScan::Unreadable;
    }
    scanned
}

/// Every running process's executable name (`powershell.exe`), by pid.
fn process_names() -> HashMap<u32, String> {
    let mut names = HashMap::new();
    // SAFETY: plain call; `INVALID_HANDLE_VALUE` (failure) is checked.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return names;
    }
    // SAFETY: a snapshot handle this call opened, owned by nothing else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let raw = snapshot.as_raw_handle() as HANDLE;
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    // SAFETY: `raw` is a live snapshot; `entry` has its `dwSize` set as the API requires.
    let mut more = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while more {
        names.insert(entry.th32ProcessID, from_wide(&entry.szExeFile));
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    names
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// What each holder is, from the Restart Manager. Cmdr's own process is `Cmdr`: the eject let go of
/// the drive before Windows was asked, so a handle it still has is a bug.
///
/// ❌ No "Cmdr started it, so it's Cmdr's" rule, which macOS has: a terminal or an editor opened
/// from Cmdr IS its child process on Windows, and closing that one is the person's to do.
pub(in crate::file_system::volume::eject::holders) fn name_the_kinds(
    pids: &[u32],
    _about: &Surroundings,
    deadline: Instant,
    record: RecordKind<'_>,
) {
    let ours = std::process::id();
    let (cmdr, programs): (Vec<u32>, Vec<u32>) = pids.iter().partition(|&&pid| pid == ours);
    for pid in cmdr {
        record(
            pid,
            Classified {
                name: None,
                bundle_id: None,
                kind: HolderKind::Cmdr,
            },
        );
    }
    if programs.is_empty() || Instant::now() >= deadline {
        return;
    }
    match restart_manager::describe(&programs) {
        Ok(described) => {
            for (pid, what) in described {
                record(pid, what);
            }
        }
        Err(code) => {
            log::info!(target: "eject", "The Restart Manager couldn't describe who holds the drive (error {code}), so they keep their process names");
        }
    }
}
