//! Async-signal-safe capture of a native crash (SIGSEGV / SIGBUS / SIGABRT).
//!
//! One SIGBUS isn't a crash: a read of a mapped file whose disk went away is recovered first
//! (`cmdr_fs::mapped_file_faults`), and the handler returns. `DETAILS.md` § "A dead mapped page
//! is recovered before anything is recorded".
//!
//! Unix only, and a world apart from the panic hook next door: a signal handler may call
//! nothing that allocates, locks, or formats. So this side writes fixed-width binary
//! records to an fd opened at [`install`] time, and `crate::crash_reporter` turns them into
//! a `CrashReport` at the next launch (`native_frames.rs`). The file format, the ASLR image
//! base, and why each call in the handler is safe are documented at each site and in
//! `DETAILS.md` § Image base and § "Our own fault record".

use std::os::unix::io::RawFd;
use std::path::Path;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

/// Max stack frames to capture in the signal handler.
pub(super) const MAX_FRAMES: usize = 256;

/// Pre-opened fd for writing raw crash data. Set at init, read in signal handler.
static RAW_FD: AtomicI32 = AtomicI32::new(-1);

// The raw crash file format (binary, every integer little-endian):
//   - 4 bytes: magic "CMCR"
//   - 4 bytes: version (u32)
//   - 4 bytes: signal number (i32)
//   - 4 bytes: frame count (u32)
//   - 8 bytes: main-image load address (u64; 0 when unknown)
//   v3 adds, before the frames:
//   - 8 bytes: main image's `__TEXT` size (u64; 0 when unknown)
//   - 8 bytes: the faulting address, `si_addr` (u64)
//   - 8 bytes: the interrupted instruction, the program counter in the signal context (u64; 0
//     when unknown)
//   - 4 bytes: `si_code` (i32)
//   - 4 bytes: thread flags (u32): `THREAD_KNOWN`, `THREAD_MAIN`
//   then:
//   - N * 8 bytes: return addresses from `backtrace()` (u64)
//   - 32 bytes: app version (zero-padded ASCII)
const MAGIC: &[u8; 4] = b"CMCR";
const VERSION: u32 = 3;
/// The format before the fault record existed. Still read: a crash right before an update is
/// assembled by the updated build.
const VERSION_2: u32 = 2;
const APP_VERSION_FIELD_LEN: usize = 32;
/// Byte offset where a v2 file's frame addresses start: header (16) + image base (8).
const V2_FRAMES_START: usize = 24;
/// Byte offset where a v3 file's frame addresses start: v2's 24 + the 32-byte fault record.
const V3_FRAMES_START: usize = 56;

/// The thread flags' bit for "the handler could tell which thread this was".
const THREAD_KNOWN: u32 = 1;
/// The thread flags' bit for "the crash was on the main thread".
const THREAD_MAIN: u32 = 2;

/// Load address of the main executable, captured at init.
///
/// Resolved in [`install`] (normal context) rather than in the handler, so the
/// handler only has to do an atomic load, which IS async-signal-safe. The dyld
/// lookup itself isn't, so it must never move into the handler.
static IMAGE_BASE: AtomicU64 = AtomicU64::new(0);

/// Size of the main executable's `__TEXT` segment, captured at init like [`IMAGE_BASE`]. With it,
/// the next launch can tell our frames (`Cmdr+0x…`, resolvable against the released binary) from a
/// system library's.
static IMAGE_SIZE: AtomicU64 = AtomicU64::new(0);

unsafe extern "C" {
    /// macOS/glibc `backtrace()` from execinfo.h: async-signal-safe on macOS.
    pub(super) fn backtrace(buffer: *mut *mut libc::c_void, size: libc::c_int) -> libc::c_int;
}

