//! The walk: which processes have a file or folder open on a volume, or run from it.
//!
//! Windows has no one call for it. The Restart Manager takes file NAMES, and the kernel's per-file
//! list (`FileProcessIdsUsingFileInformation`) asked on a volume handle answers only who opened the
//! raw volume: on the CI runner it named the link-tracking service and missed the program with a
//! file open (run 51234232370, 2026-12-23). So this reads the system's handle table and asks each
//! file handle which volume it's on, as PowerToys' File Locksmith and System Informer do.
//!
//! - **No elevation, and what that costs**: Cmdr may look into the handles of a person's own
//!   programs only. One run as administrator, a service, or another account's is skipped, so it's
//!   named only when it RUNS from the drive.
//! - ❗ **Only the person's own session is looked into**, even when Cmdr runs as administrator and
//!   could see more: `lsass.exe` lives in the services' session, and asking to open that one is what
//!   antivirus rules against password theft watch for (learn.microsoft.com, "Block credential
//!   stealing from the Windows local security authority subsystem", read 2026-12-23).
//! - ❗ **One question per handle, the one that never waits** ([`volume_of`]). Anything a file
//!   system answers (`GetVolumeInformationByHandleW`, a path) waits for as long as another program's
//!   own wait on that handle lasts, and a folder watcher's can last for days.
//! - **A handle that's only a copy**: duplicating reads and changes nothing in the other program,
//!   and each copy closes before the next is made, so Cmdr is off the drive again by the time the
//!   walk returns.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows_sys::Wdk::Storage::FileSystem::{FileVolumeNameInformation, NtQueryInformationFile};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE, PROCESS_NAME_NATIVE, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

/// `SystemExtendedHandleInformation` (`phnt/include/ntexapi.h`), which `windows-sys` doesn't name.
const EXTENDED_HANDLES: SYSTEM_INFORMATION_CLASS = 64;

/// The handle table's first size and its largest, in pointer-sized units: 4 MiB covers about
/// 100,000 handles.
const FIRST_TABLE: usize = 4 * 1024 * 1024 / size_of::<usize>();
const LARGEST_TABLE: usize = 256 * 1024 * 1024 / size_of::<usize>();

/// Room for the longest path Windows has.
const LONGEST_PATH: usize = 32_768;

/// Room for a device's name; `\Device\HarddiskVolume7` takes 23.
const LONGEST_DEVICE: usize = 512;

/// One row of the handle table (`SYSTEM_HANDLE_TABLE_ENTRY_INFO_EX`).
#[repr(C)]
#[derive(Clone, Copy)]
struct HandleRow {
    object: usize,
    pid: usize,
    handle: usize,
    granted_access: u32,
    creator_back_trace_index: u16,
    object_type: u16,
    attributes: u32,
    reserved: u32,
}

/// What a walk found.
#[derive(Debug)]
pub(super) struct Walk {
    /// Each holder once: the ones running from the volume, then the ones with something open there.
    pub(super) pids: Vec<u32>,
    /// How many file handles the walk got to.
    pub(super) asked: usize,
    /// Whether it got to every one before `limit`.
    pub(super) finished: bool,
}

/// Every process Cmdr can see with something open on the volume `device` names (`\\?\Volume{…}`,
/// NUL-terminated), or running from it, among `running`. `None` when Windows won't say at all.
///
/// Blocking, for about `limit` at most: only for the scan's thread.
pub(super) fn holders_of(device: &[u16], running: &[u32], limit: Duration) -> Option<Walk> {
    let until = Instant::now() + limit;
    let guid_path: Vec<u16> = device.iter().copied().take_while(|&unit| unit != 0).collect();
    let volume = device_name(&guid_path)?;
    let mut pids: Vec<u32> = running.iter().copied().filter(|&pid| runs_from(pid, &volume)).collect();
    let rows = file_handles()?;
    let session = session_of(std::process::id());
    let (mut asked, mut finished) = (0, true);
    for of_one in rows.chunk_by(|a, b| a.pid == b.pid) {
        if Instant::now() >= until {
            finished = false;
            break;
        }
        if let Ok(pid) = u32::try_from(of_one[0].pid)
            && !pids.contains(&pid)
            && session.is_some()
            && session_of(pid) == session
            && let Some(owner) = open_process(pid, PROCESS_DUP_HANDLE)
        {
            // One open file is enough to name a process.
            for row in of_one {
                if Instant::now() >= until {
                    finished = false;
                    break;
                }
                asked += 1;
                if copy_of(&owner, row.handle).is_some_and(|copy| is_on(&copy, &volume)) {
                    pids.push(pid);
                    break;
                }
            }
        }
    }
    Some(Walk { pids, asked, finished })
}

