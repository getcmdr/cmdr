//! Picks this OS's opens for [`super::HeldFolder`].

#[cfg(unix)]
mod unix;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

const _: fn(&std::path::Path, &std::path::Path) -> std::path::PathBuf = by_its_drive;
const _: fn(&std::path::Path) -> std::io::Result<std::fs::File> = open_folder;
const _: fn(&std::fs::File) -> std::io::Result<std::path::PathBuf> = path_of;
const _: fn(&std::fs::File, &std::path::Path, &std::ffi::OsStr) -> std::io::Result<std::fs::File> = open_in;

/// Where a folder opened by a path really is, by the drive letter that path has, when the letter stands for a network
/// share. The real path as it is on an OS without drive letters.
pub(super) use imp::by_its_drive;

/// The folder a path leads to, held open.
pub(super) use imp::open_folder;

/// Opens a name in the held folder, whose real path rides along, following no link.
pub(super) use imp::open_in;

#[cfg(all(test, target_os = "windows"))] // a mapped drive needs a server, so its rule is pinned by itself
pub(super) use imp::{below_the_letter, rooted};

/// Where an open folder is.
pub(super) use imp::path_of;
