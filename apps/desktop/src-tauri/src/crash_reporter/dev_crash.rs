//! Crash a dev build on purpose, so the native crash capture can be checked on a real desktop:
//! `CMDR_DEV_CRASH=<kind>[@<seconds>]` in the backend's environment. DETAILS.md § Crashing a dev
//! build on purpose.
//!
//! Dev builds only, by construction: `mod.rs` declares this module under `debug_assertions`, so a
//! release build (an E2E build included) has no code that reads the variable or crashes.

use std::time::Duration;

#[cfg(test)]
#[path = "dev_crash_tests.rs"]
mod tests;

/// The environment variable that arms a crash.
pub(super) const ENV_VAR: &str = "CMDR_DEV_CRASH";

/// How long after the crash reporter is armed the crash fires, unless the value names a delay.
/// Long enough for the window to come up, so the crash lands in a running app.
const DEFAULT_DELAY: Duration = Duration::from_secs(3);

/// What to crash with. Each one exercises a different capture path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CrashKind {
    /// A read of an unmapped address: SIGSEGV on Unix, `EXCEPTION_ACCESS_VIOLATION` on Windows.
    AccessViolation,
    /// Unbounded recursion on a `std` thread: SIGSEGV on the guard page on Unix,
    /// `EXCEPTION_STACK_OVERFLOW` on Windows.
    StackOverflow,
    /// The C runtime's `abort()` (not Rust's `std::process::abort`, which is a `__fastfail` on
    /// Windows that no handler sees): SIGABRT everywhere.
    Abort,
    /// A Rust panic on a background thread, which the app survives: the panic hook and the
    /// in-session delivery path.
    Panic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DevCrash {
    pub kind: CrashKind,
    pub delay: Duration,
}

/// Why a `CMDR_DEV_CRASH` value didn't parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum DevCrashParseError {
    #[error("unknown crash kind {0:?} (expected access-violation, stack-overflow, abort, or panic)")]
    UnknownKind(String),
    #[error("delay {0:?} isn't a whole number of seconds")]
    BadDelay(String),
}

/// Parses `<kind>[@<seconds>]`. Kinds: `access-violation` (alias `segfault`), `stack-overflow`,
/// `abort`, `panic`; case and surrounding whitespace don't matter.
pub(super) fn parse(value: &str) -> Result<DevCrash, DevCrashParseError> {
    let value = value.trim();
    let (kind_text, delay_text) = match value.split_once('@') {
        Some((kind, delay)) => (kind.trim(), Some(delay.trim())),
        None => (value, None),
    };
    let kind = match kind_text.to_ascii_lowercase().as_str() {
        "access-violation" | "segfault" => CrashKind::AccessViolation,
        "stack-overflow" => CrashKind::StackOverflow,
        "abort" => CrashKind::Abort,
        "panic" => CrashKind::Panic,
        _ => return Err(DevCrashParseError::UnknownKind(kind_text.to_string())),
    };
    let delay = match delay_text {
        None => DEFAULT_DELAY,
        Some(text) => Duration::from_secs(
            text.parse::<u64>()
                .map_err(|_| DevCrashParseError::BadDelay(text.to_string()))?,
        ),
    };
    Ok(DevCrash { kind, delay })
}

/// Reads [`ENV_VAR`] and, when it names a crash, fires it on its own thread after the delay.
/// Called at the end of `crash_reporter::init`, once every capture path is armed.
pub(super) fn arm_from_env() {
    let Some(value) = std::env::var_os(ENV_VAR) else {
        return;
    };
    let crash = match parse(&value.to_string_lossy()) {
        Ok(crash) => crash,
        Err(err) => {
            log::warn!(target: "crash_reporter", "{ENV_VAR}: {err}; not crashing");
            return;
        }
    };
    log::warn!(
        target: "crash_reporter",
        "{ENV_VAR}: crashing on purpose with {:?} in {} s",
        crash.kind,
        crash.delay.as_secs()
    );
    let spawned = std::thread::Builder::new()
        .name("dev-crash".to_string())
        .spawn(move || {
            std::thread::sleep(crash.delay);
            fire(crash.kind);
        });
    if let Err(err) = spawned {
        log::warn!(target: "crash_reporter", "{ENV_VAR}: couldn't start the crash thread: {err}");
    }
}

unsafe extern "C" {
    /// The C runtime's `abort()`: libc on Unix, the UCRT on Windows. Both raise SIGABRT first,
    /// which is what the capture hooks.
    fn abort() -> !;
}

fn fire(kind: CrashKind) {
    match kind {
        CrashKind::AccessViolation => {
            // A low address no allocator hands out, so the read faults on every OS.
            let bad = std::ptr::null::<u8>().wrapping_add(0x10);
            // SAFETY: not sound, on purpose: this read exists to fault. Dev builds only.
            let byte = unsafe { std::ptr::read_volatile(bad) };
            log::warn!(target: "crash_reporter", "{ENV_VAR}: the bad read returned {byte} instead of faulting");
        }
        CrashKind::StackOverflow => {
            let depth = recurse(0);
            log::warn!(target: "crash_reporter", "{ENV_VAR}: recursion returned at depth {depth} instead of overflowing");
        }
        // SAFETY: `abort` takes no arguments and never returns; ending the process is the point.
        CrashKind::Abort => unsafe { abort() },
        CrashKind::Panic => panic!("{ENV_VAR}: a panic on purpose"),
    }
}

/// Recurses until the stack runs out. Each frame holds a 4 KB buffer that `black_box` keeps the
/// optimizer from removing or turning into a loop.
#[inline(never)]
fn recurse(depth: u64) -> u64 {
    let mut buffer = [0u8; 4096];
    buffer[0] = (depth & 0xff) as u8;
    let buffer = std::hint::black_box(buffer);
    if depth == u64::MAX {
        return depth;
    }
    recurse(depth + 1) + u64::from(buffer[0])
}
