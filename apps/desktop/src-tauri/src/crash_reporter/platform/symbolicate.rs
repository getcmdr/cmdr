//! Next-launch rendering of what the signal handler captured.
//!
//! Two shapes. [`symbolicate_addresses`] keeps every return address `backtrace()` gave, raw, for
//! `backtraceFrames`. [`render_own_fault`] turns the handler's fault record into the same
//! `osException` / `osFrames` pair macOS's own crash report fills, for when that report doesn't
//! match (Catalina writes `.crash` text, not `.ips`; a quick relaunch beats `ReportCrash`). The
//! Windows path fills the same pair from its exception record. `DETAILS.md` § "Our own fault
//! record". Unix's only: Windows' exception record renders itself (`exception_record.rs`). Pure
//! (signals arrive by name), so its tests run on every OS.

/// Format raw crash addresses for the report.
///
/// These are absolute virtual addresses from the crashed process. ASLR randomizes the base
/// on every launch, so they can't be resolved against the current process's address space,
/// and the relaunched process's own slide is useless for the job.
///
/// What makes them usable is the `imageBase` field on the report, recorded by the crashing
/// process itself (see [`super::super::CrashReport::image_base`]): `frame - image_base` is a stable
/// per-build offset, so identical crash sites group across installs, and
/// `atos -o <binary> -l <image_base> <frame…>` resolves them wherever the matching build's
/// symbols are available.
#[cfg(unix)]
pub fn symbolicate_addresses(addresses: &[u64]) -> Vec<String> {
    addresses.iter().map(|addr| format!("0x{addr:016x}")).collect()
}

/// What our own frames are called: the executable's file stem (`Cmdr` in a shipped build), the
/// same name macOS files its reports under.
#[cfg(unix)]
pub fn own_image_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Cmdr".to_string())
}

/// The main executable's extent in the crashed process: `[base, base + size)`.
#[derive(Debug, Clone, Copy)]
pub struct MainImage<'a> {
    /// What a frame in it is called: the executable's file name (`Cmdr`).
    pub name: &'a str,
    pub base: u64,
    pub size: u64,
}

impl MainImage<'_> {
    pub(crate) fn holds(&self, address: u64) -> bool {
        self.size > 0 && address >= self.base && address - self.base < self.size
    }

    /// `Cmdr+0x2b160b3` for a frame in our image, the bare address for anything else. The offset
    /// is stable per build and resolves with `atos -o Cmdr -l 0x100000000 <offset + 0x100000000>`
    /// (`DETAILS.md` § Image base). A system library's frame stays bare: without each image's load
    /// address (a path list we never ship) nothing here can say whose it is.
    pub fn render(&self, address: u64) -> String {
        if self.holds(address) {
            format!("{}+0x{:x}", self.name, address - self.base)
        } else {
            format!("0x{address:016x}")
        }
    }
}

/// The handler's fault record, as [`render_own_fault`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct Fault<'a> {
    /// The signal's name (`SIGSEGV`), as `next_launch::signal_name` spells it.
    pub signal: &'a str,
    pub address: u64,
    pub pc: u64,
    pub si_code: i32,
    pub on_main_thread: Option<bool>,
}

/// The exception line and the faulting thread's frames, from our own capture.
///
/// The line reads like macOS's (`SIGSEGV (SEGV_MAPERR) at 0x0000000000000010`) plus where the
/// fault happened and on which thread, prefixed so nobody mistakes it for the OS's verdict.
///
/// The frames start at the faulting instruction, which `backtrace()` never sees, then continue
/// with the walk past the handler's own frames and the kernel's trampoline: the leading run of
/// frames in our image (the handler), then one more (`_sigtramp` on macOS, `__restore_rt` on
/// Linux). That prefix is only recognizable when the main image's extent is known and the walk
/// starts in it; otherwise nothing is dropped. A walk that repeats the faulting instruction (glibc
/// unwinds through the signal frame) doesn't list it twice.
pub fn render_own_fault(fault: Fault<'_>, frames: &[u64], image: MainImage<'_>) -> (String, Vec<String>) {
    let mut line = format!(
        "Captured by Cmdr's signal handler: {}",
        signal_label(fault.signal, fault.si_code)
    );
    // SIGABRT's `si_addr` is meaningless; a bad access's is the whole diagnosis (a small value is
    // a null dereference at that struct offset).
    if fault.signal != "SIGABRT" {
        line.push_str(&format!(" at 0x{:016x}", fault.address));
    }
    if fault.pc != 0 {
        line.push_str(&format!(", pc {}", image.render(fault.pc)));
    }
    match fault.on_main_thread {
        Some(true) => line.push_str(", on the main thread"),
        Some(false) => line.push_str(", on a background thread"),
        None => {}
    }

    let walk = &frames[handler_prefix_len(frames, image)..];
    let walk = match walk.first() {
        Some(&first) if first == fault.pc => &walk[1..],
        _ => walk,
    };
    let rendered = (fault.pc != 0)
        .then_some(fault.pc)
        .into_iter()
        .chain(walk.iter().copied())
        .map(|address| image.render(address))
        .collect();
    (line, rendered)
}

/// How many leading frames are the handler and the kernel's trampoline (see [`render_own_fault`]).
fn handler_prefix_len(frames: &[u64], image: MainImage<'_>) -> usize {
    let ours = frames.iter().take_while(|&&frame| image.holds(frame)).count();
    if ours == 0 || ours == frames.len() {
        return 0;
    }
    ours + 1
}

/// `SIGSEGV (SEGV_MAPERR)`. The `si_code` values are the same on macOS and Linux.
fn signal_label(signal: &str, si_code: i32) -> String {
    let code = match (signal, si_code) {
        ("SIGSEGV", 1) => Some("SEGV_MAPERR"),
        ("SIGSEGV", 2) => Some("SEGV_ACCERR"),
        ("SIGBUS", 1) => Some("BUS_ADRALN"),
        ("SIGBUS", 2) => Some("BUS_ADRERR"),
        ("SIGBUS", 3) => Some("BUS_OBJERR"),
        _ => None,
    };
    match code {
        Some(code) => format!("{signal} ({code})"),
        None => signal.to_string(),
    }
}