pub fn install(raw_crash_path: &Path) {
    // Pre-open the fd for the raw crash file; the handler truncates it to 0
    // before writing. Without one the
    // handlers still go in: a fault on a mapped file whose disk went away is
    // recovered either way, and only the crash record is lost.
    match open_raw_crash_file(raw_crash_path) {
        Some(fd) => RAW_FD.store(fd, Ordering::SeqCst),
        None => log::warn!("Crash reporter: couldn't open the raw crash file, so a native crash won't be recorded"),
    }

    // Resolve the ASLR base and the image's extent now, while we're still in normal context. The
    // handler can then just load the atomics (signal-safe); the dyld calls themselves are not.
    IMAGE_BASE.store(super::platform::current_image_base(), Ordering::SeqCst);
    IMAGE_SIZE.store(super::platform::main_image_size(), Ordering::SeqCst);
    // The same reason: the image table the mapped-file recovery reads is filled
    // from dyld's callbacks, which only normal context may register.
    cmdr_fs::mapped_file_faults::prepare();

    // Register signal handlers for SIGSEGV, SIGBUS, SIGABRT.
    //
    // ❌ No `SA_RESETHAND`: a recovered SIGBUS returns, and the next dead page has to
    // find this handler still in place. The crash path restores the default itself.
    for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGABRT] {
        register(sig);
    }
}

/// Puts [`signal_handler`] on `sig`.
pub(super) fn register(sig: libc::c_int) {
    // SAFETY: `action` is zeroed before use, so every field starts in a valid state;
    // `sigemptyset` then empties `sa_mask`. `sa_sigaction` points at `signal_handler`,
    // a valid `extern "C"` SA_SIGINFO handler with the matching signature. `&action` is
    // a live, fully-initialized `sigaction`, and the null `oldact` pointer is allowed.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = signal_handler as *const () as usize;
        // `SIGNAL_STACK_FLAG` is `SA_ONSTACK` on macOS, so a stack overflow's fault is
        // handled on std's alternate stack instead of the overflowed one.
        action.sa_flags = libc::SA_SIGINFO | super::platform::SIGNAL_STACK_FLAG;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(sig, &action, std::ptr::null_mut());
    }
}

/// The raw crash file, opened for the handler to write, or `None`. Made fresh and owner-only
/// (`cmdr_fs::private_file`): the next-launch pass already read or kept aside whatever was here, and
/// a file reused in place would keep its older, looser mode.
fn open_raw_crash_file(raw_crash_path: &Path) -> Option<RawFd> {
    use std::os::unix::io::IntoRawFd;
    let _ = std::fs::remove_file(raw_crash_path);
    let file = cmdr_fs::private_file::create_new(raw_crash_path).ok()?;
    Some(file.into_raw_fd())
}

/// Puts `sig` back on its default action. `sigaction` is async-signal-safe.
fn restore_default_action(sig: libc::c_int) {
    // SAFETY: a zeroed `sigaction` is `SIG_DFL` with an empty mask and no flags, a valid
    // value to install; the null `oldact` pointer is allowed.
    unsafe {
        let action: libc::sigaction = std::mem::zeroed();
        // Test builds only: a child that faults on purpose exits here instead, so macOS files no
        // report. DETAILS.md § "A test that faults on purpose exits instead of dying".
        #[cfg(test)]
        let action = super::signal_handler_tests::exit_action().unwrap_or(action);
        libc::sigaction(sig, &action, std::ptr::null_mut());
    }
}

/// Whether the crashing thread is the main one, as [`THREAD_KNOWN`] / [`THREAD_MAIN`] bits.
fn thread_flags() -> u32 {
    match super::platform::on_main_thread() {
        Some(true) => THREAD_KNOWN | THREAD_MAIN,
        Some(false) => THREAD_KNOWN,
        None => 0,
    }
}

