use std::path::Path;

use super::super::signal_handler;

/// The async-signal-safe handlers for the fatal signals, writing raw addresses to a pre-opened
/// fd at `raw_crash_path`.
pub(crate) fn install_signal_handlers(raw_crash_path: &Path) {
    signal_handler::install(raw_crash_path);
}

/// The fixed path: one instance writes at a time.
pub(crate) fn session_raw_crash_path(fixed: &Path) -> std::path::PathBuf {
    fixed.to_path_buf()
}

/// Never: only one instance writes, and it opens its file after the next-launch pass.
pub(crate) fn raw_crash_file_in_use(_path: &Path) -> bool {
    false
}

/// A SIGSEGV in the signal handler's v3 format: a null-ish read at 0x10 on the main thread, in our
/// image (base 0x1_0000_0000, 1 MiB of `__TEXT`). The walk is the handler's frame, the trampoline
/// (outside the image), then two of ours.
#[cfg(test)]
pub(crate) fn sample_raw_crash() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"CMCR");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&libc::SIGSEGV.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&0x1_0000_0000u64.to_le_bytes());
    bytes.extend_from_slice(&0x10_0000u64.to_le_bytes()); // image size
    bytes.extend_from_slice(&0x10u64.to_le_bytes()); // fault address
    bytes.extend_from_slice(&0x1_0000_0f00u64.to_le_bytes()); // fault pc
    bytes.extend_from_slice(&1i32.to_le_bytes()); // SEGV_MAPERR
    bytes.extend_from_slice(&3u32.to_le_bytes()); // thread known + main
    bytes.extend_from_slice(&0x1_0000_0100u64.to_le_bytes()); // the handler
    bytes.extend_from_slice(&0x7fff_0000_1000u64.to_le_bytes()); // the trampoline
    bytes.extend_from_slice(&0x1_0000_1000u64.to_le_bytes());
    bytes.extend_from_slice(&0x1_0000_2000u64.to_le_bytes());
    let mut version = [0u8; 32];
    version[..5].copy_from_slice(b"0.1.0");
    bytes.extend_from_slice(&version);
    bytes
}

/// The signal handler's raw file, through `next_launch`.
pub(crate) fn convert_raw_crash(crash_json_path: &Path, raw_crash_path: &Path) {
    super::super::next_launch::convert_raw_signal_crash(crash_json_path, raw_crash_path);
}

/// `None`: on Unix the panic hook's frames have names already, from the binary's symbol table or the
/// symbol file a stripped Mac app ships (`own_frames`).
pub(crate) fn module_backtrace_frames() -> Option<Vec<String>> {
    None
}

/// The OS's name for the calling thread (`pthread_getname_np`), or `None` when it has none.
/// It names what `std` can't: a thread Rust didn't spawn (a dispatch queue's worker carries
/// the queue's label), and every thread `std` named, as `std` passes its name down.
pub(crate) fn os_thread_name() -> Option<String> {
    let mut buf = [0 as libc::c_char; 64];
    // SAFETY: `buf` is writable for its whole length, and `pthread_self` is the calling thread,
    // alive for the call.
    let rc = unsafe { libc::pthread_getname_np(libc::pthread_self(), buf.as_mut_ptr(), buf.len()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: on success the name is NUL-terminated within `buf` (it truncates to fit).
    let name = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}
