//! Picks this OS's opens for [`super::HeldFolder`].

#[cfg(unix)]
mod unix;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

const _: fn(&std::path::Path) -> std::io::Result<std::fs::File> = open_folder;
const _: fn(&std::fs::File) -> std::io::Result<std::path::PathBuf> = path_of;
const _: fn(&std::fs::File, &std::path::Path, &std::ffi::OsStr) -> std::io::Result<std::fs::File> = open_in;

/// The folder a path leads to, held open.
pub(super) use imp::open_folder;

/// Opens a name in the held folder, whose real path rides along, following no link.
pub(super) use imp::open_in;

/// Where an open folder is.
pub(super) use imp::path_of;
