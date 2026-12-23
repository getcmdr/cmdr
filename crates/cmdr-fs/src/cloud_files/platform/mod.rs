//! Picks this OS's reader for a Cloud Files item's state.

use super::{BytesPlace, PlaceholderState};
use std::io;
use std::path::Path;

#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_family = "wasm"), path = "none.rs")]
mod imp;

const _: fn(&Path) -> Option<PlaceholderState> = placeholder_state_at;
const _: fn(&Path) -> bool = is_online_only_at;
const _: fn(&Path, &Path) -> Option<String> = provider_name;
const _: fn(&Path) -> BytesPlace = place_of;
const _: fn() -> io::Result<NoDownloads> = NoDownloads::on_this_thread;

/// The state of the item at native `path` itself, read from its folder record without opening
/// it; `None` when unreadable or on an OS without Cloud Files.
pub(super) use imp::placeholder_state_at;

/// Whether the file at native `path` holds no local bytes (reading it downloads them), read off
/// metadata alone; `false` when unreadable or on an OS without cloud stubs.
pub(super) use imp::is_online_only_at;

/// Who holds native `path`, as the person knows the provider ("OneDrive"), read off the folder
/// it sits in under `home`, no I/O; `None` where Cmdr doesn't know the cloud folders (only
/// macOS's `cloud_provider` does).
pub(super) use imp::provider_name;

/// Where the bytes of the file at native `path` are, a link followed, read off metadata alone.
/// An OS without cloud stubs answers `OnDevice` for whatever it can stat.
pub(super) use imp::place_of;

/// While it lives, a read on this thread fails rather than download a cloud stub; dropping it puts
/// the thread back as it was. Only macOS has such a switch: elsewhere it does nothing. Not `Send`.
pub(super) use imp::NoDownloads;

/// The thread's download policy, for the test that pins the switch goes back.
#[cfg(all(test, target_os = "macos"))]
pub(super) use imp::{DOWNLOADS_OFF, downloads_policy};
