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
#[cfg(target_os = "windows")]
mod stream_io;

const _: fn(&File) -> bool = holds_extra_stream;
const _: fn(&Path) -> bool = holds_extra_stream_at;
const _: fn(&File) -> bool = holds_another_programs_stream;
const _: fn(&Path) -> bool = holds_another_programs_stream_at;
const _: fn(&Path) -> std::io::Result<bool> = try_holds_extra_stream_at;
const _: fn(&Path) -> std::io::Result<bool> = try_holds_another_programs_stream_at;
const _: fn(&Path) -> Option<bool> = keeps_extra_streams;
const _: fn(&File) -> Option<bool> = volume_of_open_keeps_extra_streams;
const _: fn(&File, &File) -> bool = carry_other_streams;
const _: fn(&Path, &Path) -> bool = carry_other_streams_at;
const _: fn(&Path, &Path) -> bool = wears_every_stream_of;

/// Whether the volume holding the folder at `path` keeps extra streams; `None` for one that isn't
/// there or can't say.
pub(super) use imp::keeps_extra_streams;
pub use imp::{
    carry_other_streams, carry_other_streams_at, holds_another_programs_stream, holds_another_programs_stream_at,
    holds_extra_stream, holds_extra_stream_at, try_holds_another_programs_stream_at, try_holds_extra_stream_at,
    volume_of_open_keeps_extra_streams, wears_every_stream_of,
};
/// One stream at a time, by name: what `metadata`'s Windows arm keeps attributes in.
#[cfg(target_os = "windows")]
pub(crate) use imp::{
    copy_stream, named_streams, open_item_itself, read_stream, read_stream_at, remove_stream, write_stream,
};
