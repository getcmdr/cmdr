//! Linux: signal handlers, the fault's pc from the signal context; the thread count from
//! `/proc/self/status`.

use std::path::Path;

#[cfg(test)]
pub(crate) use super::unix::sample_raw_crash;
pub(crate) use super::unix::{
    convert_raw_crash, module_backtrace_frames, os_thread_name, raw_crash_file_in_use, session_raw_crash_path,
};

/// Unknown: Linux has no `_dyld_*`, and the Linux build only runs in the E2E container.
pub(crate) fn current_image_base() -> u64 {
    0
}

/// Unknown, like the base.
pub(crate) fn main_image_size() -> u64 {
    0
}

/// `uc_mcontext`'s program counter: `gregs[REG_RIP]` on x86_64, `pc` on aarch64.
///
/// # Safety
///
/// `ctx` must be the `ucontext_t` the kernel passed an `SA_SIGINFO` handler, or null.
pub(crate) unsafe fn interrupted_pc(ctx: *const libc::c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    let uc = ctx.cast::<libc::ucontext_t>();
    // SAFETY: the caller promises the kernel's live context; the registers are inline in it.
    #[cfg(target_arch = "x86_64")]
    let pc = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as u64 };
    // SAFETY: as above.
    #[cfg(target_arch = "aarch64")]
    let pc = unsafe { (*uc).uc_mcontext.pc };
    pc
}

/// The main thread's tid is the pid. `gettid` and `getpid` are argument-free syscalls, safe in a
/// signal handler.
pub(crate) fn on_main_thread() -> Option<bool> {
    // SAFETY: both are argument-free syscalls with no side effects.
    let (tid, pid) = unsafe { (libc::syscall(libc::SYS_gettid), libc::getpid()) };
    Some(tid == libc::c_long::from(pid))
}

/// No `SA_ONSTACK`: std's alternate signal stack here is 8 KB (`SIGSTKSZ`), which the handler's
/// 2 KB frame buffer plus glibc's unwinder might outgrow, losing ordinary segfault records to win
/// a stack overflow's.
pub(crate) const SIGNAL_STACK_FLAG: libc::c_int = 0;

/// Signal handlers only: Linux has no second exception channel to catch.
pub(crate) fn install_native_crash_hooks(raw_crash_path: &Path, _data_dir: &Path) {
    super::unix::install_signal_handlers(raw_crash_path);
}

/// The `Threads:` line of `/proc/self/status`.
pub(crate) fn current_thread_count() -> usize {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(count) = line.strip_prefix("Threads:") {
                return count.trim().parse().unwrap_or(0);
            }
        }
    }
    0
}

/// Always `None`: Linux keeps `std::backtrace`'s names (`DETAILS.md` § Stale binary on disk).
pub(crate) fn stale_image_frames() -> Option<Vec<String>> {
    None
}