/// Whether `pid`'s program is stored on `volume`: running it keeps its file open, with no handle in
/// the table. Needs so little access that it answers for an administrator's too.
fn runs_from(pid: u32, volume: &[u16]) -> bool {
    let Some(process) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    let mut image = vec![0u16; LONGEST_PATH];
    let mut length = LONGEST_PATH as u32;
    // SAFETY: a live process handle; `image` is writable for `length` units.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle() as HANDLE,
            PROCESS_NAME_NATIVE,
            image.as_mut_ptr(),
            &mut length,
        )
    };
    named != 0 && is_under(&image[..length as usize], volume)
}

/// The sign-in session `pid` belongs to: the services' own, or a person's.
fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: plain call with a valid out pointer.
    let answered = unsafe { ProcessIdToSessionId(pid, &mut session) };
    (answered != 0).then_some(session)
}

/// Whether what's behind `handle` is on `volume`, the volume itself opened raw included.
fn is_on(handle: &OwnedHandle, volume: &[u16]) -> bool {
    let mut answer = VolumeName {
        length: 0,
        name: [0; LONGEST_DEVICE],
    };
    volume_of(handle, &mut answer).is_some_and(|name| is_under(name, volume))
}

/// `FILE_VOLUME_NAME_INFORMATION`, with room for the name after its length in bytes.
#[repr(C)]
struct VolumeName {
    length: u32,
    name: [u16; LONGEST_DEVICE],
}

/// The kernel's name of the device behind `handle`: `\Device\HarddiskVolume7` for a file,
/// `\Device\NamedPipe` for a pipe.
///
/// ❗ The I/O manager answers this one itself, so it never waits: not for a program sitting in a
/// synchronous `ReadDirectoryChangesW` on the handle, not for a pipe's other end, and not for a
/// dead server (11 µs at worst over 2,700 handles of a Windows 10 22H2 laptop, blocked watchers
/// included, where `GetVolumeInformationByHandleW` and `NtQueryObject`'s name hung on them,
/// 2026-12-23).
fn volume_of<'a>(handle: &OwnedHandle, answer: &'a mut VolumeName) -> Option<&'a [u16]> {
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: a live handle, a valid status block, and `answer` writable for the size given.
    let asked = unsafe {
        NtQueryInformationFile(
            handle.as_raw_handle() as HANDLE,
            &mut status,
            std::ptr::from_mut(answer).cast(),
            size_of::<VolumeName>() as u32,
            FileVolumeNameInformation,
        )
    };
    (asked >= 0).then(|| answer.name.get(..answer.length as usize / size_of::<u16>()))?
}

/// Whether `path` is `root` or inside it, compared as Windows' own names are: any ASCII case.
fn is_under(path: &[u16], root: &[u16]) -> bool {
    let lower = |unit: u16| u8::try_from(unit).map_or(unit, |byte| u16::from(byte.to_ascii_lowercase()));
    path.len() >= root.len()
        && path.iter().zip(root).all(|(a, b)| lower(*a) == lower(*b))
        && path.get(root.len()).is_none_or(|&next| next == u16::from(b'\\'))
}

