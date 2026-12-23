//! Where each OS reads and writes the live F-key mode and says when Cmdr becomes the active app.
//! A platform seam: `docs/guides/platform-seams.md`. Only macOS has a mode to switch; the other
//! arms answer "nothing here", so the feature is inert there and its UI hides behind the
//! `standardFunctionKeys` capability.

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod unsupported;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> bool = is_supported;
    let _: fn() -> Option<u32> = read_mode;
    let _: fn(u32) -> Result<(), i32> = write_mode;
    let _: fn() -> Option<String> = boot_session;
    let _: fn(fn(bool)) = observe_activation;
    let _: fn(&mut std::process::Command) = detach_guard;
    let _: fn() = close_inherited_descriptors;
}

/// Sets up the guard's launch so it outlives what stops Cmdr: its own process group, so a Ctrl-C
/// in the terminal running a dev build stops Cmdr and leaves the guard to restore.
pub(crate) use imp::detach_guard;

/// In the guard: closes every descriptor past stdio it was handed. Rust opens its own with
/// close-on-exec, but a framework's descriptor without the flag (a lock file, a socket) would
/// otherwise outlive Cmdr inside the guard.
pub(crate) use imp::close_inherited_descriptors;

/// Whether this OS has an F-key mode Cmdr can switch.
pub(crate) use imp::is_supported;

/// The live `HIDFKeyMode`, `None` when it can't be read.
pub(crate) use imp::read_mode;

/// Sets the live `HIDFKeyMode`; `Err` carries the OS's status code.
pub(crate) use imp::write_mode;

/// An id that changes with every boot, `None` when unreadable.
pub(crate) use imp::boot_session;

/// Calls `on_change(true)` when Cmdr becomes the active app and `on_change(false)` when it stops
/// being it, app-wide (every Cmdr window counts). Reports the current state once at install. Call
/// once, on the main thread.
pub(crate) use imp::observe_activation;
