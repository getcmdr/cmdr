//! How this OS lists an item's extra streams.

use std::fs::File;
use std::path::Path;

#[cfg_attr(unix, path = "no_streams.rs")]
#[cfg_attr(target_family = "wasm", path = "no_streams.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;
/// Pure, so every OS tests it.
#[cfg(any(test, target_os = "windows"))]
mod records;

const _: fn(&File) -> bool = holds_extra_stream;
const _: fn(&Path) -> bool = holds_extra_stream_at;
const _: fn(&Path) -> std::io::Result<bool> = try_holds_extra_stream_at;
const _: fn(&Path) -> Option<bool> = keeps_extra_streams;
const _: fn(&File) -> Option<bool> = volume_of_open_keeps_extra_streams;

/// Whether the volume holding the folder at `path` keeps extra streams; `None` for one that isn't
/// there or can't say.
pub(super) use imp::keeps_extra_streams;
pub use imp::{
    holds_extra_stream, holds_extra_stream_at, try_holds_extra_stream_at, volume_of_open_keeps_extra_streams,
};
