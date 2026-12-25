//! `std::fs` for a native path the app holds: the same calls, each opening exactly the item the
//! path spells.
//!
//! Why it exists: Win32 rewrites a plain path before the filesystem sees it. It strips a name's
//! trailing periods and spaces, so `C:\x\notes.` opens the NEIGHBOR `C:\x\notes`, and it reads
//! `C:\x\aux.txt` as a device. NTFS holds all three names, a folder listing reports them as they
//! are, and a delete of `notes.` through `std::fs` takes `notes` (#1842). Only a verbatim
//! `\\?\` path names them exactly.
//!
//! So a native path keeps ONE spelling everywhere it's held, joined, or compared: the plain one a
//! listing, a watcher, and the mount table report ([`AppPath::to_native_reported`]). It turns
//! verbatim only here, at the call, and only when one of its names needs it ([`openable`]): a path
//! with none (nearly every path, a long one and a share's included) reaches `std` untouched.
//! Rationale and what was rejected: `crates/cmdr-fs/DETAILS.md` § "Names Win32 rewrites".
//!
//! What removes, renames, or changes an item asks first whether it's a link that its mount acts
//! through (`dir_read/hidden_loops/mod.rs`, `refuse_acting_through`), and refuses then: on a share
//! macOS mounted, the call would take or overwrite what the link leads to.
//!
//! ❌ In a crate that holds native paths, never `std::fs` on one: `clippy.toml`'s
//! `disallowed-methods` refuses it there. On macOS and Linux each call is `std`'s own, and on
//! Windows only [`remove_file`] does more.
//!
//! [`AppPath::to_native_reported`]: crate::app_path::AppPath::to_native_reported

#![allow(
    clippy::disallowed_methods,
    reason = "the one door to `std::fs` for a held native path; each call crosses at `openable` first"
)]

mod platform;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use std::fs::{File, Metadata, OpenOptions, Permissions};

pub use crate::app_path::openable;
use crate::dir_read::hidden_loops::refuse_acting_through;

/// `std::fs::metadata`: what `path` is, following a link.
///
/// # Errors
///
/// As `std`'s, or [`openable`]'s refusal, here and in every call below.
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::metadata(openable(path.as_ref())?)
}

/// `std::fs::symlink_metadata`: what `path` itself is.
///
/// # Errors
///
/// As [`metadata`].
pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    fs::symlink_metadata(openable(path.as_ref())?)
}

/// `Path::exists`: whether something is there, following a link; `false` when it can't tell.
pub fn exists(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok()
}

/// `Path::is_dir`: whether `path` is a folder, following a link; `false` when it can't tell.
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// `std::fs::canonicalize`. On Windows its answer is verbatim, whatever `path`'s spelling.
///
/// # Errors
///
/// As [`metadata`].
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    fs::canonicalize(openable(path.as_ref())?)
}

/// `std::fs::read_link`.
///
/// # Errors
///
/// As [`metadata`].
pub fn read_link(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    fs::read_link(openable(path.as_ref())?)
}

/// `std::fs::File::open`.
///
/// # Errors
///
/// As [`metadata`].
pub fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(openable(path.as_ref())?)
}

/// `std::fs::File::create`.
///
/// # Errors
///
/// As [`metadata`].
pub fn create(path: impl AsRef<Path>) -> io::Result<File> {
    File::create(openable(path.as_ref())?)
}

/// `std::fs::File::create_new`: refuses when something is there already.
///
/// # Errors
///
/// As [`metadata`].
pub fn create_new(path: impl AsRef<Path>) -> io::Result<File> {
    File::create_new(openable(path.as_ref())?)
}

/// `std::fs::read`.
///
/// # Errors
///
/// As [`metadata`].
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    fs::read(openable(path.as_ref())?)
}

/// `std::fs::read_to_string`.
///
/// # Errors
///
/// As [`metadata`].
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    fs::read_to_string(openable(path.as_ref())?)
}

/// `OpenOptions::open`, with `options`.
///
/// # Errors
///
/// As [`metadata`].
pub fn open_with(options: &OpenOptions, path: impl AsRef<Path>) -> io::Result<File> {
    options.open(openable(path.as_ref())?)
}

/// `std::fs::create_dir`.
///
/// # Errors
///
/// As [`metadata`].
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir(openable(path.as_ref())?)
}

/// `std::fs::create_dir_all`.
///
/// # Errors
///
/// As [`metadata`].
pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir_all(openable(path.as_ref())?)
}

/// `std::fs::rename`. ❗ On Windows it REPLACES an existing destination.
///
/// # Errors
///
/// As [`metadata`].
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    refuse_acting_through(from.as_ref())?;
    refuse_acting_through(to.as_ref())?;
    fs::rename(openable(from.as_ref())?, openable(to.as_ref())?)
}

/// `std::fs::remove_file`, which takes any link as the link on every OS: `std`'s refuses one to a
/// folder on Windows, where it's a folder itself, and an original set aside or a copy taken back
/// would stay.
///
/// # Errors
///
/// As [`metadata`].
pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    refuse_acting_through(path.as_ref())?;
    platform::remove_file(&openable(path.as_ref())?)
}

/// `std::fs::remove_dir`: an empty folder.
///
/// # Errors
///
/// As [`metadata`].
pub fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    refuse_acting_through(path.as_ref())?;
    fs::remove_dir(openable(path.as_ref())?)
}

/// `std::fs::set_permissions`.
///
/// # Errors
///
/// As [`metadata`].
pub fn set_permissions(path: impl AsRef<Path>, permissions: Permissions) -> io::Result<()> {
    refuse_acting_through(path.as_ref())?;
    fs::set_permissions(openable(path.as_ref())?, permissions)
}

#[cfg(all(test, target_os = "windows"))] // Only Win32 rewrites a name; elsewhere each call is `std`'s own.
#[path = "disk_windows_test.rs"]
mod windows_tests;
