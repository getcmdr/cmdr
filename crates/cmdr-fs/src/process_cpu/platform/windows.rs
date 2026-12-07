//! Windows: a `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)` walk filtered to this process,
//! then per thread `OpenThread` (`THREAD_QUERY_LIMITED_INFORMATION`), `GetThreadTimes`, and
//! `GetThreadDescription`; the total from `GetProcessTimes`, which keeps exited threads' time.
//!
//! The snapshot lists every thread on the machine, so the walk skips the ones another process
//! owns. A thread that exits between the snapshot and its `OpenThread` drops out, the way a Linux
//! thread does between the listing and its `stat` read.
//!
//! Thread IDs are 32-bit and Windows reuses one as soon as its thread is gone, sooner than Linux
//! or macOS would. A reused ID inside one window reads as the old thread running on (its CPU
//! diffs against the old one's), which the census clamps rather than going negative; rare
//! enough at the windows `cpu_diagnostics` uses.
//!
//! A thread without a description (`SetThreadDescription`, which Rust's `Builder::name` calls)
//! reads as unnamed. No wakeup counters and no task-wide event counts: Windows keeps context
//! switches per thread in the kernel only (`NtQuerySystemInformation`), and a page-fault count
//! alone would leave `TaskCounters` half true.

use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, GetThreadDescription, GetThreadTimes, OpenThread,
    THREAD_QUERY_LIMITED_INFORMATION,
};

use crate::process_cpu::{CpuSnapshot, ThreadSample};

pub(crate) fn take_snapshot() -> Option<CpuSnapshot> {
    let taken_at = crate::rt::now();
    let threads = list_thread_ids()?.into_iter().filter_map(read_thread).collect();
    let (process_user, process_system) = process_times()?;
    Some(CpuSnapshot {
        taken_at,
        process_user,
        process_system,
        threads,
        wakeups: None,
        counters: None,
    })
}

/// A handle this module opened, closed on drop.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a handle this module opened and nothing else closes.
        unsafe { CloseHandle(self.0) };
    }
}

/// The IDs of this process's threads alive at the snapshot.
fn list_thread_ids() -> Option<Vec<u32>> {
    // SAFETY: a plain call; the second argument is ignored for `TH32CS_SNAPTHREAD`.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        log::debug!(
            "process_cpu: CreateToolhelp32Snapshot: {}",
            std::io::Error::last_os_error()
        );
        return None;
    }
    let snapshot = OwnedHandle(snapshot);
    // SAFETY: a plain call that touches no memory of ours.
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).ok()?,
        ..Default::default()
    };
    let mut ids = Vec::new();
    // SAFETY: `snapshot.0` is the live snapshot handle, and `entry` is a writable
    // `THREADENTRY32` whose `dwSize` names its size, as both calls require.
    let mut more = unsafe { Thread32First(snapshot.0, &raw mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == own_pid {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as for `Thread32First` above.
        more = unsafe { Thread32Next(snapshot.0, &raw mut entry) } != 0;
    }
    Some(ids)
}

/// One thread's reading, or `None` if it exited before it could be opened or read.
fn read_thread(id: u32) -> Option<ThreadSample> {
    // SAFETY: a plain call; a null answer means the thread can't be opened.
    let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) };
    if handle.is_null() {
        return None;
    }
    let handle = OwnedHandle(handle);
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle.0` is open with the query right `GetThreadTimes` needs, and the four
    // pointers are to live, writable `FILETIME`s in this frame.
    if unsafe {
        GetThreadTimes(
            handle.0,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    } == 0
    {
        return None;
    }
    Some(ThreadSample {
        id: u64::from(id),
        name: description(&handle),
        user: duration(user),
        system: duration(kernel),
    })
}

/// The thread's description, or `None` for one that never set it (or a read that failed).
fn description(handle: &OwnedHandle) -> Option<String> {
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `handle.0` is open with `THREAD_QUERY_LIMITED_INFORMATION`, which this call needs,
    // and `text` is a writable pointer slot. On success the system allocates the string.
    let result = unsafe { GetThreadDescription(handle.0, &raw mut text) };
    if result < 0 || text.is_null() {
        return None;
    }
    // SAFETY: on success `text` points at a NUL-terminated UTF-16 string the system allocated,
    // live until the `LocalFree` below.
    let units = unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(text, len)
    };
    let name = String::from_utf16_lossy(units);
    // SAFETY: `text` came from `GetThreadDescription`, whose contract is to free it with
    // `LocalFree`, once; `units` isn't used past this point.
    unsafe { LocalFree(text.cast()) };
    (!name.is_empty()).then_some(name)
}

/// The whole process's cumulative user and kernel time, exited threads included.
fn process_times() -> Option<(Duration, Duration)> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that always names this process and
    // needs no closing, and the four pointers are to live, writable `FILETIME`s in this frame.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    };
    if ok == 0 {
        log::debug!("process_cpu: GetProcessTimes: {}", std::io::Error::last_os_error());
        return None;
    }
    Some((duration(user), duration(kernel)))
}

/// A `FILETIME` span: 100-nanosecond ticks split into two 32-bit halves.
fn duration(time: FILETIME) -> Duration {
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Duration::from_nanos(ticks.saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filetime_span_reads_in_100_ns_ticks() {
        let time = FILETIME {
            dwLowDateTime: 5,
            dwHighDateTime: 1,
        };
        assert_eq!(duration(time), Duration::from_nanos(((1 << 32) + 5) * 100));
    }
}
