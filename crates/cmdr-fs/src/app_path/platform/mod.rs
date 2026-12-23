//! What an app path asks of the host: its flavor and namer, how its `OsStr` spells a name,
//! and (macOS, Linux, Windows) the `PathBuf` crossing itself. The conversions are pure and
//! live above the seam; each arm only moves bytes or UTF-16 units in and out of `OsStr`.

use std::borrow::Cow;
use std::ffi::OsStr;

use super::{Namer, PathFlavor};

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

const _: PathFlavor = HOST_FLAVOR;
const _: Namer = HOST_NAMER;
const _: fn(&OsStr) -> Cow<'_, str> = os_name_to_app;
const _: fn(&str) -> Cow<'_, OsStr> = app_to_os;
const _: fn(&super::AppPath) -> Option<std::path::PathBuf> = super::AppPath::native_if_any;
#[cfg(cmdr_host)]
const _: fn(&super::AppPath) -> Result<std::path::PathBuf, super::NativeRefusal> = super::AppPath::to_native;
#[cfg(cmdr_host)]
const _: fn(&super::AppPath) -> Result<std::path::PathBuf, super::NativeRefusal> = super::AppPath::to_native_plain;
#[cfg(cmdr_host)]
const _: fn(&super::AppName) -> Result<std::ffi::OsString, super::NativeRefusal> = super::AppName::to_native;
#[cfg(cmdr_host)]
const _: fn(&std::path::Path) -> Result<super::AppPathBuf, super::NotAnAppPath> = super::AppPathBuf::from_native;
#[cfg(cmdr_host)]
const _: fn(&std::path::Path, PathFlavor) -> Result<super::AppPathBuf, super::NotAnAppPath> =
    super::AppPathBuf::from_native_as;

#[cfg(cmdr_host)]
const _: fn(&std::path::Path) -> std::io::Result<std::path::PathBuf> = expand_short_names;
#[cfg(cmdr_host)]
const _: fn(&std::path::Path) -> Cow<'_, std::path::Path> = exact_spelling;

/// `path` (a native path the OS reported) with every 8.3 short name spelled long
/// (`GetLongPathNameW`), the spelling a listing shows: `TEMP` under an account name past
/// eight characters is `C:\Users\LONGNA~1\…`. Windows only has short names; elsewhere it's
/// `path` as is. An inbound crossing that isn't a listing's own child goes through it first.
///
/// # Errors
///
/// What `GetLongPathNameW` answers, a missing path included.
#[cfg(cmdr_host)]
pub use imp::expand_short_names;

/// The spelling of a native path that opens the very item it names: the path itself, but on
/// Windows the verbatim one (`\\?\`) where Win32 would read a plain one as another item. A caller
/// that lists or stats goes through `dir_read::as_listed`, whose docs say who must not.
#[cfg(cmdr_host)]
pub(crate) use imp::exact_spelling;

/// This OS's flavor: drives and UNC shares on Windows, `/` elsewhere (the browser build's
/// demo tree is POSIX).
pub(super) use imp::HOST_FLAVOR;

/// How this host's own disks name things: UTF-16 units on Windows, bytes elsewhere.
pub(super) use imp::HOST_NAMER;

/// The app spelling of `os` (a name or a whole path): its text, every unit the host's
/// decoder rejects escaped; borrowed when it's valid Unicode text holding no escape-range
/// code point.
pub(crate) use imp::os_name_to_app;

/// The `OsStr` an app spelling stands for, every escape of this host's alphabet decoded back
/// to its byte or unit; borrowed when there's none.
pub(crate) use imp::app_to_os;