/// Async-signal-safe signal handler. Only uses atomics, `write()`, plain reads of the kernel's
/// `siginfo_t` and context, and the calls `mapped_file_faults::recover` documents.
extern "C" fn signal_handler(sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    // A read of a mapped file whose disk went away isn't a crash: the page becomes
    // zeros and the load runs again. It never takes a page of a loaded image, so a
    // code-page fault still lands below.
    // SAFETY: called from this signal handler with the kernel's own `siginfo_t`.
    if unsafe { cmdr_fs::mapped_file_faults::recover(sig, info) } {
        return;
    }
    // From here it's a crash. Restoring the default first is what `SA_RESETHAND`
    // used to do, so the re-raise below (or a fault re-executing) ends the process.
    restore_default_action(sig);

    let fd = RAW_FD.load(Ordering::SeqCst);
    if fd < 0 {
        // No file to record into. The raise stays pending while the handler runs
        // and kills the process on return, exactly as with no handler at all.
        // SAFETY: `raise` is async-signal-safe; no allocation or locking on this path.
        unsafe { libc::raise(sig) };
        return;
    }

    // Seek to beginning and truncate.
    // SAFETY: `fd` was checked non-negative above and is the pre-opened crash-file fd.
    // `lseek`/`ftruncate` are async-signal-safe; no allocation or locking on this path.
    unsafe {
        libc::lseek(fd, 0, libc::SEEK_SET);
        libc::ftruncate(fd, 0);
    }

    // Capture raw instruction pointer addresses
    let mut frames: [*mut libc::c_void; MAX_FRAMES] = [std::ptr::null_mut(); MAX_FRAMES];
    // SAFETY: `frames` is a stack array of exactly `MAX_FRAMES` valid slots, and we pass
    // that same count, so `backtrace` writes within bounds. `backtrace` is async-signal-safe
    // on macOS (Linux glibc is safe in practice); no allocation or locking on this path.
    let frame_count = unsafe { backtrace(frames.as_mut_ptr(), MAX_FRAMES as libc::c_int) };
    let frame_count = if frame_count < 0 { 0 } else { frame_count as u32 };

    // The fault record: plain reads of what the kernel handed us.
    let (fault_address, si_code) = if info.is_null() {
        (0, 0)
    } else {
        // SAFETY: `info` is the kernel's live, non-null `siginfo_t` for this signal; both are
        // plain field reads.
        unsafe { ((*info).si_addr() as u64, (*info).si_code) }
    };
    // SAFETY: `ctx` is the kernel's context argument to this `SA_SIGINFO` handler.
    let fault_pc = unsafe { super::platform::interrupted_pc(ctx) };

    // Write header: magic + version + signal + frame_count + image base + fault record
    write_bytes(fd, MAGIC);
    write_bytes(fd, &VERSION.to_le_bytes());
    write_bytes(fd, &sig.to_le_bytes());
    write_bytes(fd, &frame_count.to_le_bytes());
    // Plain atomic loads: async-signal-safe (the dyld lookups happened at install).
    write_bytes(fd, &IMAGE_BASE.load(Ordering::Relaxed).to_le_bytes());
    write_bytes(fd, &IMAGE_SIZE.load(Ordering::Relaxed).to_le_bytes());
    write_bytes(fd, &fault_address.to_le_bytes());
    write_bytes(fd, &fault_pc.to_le_bytes());
    write_bytes(fd, &si_code.to_le_bytes());
    write_bytes(fd, &thread_flags().to_le_bytes());

    // Write frame addresses as u64 LE
    for frame in frames.iter().take(frame_count as usize) {
        let addr = *frame as u64;
        write_bytes(fd, &addr.to_le_bytes());
    }

    // Write app version (zero-padded to fixed length)
    let version_bytes = env!("CARGO_PKG_VERSION").as_bytes();
    let mut version_buf = [0u8; APP_VERSION_FIELD_LEN];
    let copy_len = version_bytes.len().min(APP_VERSION_FIELD_LEN);
    version_buf[..copy_len].copy_from_slice(&version_bytes[..copy_len]);
    write_bytes(fd, &version_buf);

    // Close and re-raise to get the default behavior (core dump, etc.)
    // SAFETY: `fd` is the valid pre-opened crash-file fd (checked non-negative above);
    // `close` and `raise` are async-signal-safe, with no allocation or locking on this path.
    unsafe {
        libc::close(fd);
        libc::raise(sig);
    }
}

