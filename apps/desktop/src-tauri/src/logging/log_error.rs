//! [`log_error!`](crate::log_error) and the function behind it: an error-level record that
//! names its caller's line, its backtrace as a debug record, and the word to whoever listens for
//! errors. This module knows no listener: `lib.rs` connects `error_reporter`'s ([`listen_for_errors`]).

use std::sync::OnceLock;

use super::{CallStack, ErrorSignature};

/// Log an error and tell the error listener, which is the error reporter's auto-dispatcher: it
/// opens a report window if Flow B is opted in.
///
/// Drop-in replacement for [`log::error!`] at user-visible failure sites: anything that
/// already produces a user-facing toast or that an end user would consider "this didn't
/// work." Don't migrate noisy library-level errors (`smb2`, `nusb`, etc.); the goal is
/// signal, not coverage.
///
/// Captures a backtrace at the call site ([`CallStack::capture`](crate::logging::CallStack::capture))
/// and emits it as a separate **debug-level** record under the
/// `cmdr_lib::error_reporter::backtrace` target. The fern dispatch tree pins the file
/// chain at Debug regardless of `RUST_LOG`/verbose, so the backtrace always lands in the
/// log file (and therefore in error report bundles), but stdout's Info default keeps the
/// terminal clean. The error-level message stays a single readable line.
///
/// The auto-dispatcher and the manifest's `userNote` see only the user-supplied message
/// The backtrace lives in the log file. Backtrace lines are redacted by the same
/// path-redactor every other log line goes through, so build-machine paths embedded in
/// symbol metadata don't leak.
///
/// The message has to open with a string literal, as `format!` asks anyway. That literal, before
/// anything is filled in, and the target are what [`ErrorSignature`] tells kinds of error apart by,
/// so both have to be `'static`. ❌ Don't forward somebody else's message as `"{message}"`: every
/// error passing there would be one without a signature. Hand the template along with it, as the
/// crates' `ErrorSite`s do.
///
/// The macro evaluates its arguments exactly once. The `format!()` and backtrace capture
/// happen whether or not the auto-dispatcher is enabled; the capture runs ~0.1–1 ms,
/// negligible at error-event rates. The dispatcher's hot path bails out on a single
/// atomic load when the opt-in flag is off.
///
/// ```ignore
/// use cmdr_lib::log_error;
/// log_error!("couldn't mount SMB share at {}: {}", host, err);
/// log_error!(target: "cmdr_lib::network", "DNS lookup failed: {err}");
/// ```
#[macro_export]
macro_rules! log_error {
    (target: $target:expr, $template:literal $($arg:tt)*) => {{
        let target: &'static str = $target;
        $crate::logging::report_error(
            target,
            $crate::logging::LogSite {
                module: module_path!(),
                line: line!(),
                signature: $crate::logging::ErrorSignature::of_template(target, $template),
            },
            &format!($template $($arg)*),
            $crate::logging::CallStack::capture(),
        );
    }};
    ($template:literal $($arg:tt)*) => {
        $crate::log_error!(target: module_path!(), $template $($arg)*)
    };
}

/// An error that just went into the log.
#[derive(Debug, Clone, Copy)]
pub struct LoggedError<'a> {
    /// The call site's log target.
    pub target: &'a str,
    pub message: &'a str,
    /// Which kind of error, or `None` when nothing constant names it.
    pub signature: Option<ErrorSignature>,
}

/// Lock-free to read, since a survived panic reports through here too.
static LISTENER: OnceLock<fn(LoggedError<'_>)> = OnceLock::new();

/// Connects what hears about every error, on the thread that logged it, once it's in the log. An
/// error before this is in the log all the same. The first listener stays.
pub fn listen_for_errors(listener: fn(LoggedError<'_>)) {
    let _ = LISTENER.set(listener);
}

/// The body of [`log_error!`], as a function so a caller holding a backtrace that ISN'T
/// its own can reuse the exact same three steps.
///
/// The main such caller is the crash reporter's panic courier
/// (`crate::crash_reporter::panic_courier`): it delivers a survived panic, whose backtrace
/// was captured on the *panicking* thread, so a capture here would describe the
/// courier's stack instead of the fault. The others forward a line from the frontend or from a crate
/// that can't reach the macro, with that line's own signature. Everything else goes through the macro.
///
/// `target` is passed explicitly rather than read from `module_path!()` here, so the log
/// record still carries the CALL SITE's target (the dispatch tree's per-chain filters and
/// the log format both key off it).
pub fn report_error(target: &str, site: LogSite, message: &str, stack: CallStack) {
    // Built by hand so the record carries the CALLER's module and line: the storm watchdog keys
    // on them, and every `log_error!` would otherwise be one call site, this one.
    log::logger().log(
        &log::Record::builder()
            .level(log::Level::Error)
            .target(target)
            .module_path_static(Some(site.module))
            .line(Some(site.line))
            .args(format_args!("{message}"))
            .build(),
    );
    // The signature is on this line so a triager can tell which of a report's errors it belongs to.
    let signature = site
        .signature
        .map(|signature| format!(" ({signature})"))
        .unwrap_or_default();
    stack.log_under(format!("Backtrace for [{target}]{signature} {message}:"));
    if let Some(listener) = LISTENER.get() {
        listener(LoggedError {
            target,
            message,
            signature: site.signature,
        });
    }
}

/// Where a [`log_error!`] was written, so its record names that line rather than [`report_error`]'s.
#[derive(Debug, Clone, Copy)]
pub struct LogSite {
    pub module: &'static str,
    pub line: u32,
    /// Which kind of error the line reports ([`ErrorSignature`]).
    pub signature: Option<ErrorSignature>,
}
