//! Picks this OS's PAC runner. Only macOS and Windows run PAC files; Linux reads no system proxy
//! layer at all, so its arm has no runner outside tests, where Cmdr's own (`own_runner/`) stands in.

use std::time::Duration;

use crate::entries::{Entry, PacSource};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

// ❗ Windows and tests only: this is what links the JavaScript engine, which must reach no other
// OS's app (`Cargo.toml` has it as a Windows dependency, and a dev one for every OS's tests).
#[cfg(any(target_os = "windows", test))]
pub(crate) mod own_runner;

const _: fn(&PacSource, &str, Duration) -> Option<Vec<Entry>> = execute;
const _: fn(&PacSource) -> Option<Vec<Entry>> = after_overrun;

/// Runs the PAC `source` names for `url` on THIS thread, giving up after about `timeout`: the
/// ordered list it answers, or `None` when it couldn't run (unreachable, broken, too slow, or a
/// source this OS has no runner for).
pub(crate) use imp::execute;

/// The answer when [`execute`] outlived even the margin past its budget: `None` (couldn't run)
/// unless this OS knows enough of the PAC to say that going on without it isn't safe.
pub(crate) use imp::after_overrun;

/// Reads and frees a WinHTTP-allocated string, for the Windows system arm's settings read too.
#[cfg(target_os = "windows")]
pub(crate) use imp::take_global_string;

/// WPAD's PAC URL on this network, for the Windows system arm's background discovery.
#[cfg(target_os = "windows")]
pub(crate) use imp::detect_pac_url;