/// Async-signal-safe write helper.
fn write_bytes(fd: RawFd, buf: &[u8]) {
    let mut written = 0;
    while written < buf.len() {
        // SAFETY: `buf[written..]` is an in-bounds subslice (`written < buf.len()`), so the
        // pointer and length (`buf.len() - written`) describe valid initialized bytes.
        // `write` is async-signal-safe; no allocation or locking on this path.
        let n = unsafe { libc::write(fd, buf[written..].as_ptr().cast(), buf.len() - written) };
        if n <= 0 {
            break;
        }
        written += n as usize;
    }
}

/// What the handler recorded, read back at the next launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSignalCrash {
    pub signal: i32,
    /// `backtrace()`'s return addresses, the handler's own frames first.
    pub frames: Vec<u64>,
    /// The main image's load address; 0 when the crashing build couldn't determine it.
    pub image_base: u64,
    /// The main image's `__TEXT` size; 0 when unknown (a v2 file, non-macOS Unix).
    pub image_size: u64,
    /// The fault record, `None` for a v2 file.
    pub fault: Option<FaultRecord>,
    pub app_version: String,
}

/// The handler's own account of the fault: where, at what instruction, and on which thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultRecord {
    /// `si_addr`: the address the bad access touched (SIGSEGV / SIGBUS).
    pub address: u64,
    /// The interrupted instruction; 0 when the handler couldn't read it.
    pub pc: u64,
    pub si_code: i32,
    /// `Some(true)` for the main thread, `None` when the handler couldn't tell.
    pub on_main_thread: Option<bool>,
}

/// Reads the raw crash file the handler wrote, v3 or v2.
/// Returns None (and deletes the file) if it doesn't exist or is corrupt.
pub fn read_raw_crash(path: &Path) -> Option<RawSignalCrash> {
    let data = std::fs::read(path).ok()?;
    let parsed = parse_raw_crash(&data);
    if parsed.is_none() {
        let _ = std::fs::remove_file(path);
    }
    parsed
}

fn parse_raw_crash(data: &[u8]) -> Option<RawSignalCrash> {
    let u32_at = |at: usize| {
        data.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let u64_at = |at: usize| {
        data.get(at..at + 8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    };

    if data.len() < V2_FRAMES_START + APP_VERSION_FIELD_LEN {
        log::info!("Crash reporter: raw crash file too small, discarding");
        return None;
    }
    if &data[0..4] != MAGIC {
        log::info!("Crash reporter: raw crash file bad magic, discarding");
        return None;
    }

    let version = u32_at(4)?;
    let frames_start = match version {
        VERSION => V3_FRAMES_START,
        VERSION_2 => V2_FRAMES_START,
        other => {
            log::info!("Crash reporter: raw crash file version mismatch ({other}), discarding");
            return None;
        }
    };

    let signal = u32_at(8)? as i32;
    let frame_count = u32_at(12)? as usize;
    let image_base = u64_at(16)?;

    let frames_end = frame_count
        .checked_mul(8)
        .and_then(|bytes| bytes.checked_add(frames_start))?;
    if data.len() < frames_end + APP_VERSION_FIELD_LEN {
        log::info!("Crash reporter: raw crash file truncated, discarding");
        return None;
    }

    let (image_size, fault) = if version == VERSION {
        let flags = u32_at(52)?;
        let fault = FaultRecord {
            address: u64_at(32)?,
            pc: u64_at(40)?,
            si_code: u32_at(48)? as i32,
            on_main_thread: (flags & THREAD_KNOWN != 0).then_some(flags & THREAD_MAIN != 0),
        };
        (u64_at(24)?, Some(fault))
    } else {
        (0, None)
    };

    let frames = (0..frame_count)
        .map(|i| u64_at(frames_start + i * 8))
        .collect::<Option<Vec<_>>>()?;

    let version_slice = &data[frames_end..frames_end + APP_VERSION_FIELD_LEN];
    let app_version = std::str::from_utf8(version_slice)
        .ok()?
        .trim_end_matches('\0')
        .to_string();

    Some(RawSignalCrash {
        signal,
        frames,
        image_base,
        image_size,
        fault,
        app_version,
    })
}
