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
//! - ❗ **Asking about a handle can hang**: a pipe another program is waiting on answers nobody
//!   until that wait ends. So a worker thread asks, and one that sits on a handle for [`STALL`] is
//!   left behind and a fresh one goes on from the next. It ends, and closes its copy, when the
//!   other program's wait does.
//! - **A handle that's only a copy**: duplicating reads and changes nothing in the other program,
//!   and each copy closes at once, so Cmdr is off the drive again by the time the walk returns.

use std::collections::HashSet;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NAME_OPENED, FILE_TYPE_DISK, GetFileType, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW,
    GetVolumeInformationW, QueryDosDeviceW, VOLUME_NAME_GUID,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE, PROCESS_NAME_NATIVE, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

use crate::ignore_poison::IgnorePoison;

/// How long one handle may keep the worker before it's left behind.
const STALL: Duration = Duration::from_millis(25);

/// How many workers may be left behind before the walk settles for what it has.
const MOST_STALLS: usize = 16;

/// `SystemExtendedHandleInformation` (`phnt/include/ntexapi.h`), which `windows-sys` doesn't name.
const EXTENDED_HANDLES: SYSTEM_INFORMATION_CLASS = 64;

/// The handle table's first size and its largest, in pointer-sized units: 4 MiB covers about
/// 100,000 handles.
const FIRST_TABLE: usize = 4 * 1024 * 1024 / size_of::<usize>();
const LARGEST_TABLE: usize = 256 * 1024 * 1024 / size_of::<usize>();

/// Room for the longest path Windows has.
const LONGEST_PATH: usize = 32_768;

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

/// The volume being asked about, by every name a holder can be matched on.
struct Target {
    /// `\\?\Volume{…}`, with no NUL.
    guid_path: Vec<u16>,
    /// `\Device\HarddiskVolume7`, which a process's image path starts with.
    device: Option<Vec<u16>>,
    serial: u32,
}

/// What a walk found.
#[derive(Debug)]
pub(super) struct Walk {
    /// Each holder once, in the table's order.
    pub(super) pids: Vec<u32>,
    /// How many file handles were asked about.
    pub(super) asked: usize,
    /// How many handles were left behind.
    pub(super) stalls: usize,
    /// Whether every handle was reached before `limit`.
    pub(super) finished: bool,
}

/// Every process Cmdr can see with something open on the volume `device` names (`\\?\Volume{…}`,
/// NUL-terminated), or running from it, among `running`. `None` when Windows won't say at all.
///
/// Blocking, for about `limit` at most past the volume's own answer: only for the scan's thread.
pub(super) fn holders_of(device: &[u16], running: &[u32], limit: Duration) -> Option<Walk> {
    let until = Instant::now() + limit;
    let target = Arc::new(Target::read(device)?);
    let mut walk = Walk {
        pids: running
            .iter()
            .copied()
            .filter(|&pid| target.runs_from_it(pid))
            .collect(),
        asked: 0,
        stalls: 0,
        finished: false,
    };
    let rows: Arc<[HandleRow]> = file_handles()?.into();
    let found = Arc::new(Mutex::new(Vec::new()));
    let mut from = 0;
    while from < rows.len() {
        let worker = Worker::start(&rows, &target, &found, from)?;
        match worker.wait(until) {
            Waited::Finished => {
                from = rows.len();
                walk.finished = true;
            }
            Waited::OutOfTime(at) => {
                from = at;
                break;
            }
            Waited::Stalled(at) => {
                walk.stalls += 1;
                from = at + 1;
                if walk.stalls >= MOST_STALLS {
                    break;
                }
            }
        }
    }
    walk.finished |= from >= rows.len();
    walk.asked = from;
    for &pid in found.lock_ignore_poison().iter() {
        if !walk.pids.contains(&pid) {
            walk.pids.push(pid);
        }
    }
    Some(walk)
}

impl Target {
    fn read(device: &[u16]) -> Option<Self> {
        let guid_path: Vec<u16> = device.iter().copied().take_while(|&unit| unit != 0).collect();
        let root: Vec<u16> = guid_path.iter().copied().chain([u16::from(b'\\'), 0]).collect();
        let mut serial = 0;
        // SAFETY: `root` is NUL-terminated and `serial` a valid out pointer; every other output is
        // optional and null, with a zero length.
        let read = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        (read != 0).then(|| Self {
            device: device_name(&guid_path),
            guid_path,
            serial,
        })
    }

    /// Whether `pid`'s program is stored on the volume: running it keeps its file open, with no
    /// handle in the table. Needs so little access that it answers for an administrator's too.
    fn runs_from_it(&self, pid: u32) -> bool {
        let Some(device) = &self.device else {
            return false;
        };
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
        named != 0 && is_under(&image[..length as usize], device)
    }