/// The kernel's name of the volume `\\?\Volume{…}` names (`\Device\HarddiskVolume7`).
fn device_name(guid_path: &[u16]) -> Option<Vec<u16>> {
    // `QueryDosDeviceW` takes the bare name, after the `\\?\`.
    let name: Vec<u16> = guid_path.iter().copied().skip(4).chain([0]).collect();
    let mut target = vec![0u16; LONGEST_PATH];
    // SAFETY: `name` is NUL-terminated; `target` is writable for the length given.
    let written = unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), LONGEST_PATH as u32) };
    let end = target.iter().position(|&unit| unit == 0)?;
    target.truncate(end);
    (written != 0 && end > 0).then_some(target)
}

fn open_process(pid: u32, access: u32) -> Option<OwnedHandle> {
    // SAFETY: plain call; a null handle (failure) is checked.
    let process = unsafe { OpenProcess(access, 0, pid) };
    // SAFETY: a non-null handle this call opened, owned by nothing else.
    (!process.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(process) })
}

/// Every file handle open anywhere, each process's together. `None` when Windows won't say.
fn file_handles() -> Option<Vec<HandleRow>> {
    // A file handle of our own, in the table by the time it's read, says which type number means
    // "file" on this Windows.
    let probe = std::fs::File::open("NUL").ok()?;
    files_among(
        handle_table()?,
        std::process::id() as usize,
        probe.as_raw_handle() as usize,
    )
}

/// The rows of `table` with the type of `ours`' own handle `probe`, each process's together.
///
/// ❗ Every process counts its handles from the same low numbers, so a row is the probe only with
/// its pid: another program's file often has the same one.
fn files_among(mut table: Vec<HandleRow>, ours: usize, probe: usize) -> Option<Vec<HandleRow>> {
    let is_probe = |row: &HandleRow| row.pid == ours && row.handle == probe;
    let file_type = table.iter().find(|row| is_probe(row))?.object_type;
    table.retain(|row| row.object_type == file_type && !is_probe(row));
    table.sort_by_key(|row| row.pid);
    Some(table)
}

fn handle_table() -> Option<Vec<HandleRow>> {
    let mut units = FIRST_TABLE;
    loop {
        // A `SYSTEM_HANDLE_INFORMATION_EX`: the count, a reserved word, then the rows.
        let mut buffer = vec![0usize; units];
        let length = u32::try_from(size_of_val(buffer.as_slice())).ok()?;
        let mut needed = 0;
        // SAFETY: `buffer` is writable for `length` bytes, and `needed` is a valid out pointer.
        let status =
            unsafe { NtQuerySystemInformation(EXTENDED_HANDLES, buffer.as_mut_ptr().cast(), length, &mut needed) };
        if status == STATUS_INFO_LENGTH_MISMATCH && units < LARGEST_TABLE {
            units *= 2;
            continue;
        }
        if status < 0 {
            log::debug!(target: "eject", "Windows wouldn't list the open handles (status {status:#010x})");
            return None;
        }
        let room = (size_of_val(buffer.as_slice()) - 2 * size_of::<usize>()) / size_of::<HandleRow>();
        let count = buffer.first().copied()?.min(room);
        // SAFETY: the rows start two words in, pointer-aligned as `HandleRow` needs; `count` of them
        // fit in `buffer` (above), which Windows filled and which outlives this copy. Every bit
        // pattern is a valid `HandleRow`.
        let rows = unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(2).cast::<HandleRow>(), count) };
        return Some(rows.to_vec());
    }
}

