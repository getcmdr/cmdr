//! Which OS has shell ways in: Windows does (`windows/`); macOS and Linux answer every call
//! with nothing. A platform seam: `docs/guides/platform-seams.md`.

use tauri::{AppHandle, Wry};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

const _: fn(&AppHandle<Wry>) -> bool = hand_off::<Wry>;
const _: fn(&AppHandle<Wry>) = start;
const _: fn(&AppHandle<Wry>) = drain_pending_task;
const _: fn() = refresh_jump_list;
const _: fn() = clear_jump_list;
const _: fn() = stop_answering;

/// Hands this launch's request to the Cmdr already running on this app's data dir, if one
/// answers. `true` means it took it and this process should exit quietly. Runs BEFORE the
/// instance lock and the logger, so it logs nothing; called again on a refused lock.
pub(crate) use imp::hand_off;

/// This process is the Cmdr now: answer later launches and act on its own launch's request.
/// Call once, after the instance lock and the logger.
pub(crate) use imp::start;

/// The main window listens now: run whatever waited for it. Called by the reveal drain.
pub(crate) use imp::drain_pending_task;

/// Redraws the jump list from the recents and the current language. Never waits on the shell.
pub(crate) use imp::refresh_jump_list;

/// Empties the jump list for "Delete all Cmdr data" and keeps it empty: later refreshes do
/// nothing, since the app quits right after. Waits for the shell (bounded), unlike a refresh.
pub(crate) use imp::clear_jump_list;

/// The app is exiting: take no more launches, so one that overlaps a restart starts afresh.
pub(crate) use imp::stop_answering;

// The Windows arm's pure parts, on the other hosts too, so macOS and Linux CI pin them. On
// Windows the arm itself declares them.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "windows/jump_list.rs"]
mod jump_list;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "windows/request.rs"]
mod request;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "windows/wire.rs"]
mod wire;