    /// Whether the file behind `handle` is on the volume. The serial number settles nearly every
    /// handle cheaply; the GUID path then tells two sticks with one serial (a cloned one) apart.
    fn holds(&self, handle: &OwnedHandle, path: &mut [u16]) -> bool {
        let raw = handle.as_raw_handle() as HANDLE;
        // SAFETY: a live handle. ❗ This, and each call below, can block (module docs).
        if unsafe { GetFileType(raw) } != FILE_TYPE_DISK {
            return false;
        }
        let mut serial = 0;
        // SAFETY: a live handle and a valid out pointer; the optional outputs are null.
        let read = unsafe {
            GetVolumeInformationByHandleW(
                raw,
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        if read == 0 || serial != self.serial {
            return false;
        }
        // SAFETY: `path` is writable for the length given.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                raw,
                path.as_mut_ptr(),
                path.len() as u32,
                FILE_NAME_OPENED | VOLUME_NAME_GUID,
            )
        } as usize;
        length > 0 && length < path.len() && is_under(&path[..length], &self.guid_path)
    }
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
    let probe_handle = probe.as_raw_handle() as usize;
    let table = handle_table()?;
    let ours = std::process::id() as usize;
    let file_type = table
        .iter()
        .find(|row| row.pid == ours && row.handle == probe_handle)?
        .object_type;
    let mut files: Vec<HandleRow> = table
        .into_iter()
        .filter(|row| row.object_type == file_type && row.handle != probe_handle)
        .collect();
    files.sort_by_key(|row| row.pid);
    Some(files)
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

/// How a worker's run ended, with the row it was on.
enum Waited {
    Finished,
    OutOfTime(usize),
    Stalled(usize),
}

/// One thread asking the rows in order.
struct Worker {
    at: Arc<AtomicUsize>,
    left_behind: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

impl Worker {
    fn start(rows: &Arc<[HandleRow]>, target: &Arc<Target>, found: &Arc<Mutex<Vec<u32>>>, from: usize) -> Option<Self> {
        let at = Arc::new(AtomicUsize::new(from));
        let left_behind = Arc::new(AtomicBool::new(false));
        let (finished, done) = mpsc::sync_channel(1);
        let (rows, target, found) = (Arc::clone(rows), Arc::clone(target), Arc::clone(found));
        let (now_at, stop) = (Arc::clone(&at), Arc::clone(&left_behind));
        std::thread::Builder::new()
            .name("drive-holders".to_owned())
            .spawn(move || {
                ask_each(&rows, &target, &found, from, &now_at, &stop);
                // A closed receiver is a walk that went on without this worker.
                let _ = finished.send(());
            })
            .ok()?;
        Some(Self { at, left_behind, done })
    }

    /// Waits until the worker finished, sat on one row for [`STALL`], or `until` passed.
    fn wait(&self, until: Instant) -> Waited {
        let mut last = usize::MAX;
        loop {
            match self.done.recv_timeout(STALL) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Waited::Finished,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let now = self.at.load(Ordering::Relaxed);
            if Instant::now() >= until {
                self.left_behind.store(true, Ordering::Relaxed);
                return Waited::OutOfTime(now);
            }
            if now == last {
                self.left_behind.store(true, Ordering::Relaxed);
                return Waited::Stalled(now);
            }
            last = now;
        }
    }
}

fn ask_each(
    rows: &[HandleRow],
    target: &Target,
    found: &Mutex<Vec<u32>>,
    from: usize,
    at: &AtomicUsize,
    left_behind: &AtomicBool,
) {
    let mut path = vec![0u16; LONGEST_PATH];
    let mut holding: HashSet<usize> = HashSet::new();
    let mut process: Option<(usize, Option<OwnedHandle>)> = None;
    for (index, row) in rows.iter().enumerate().skip(from) {
        at.store(index, Ordering::Relaxed);
        if left_behind.load(Ordering::Relaxed) {
            return;
        }
        // One open file is enough to name a process.
        if holding.contains(&row.pid) {
            continue;
        }
        if process.as_ref().is_none_or(|(pid, _)| *pid != row.pid) {
            let opened = u32::try_from(row.pid)
                .ok()
                .and_then(|pid| open_process(pid, PROCESS_DUP_HANDLE));
            process = Some((row.pid, opened));
        }
        let Some((_, Some(owner))) = &process else {
            continue;
        };
        if copy_of(owner, row.handle).is_some_and(|handle| target.holds(&handle, &mut path))
            && let Ok(pid) = u32::try_from(row.pid)
        {
            holding.insert(row.pid);
            found.lock_ignore_poison().push(pid);
        }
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
    use super::*;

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

    /// A handle that never answers, the way a pipe with a read waiting on it doesn't.
    #[test]
    fn a_worker_stuck_on_one_handle_is_left_behind_at_that_handle() {
        let (_held, done) = mpsc::sync_channel(1);
        let worker = Worker {
            at: Arc::new(AtomicUsize::new(41)),
            left_behind: Arc::new(AtomicBool::new(false)),
            done,
        };
        let waited = worker.wait(Instant::now() + Duration::from_secs(5));
        assert!(matches!(waited, Waited::Stalled(41)));
        assert!(worker.left_behind.load(Ordering::Relaxed), "and stops once it wakes");
    }
}
