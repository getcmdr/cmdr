//! How each OS catches a crash the panic hook can't see, and the process facts a crash report
//! records. A platform seam (`docs/guides/platform-seams.md`); the report, its files, and the
//! next-launch pass are portable.

use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(unix)]
mod unix;

/// Mach-O reading for the panic hook's stale-binary check (`macos.rs::stale_image_frames`).
#[cfg(target_os = "macos")]
mod macho;
#[cfg(all(test, target_os = "macos"))] // Mach-O, and most cases read the running test binary
mod macho_tests;

// The report's text for what the Unix signal handler captured. The next launch calls it on macOS
// and Linux; the tests pin it on every OS.
#[cfg(any(unix, test))]
pub(super) mod symbolicate;
#[cfg(test)]
mod symbolicate_tests;

/// Windows' capture: the unhandled-exception filter and the abort handler.
#[cfg(target_os = "windows")]
mod exception_filter;
/// The record that filter writes. Pure, so it's compiled (and tested) on every host.
#[cfg(any(target_os = "windows", test))]
pub(super) mod exception_record;

#[cfg(test)]
mod exception_record_tests;
// Windows only: crashes a child process through the real exception filter.
#[cfg(all(test, target_os = "windows"))]
mod exception_filter_tests;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path, &Path) = install_native_crash_hooks;
    let _: fn(&Path) -> std::path::PathBuf = session_raw_crash_path;
    let _: fn(&Path) -> bool = raw_crash_file_in_use;
    let _: fn(&Path, &Path) = convert_raw_crash;
    let _: fn() -> u64 = current_image_base;
    let _: fn() -> usize = current_thread_count;
    let _: fn() -> Option<Vec<String>> = module_backtrace_frames;
    let _: fn() -> Option<Vec<String>> = stale_image_frames;
    let _: fn() -> Option<String> = os_thread_name;
    #[cfg(unix)]
    let _: fn() -> u64 = main_image_size;
    #[cfg(unix)]
    let _: unsafe fn(*const libc::c_void) -> u64 = interrupted_pc;
    #[cfg(unix)]
    let _: fn() -> Option<bool> = on_main_thread;
}

/// Arms this OS's native-crash capture: the raw crash file at `raw_crash_path`, plus any
/// sidecar under `data_dir`. Call only after the next-launch pass read the previous session's
/// files, never before.
pub(super) use imp::install_native_crash_hooks;

/// The raw crash file THIS session's capture writes, given the fixed `crash-report.raw` path. On
/// Unix that fixed path (one instance at a time); on Windows one per process
/// (`crash-report.<pid>-<start ms>.raw`), since two instances can run there and each must keep
/// its own record.
pub(super) use imp::session_raw_crash_path;

/// Whether a running process still holds this raw crash file, so the next-launch pass must leave
/// it alone. Always `false` on Unix, where only one instance writes.
pub(super) use imp::raw_crash_file_in_use;

/// Bytes of a well-formed raw crash in this OS's format, for the next-launch tests.
#[cfg(test)]
pub(super) use imp::sample_raw_crash;

/// Turns the raw file that capture left at `raw_crash_path` into a report at `crash_json_path`, at
/// the next launch. The caller deletes the raw file afterwards.
pub(super) use imp::convert_raw_crash;

/// The panicking thread's frames, named from the running image itself, when an update replaced
/// the executable on disk; `None` while the file is still this image (or off macOS), so the
/// panic hook keeps `std::backtrace`'s names. `DETAILS.md` § Stale binary on disk.
pub(super) use imp::stale_image_frames;

/// The main image's load address in THIS process, or 0 when unknown. Only meaningful for a
/// report built in-process: a relaunched process has a different ASLR slide.
pub(super) use imp::current_image_base;

/// The size of the main image's `__TEXT` in THIS process, or 0 when unknown. With the base, it
/// tells our frames from a system library's. Normal context only: the signal handler reads the
/// value `install` stored.
#[cfg(unix)]
pub(super) use imp::main_image_size;

/// The interrupted program counter in a signal handler's `ucontext_t`, or 0. A plain field read,
/// so async-signal-safe. It's the one frame `backtrace()` from inside the handler can't give.
///
/// # Safety
///
/// `ctx` must be the context the kernel passed an `SA_SIGINFO` handler, or null.
#[cfg(unix)]
pub(super) use imp::interrupted_pc;

/// Whether the calling thread is the main one, or `None` when the OS can't say. Async-signal-safe.
#[cfg(unix)]
pub(super) use imp::on_main_thread;

/// Extra `sa_flags` for the crash signals: `SA_ONSTACK` where std's alternate signal stack is big
/// enough for the handler (macOS), so a stack overflow is recorded; 0 elsewhere. DETAILS.md §
/// Signal-handler limits we accept.
#[cfg(unix)]
pub(super) use imp::SIGNAL_STACK_FLAG;

/// How many threads this process has right now, or 0 when the OS can't say.
pub(super) use imp::current_thread_count;

/// This thread's stack as `module+0xoffset` frames, for a panic whose own backtrace couldn't name
/// our code (a shipped Windows binary has no PDB beside it), or `None` where the OS's own
/// backtrace is all there is.
pub(super) use imp::module_backtrace_frames;

/// The OS's name for the calling thread, for a panic on a thread `std` has no name for, or `None`.
pub(super) use imp::os_thread_name;
