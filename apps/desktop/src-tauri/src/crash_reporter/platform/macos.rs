//! macOS: signal handlers, plus the uncaught Objective-C exception's reason in a sidecar
//! (`objc_exception.rs`); the image's extent from dyld, the fault's pc from the Mach context, and
//! the thread count from the Mach task.

use std::path::Path;

use super::super::objc_exception;
#[cfg(test)]
pub(crate) use super::unix::sample_raw_crash;
pub(crate) use super::unix::{
    convert_raw_crash, module_backtrace_frames, os_thread_name, raw_crash_file_in_use, session_raw_crash_path,
};

unsafe extern "C" {
    /// Mach header of the image at `image_index`. Index 0 is the main executable.
    fn _dyld_get_image_header(image_index: u32) -> *const libc::c_void;
    /// `<mach-o/getsect.h>`: the start (slide applied) and size of `segname` in the image whose
    /// header is `mhp`, or null when it has none.
    fn getsegmentdata(mhp: *const libc::c_void, segname: *const libc::c_char, size: *mut libc::c_ulong) -> *mut u8;
}

/// The main executable's mach header, which is where dyld loaded it.
pub(crate) fn current_image_base() -> u64 {
    // SAFETY: `_dyld_get_image_header` takes an image index and returns a borrowed
    // pointer (or null) without transferring ownership. Index 0 is the main
    // executable and is always loaded. We only cast the pointer to an integer
    // address and never dereference it, so a null or stale value is harmless.
    unsafe { _dyld_get_image_header(0) as u64 }
}

/// The size of the main executable's `__TEXT`, which starts at its header.
pub(crate) fn main_image_size() -> u64 {
    // SAFETY: as in `current_image_base`, index 0 is the always-loaded main executable.
    let header = unsafe { _dyld_get_image_header(0) };
    if header.is_null() {
        return 0;
    }
    let mut size: libc::c_ulong = 0;
    // SAFETY: `header` is the live main image's mach header (non-null, checked above), the segment
    // name is a NUL-terminated literal, and `size` is a valid out-pointer. `getsegmentdata` only
    // reads the header's load commands.
    let start = unsafe { getsegmentdata(header, c"__TEXT".as_ptr(), &mut size) };
    // `__TEXT` starts at the header in every image dyld loads; anything else isn't the shape the
    // next launch's offsets assume, so claim nothing.
    if start as u64 == header as u64 { size as u64 } else { 0 }
}

/// `SA_ONSTACK`: a stack overflow's fault can only be handled on another stack, and std gives the
/// main thread and every thread it spawns an alternate signal stack (`SIGSTKSZ`, 128 KiB here).
/// Without it the record stayed empty (verified with `CMDR_DEV_CRASH=stack-overflow`, macOS 27.2,
/// 2026-12-07). A thread with no alternate stack (a GCD worker) runs the handler on its own.
pub(crate) const SIGNAL_STACK_FLAG: libc::c_int = libc::SA_ONSTACK;

/// `uc_mcontext->__ss`'s program counter: `__rip` on Intel, `__pc` on Apple silicon.
///
/// # Safety
///
/// `ctx` must be the `ucontext_t` the kernel passed an `SA_SIGINFO` handler, or null.
pub(crate) unsafe fn interrupted_pc(ctx: *const libc::c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: the caller promises the kernel's context, whose `uc_mcontext` points at the machine
    // state the kernel saved for this signal (checked non-null below).
    let mc = unsafe { (*ctx.cast::<libc::ucontext_t>()).uc_mcontext };
    if mc.is_null() {
        return 0;
    }
    // SAFETY: `mc` is the kernel's live, non-null machine context for this signal.
    #[cfg(target_arch = "x86_64")]
    let pc = unsafe { (*mc).__ss.__rip };
    // SAFETY: as above.
    #[cfg(target_arch = "aarch64")]
    let pc = unsafe { (*mc).__ss.__pc };
    pc
}

/// `pthread_main_np` reads a flag in the calling thread's own pthread struct: no lock, no
/// allocation, so it's safe in a signal handler.
pub(crate) fn on_main_thread() -> Option<bool> {
    // SAFETY: no arguments, no side effects; reads the calling thread's own pthread struct.
    Some(unsafe { libc::pthread_main_np() } == 1)
}