/// Cmdr's own copy of `owner`'s handle, `None` once it's closed over there.
fn copy_of(owner: &OwnedHandle, handle: usize) -> Option<OwnedHandle> {
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: `owner` is open for duplicating, `copy` is a valid out pointer, and a stale handle
    // value answers a failure, which is checked.
    let copied = unsafe {
        DuplicateHandle(
            owner.as_raw_handle() as HANDLE,
            handle as HANDLE,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    // SAFETY: a handle this call just made, owned by nothing else.
    (copied != 0 && !copy.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(copy) })
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::mpsc;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, ReadDirectoryChangesW,
    };

    use super::*;
    use crate::test_support::AppTestDir;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_path_is_on_a_volume_only_past_its_whole_name() {
        let seventh = wide(r"\Device\HarddiskVolume7");
        assert!(is_under(&wide(r"\device\harddiskvolume7\tool.exe"), &seventh));
        assert!(is_under(&seventh, &seventh), "the volume itself");
        assert!(
            !is_under(&wide(r"\Device\HarddiskVolume71\tool.exe"), &seventh),
            "volume 71 isn't volume 7"
        );
        assert!(!is_under(&wide(r"\Device"), &seventh));
    }

    /// Handle numbers start low in every process, so another program's file often shares the
    /// probe's: a holder whose only file did was never named.
    #[test]
    fn a_file_numbered_like_cmdrs_own_probe_is_still_asked_about() {
        const FILE: u16 = 37;
        const EVENT: u16 = 16;
        let row = |pid, handle, object_type| HandleRow {
            object: 0,
            pid,
            handle,
            granted_access: 0,
            creator_back_trace_index: 0,
            object_type,
            attributes: 0,
            reserved: 0,
        };
        let table = vec![
            row(900, 0x198, FILE),
            row(500, 0x198, FILE),
            row(500, 0x19c, EVENT),
            row(700, 0x40, FILE),
            row(500, 0x1a0, FILE),
        ];

        let files = files_among(table.clone(), 500, 0x198).expect("the probe is in the table");

        let asked: Vec<(usize, usize)> = files.iter().map(|row| (row.pid, row.handle)).collect();
        assert_eq!(asked, [(500, 0x1a0), (700, 0x40), (900, 0x198)]);
        assert!(files_among(table, 500, 0x44).is_none(), "no probe, no type to go by");
    }
    /// Regression anchor: a program watching a folder with a plain blocking call keeps its handle
    /// busy for as long as nothing changes there. Asking the file system about that handle hung, so
    /// the program was never named, and each refused eject left threads of Cmdr's behind.
    #[test]
    fn a_handle_another_thread_is_waiting_on_still_says_which_volume_its_on() {
        let dir = AppTestDir::new("windows-holder-watcher");
        let watched = std::fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir.native())
            .expect("open the folder");
        let ours = watched.try_clone().expect("copy the handle, as the walk does");
        let watcher = std::thread::spawn(move || {
            let (mut changes, mut written) = ([0u32; 256], 0);
            // SAFETY: a live folder handle, a DWORD-aligned buffer of the size given, a valid out
            // pointer, and no overlapped call, so it blocks until a folder appears.
            unsafe {
                ReadDirectoryChangesW(
                    watched.as_raw_handle() as HANDLE,
                    changes.as_mut_ptr().cast(),
                    size_of_val(&changes) as u32,
                    0,
                    FILE_NOTIFY_CHANGE_DIR_NAME,
                    &mut written,
                    std::ptr::null_mut(),
                    None,
                )
            }
        });
        // allowed-test-sleep: nothing says when the watcher is inside its call. Too short only passes.
        std::thread::sleep(Duration::from_millis(200));

        let (answered, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let mut name = VolumeName {
                length: 0,
                name: [0; LONGEST_DEVICE],
            };
            let volume = volume_of(&OwnedHandle::from(ours), &mut name).map(String::from_utf16_lossy);
            let _ = answered.send(volume);
        });
        let volume = answer.recv_timeout(Duration::from_secs(2));

        // Wakes the watcher, whatever the answer was.
        std::fs::create_dir(dir.native().join("wake")).expect("make a folder");
        watcher.join().expect("the watcher ends");
        let volume = volume
            .expect("the question doesn't wait for the watcher")
            .expect("it has a volume");
        assert!(volume.starts_with(r"\Device\"), "got {volume}");
    }
}
