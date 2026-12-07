//! Windows: `PrivateUsage` from `K32GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX`), the
//! private memory this process has committed, in RAM or in the page file: Task Manager's
//! "Commit size" and Process Explorer's "Private Bytes". Like macOS's `phys_footprint` and
//! Linux's `RssAnon + VmSwap`, it leaves out file-backed and shared pages, and unlike the working
//! set it doesn't drop when Windows trims the process, so a runaway stays visible.

use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub(crate) fn footprint() -> Option<u64> {
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size,
        ..Default::default()
    };
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that always names this process and
    // needs no closing; `counters` is a live, writable `PROCESS_MEMORY_COUNTERS_EX` of `size`
    // bytes, and the `_EX` struct starts with the plain one, so the cast is the documented way
    // to ask for the extended counters.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
    };
    if ok == 0 {
        log::debug!(
            "process_memory: K32GetProcessMemoryInfo: {}",
            std::io::Error::last_os_error()
        );
        return None;
    }
    Some(counters.PrivateUsage as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real reading on this machine grows by what a live, touched allocation commits.
    #[test]
    fn the_real_reading_sees_a_touched_allocation() {
        const SIZE: usize = 256 * 1024 * 1024;
        let before = footprint().expect("K32GetProcessMemoryInfo answers for this process");
        let block = vec![1u8; SIZE];
        let after = footprint().expect("K32GetProcessMemoryInfo answers for this process");
        assert!(std::hint::black_box(&block).iter().step_by(4096).all(|&b| b == 1));
        assert!(
            after >= before + (SIZE as u64) / 2,
            "a touched 256 MiB block shows in the footprint (before {before}, after {after})"
        );
    }
}