/// The panicking thread's frames named from the running image itself, when the executable on
/// disk is no longer this image (an update replaced it); `None` while it still is, so the caller
/// keeps `std::backtrace`'s names. `std` resolves from the FILE, so after an update it named every
/// frame from the new build (CRASH-6AUVK). `DETAILS.md` § Stale binary on disk.
pub(crate) fn stale_image_frames() -> Option<Vec<String>> {
    stale_image_frames_against(std::env::current_exe().ok().as_deref())
}

/// `stale_image_frames` against the file at `exe` (`None`: unknown, which counts as stale). The
/// seam lets a test point it at a replaced file in-process: launching a copy of the 0.5 GB test
/// binary to replace its own file cost 3–5 s of macOS first-launch assessment per run.
pub(super) fn stale_image_frames_against(exe: Option<&Path>) -> Option<Vec<String>> {
    use super::macho;

    // SAFETY: as in `current_image_base`, index 0 is the always-loaded main executable.
    let header = unsafe { _dyld_get_image_header(0) }.cast::<u8>();
    if header.is_null() {
        return None;
    }
    // SAFETY: `header` is the live main image's mach header (non-null, checked above), which dyld
    // keeps mapped for the process's life and which is at least a header long.
    let head = unsafe { std::slice::from_raw_parts(header, macho::HEADER_LEN) };
    let running = macho::header(head)?;
    let len = macho::HEADER_LEN.checked_add(usize::try_from(running.sizeofcmds).ok()?)?;
    // SAFETY: dyld maps the header and its `sizeofcmds` bytes of load commands contiguously at
    // the start of `__TEXT`, for the process's life.
    let image = unsafe { std::slice::from_raw_parts(header, len) };
    let running_uuid = macho::image_uuid(image)?;
    let on_disk = exe.and_then(|exe| macho::uuid_on_disk(exe, running.cputype));
    // Unreadable counts as stale too: `std` reads the same file, so it can't name anything either.
    if on_disk == Some(running_uuid) {
        return None;
    }

    let mut frames = [std::ptr::null_mut(); super::super::signal_handler::MAX_FRAMES];
    // SAFETY: `frames` holds exactly `MAX_FRAMES` writable slots and we pass that count.
    let count = unsafe { super::super::signal_handler::backtrace(frames.as_mut_ptr(), frames.len() as libc::c_int) };
    let addresses: Vec<u64> = frames
        .iter()
        .take(usize::try_from(count).unwrap_or(0))
        .map(|&frame| frame as u64)
        .collect();
    // SAFETY: `image` starts at the main executable's header, which dyld never unloads.
    let table = unsafe { macho::symbol_table_in_memory(image) };
    let name = super::symbolicate::own_image_name();
    let main = super::symbolicate::MainImage {
        name: &name,
        base: header as u64,
        size: main_image_size(),
    };
    Some(macho::name_frames(&addresses, &main, table.as_ref()))
}

/// Signal handlers, then the Objective-C exception handler.
pub(crate) fn install_native_crash_hooks(raw_crash_path: &Path, data_dir: &Path) {
    super::unix::install_signal_handlers(raw_crash_path);
    objc_exception::install(&data_dir.join(objc_exception::FILE_NAME));
}

/// Mach API: get thread list for the current task, return the count.
pub(crate) fn current_thread_count() -> usize {
    unsafe extern "C" {
        fn mach_task_self() -> libc::mach_port_t;
    }
    // SAFETY: `thread_list` and `thread_count` are live locals whose addresses are valid
    // out-params for `task_threads`. On `KERN_SUCCESS` the kernel hands back an allocated
    // array of `thread_count` ports in `thread_list`; we hand that exact array and its byte
    // size (`thread_count * size_of::<mach_port_t>()`) back to `vm_deallocate`, freeing it
    // exactly once. We deallocate only on `KERN_SUCCESS`, where the out-params are valid.
    unsafe {
        let mut thread_list: libc::mach_port_t = 0;
        let mut thread_count: u32 = 0;
        let kr = libc::task_threads(
            mach_task_self(),
            std::ptr::addr_of_mut!(thread_list) as *mut *mut libc::mach_port_t,
            &raw mut thread_count,
        );
        if kr == libc::KERN_SUCCESS {
            // Deallocate the thread list (we only needed the count)
            libc::vm_deallocate(
                mach_task_self(),
                thread_list as libc::vm_address_t,
                (thread_count as usize) * size_of::<libc::mach_port_t>(),
            );
            thread_count as usize
        } else {
            0
        }
    }
}
