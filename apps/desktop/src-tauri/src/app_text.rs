//! App-path TEXT read as the app path it spells, for any layer: a pane's row, a stored path, a
//! path the frontend sent. The door for a sent path (`crate::wire_path`) reads through here,
//! and so do the subsystems below it that get rows as `String`s (the sync-status badges, a
//! favorite's folder), so there's one reading of app text, ❌ never a `Path::new` of it.
//!
//! The readings live in `cmdr_fs::app_path::app_text`, shared with the Tauri-free crates.

pub(crate) use cmdr_fs::app_path::app_text::{
    last_name, native, native_plain, of_native, parse, parse_on_volume, realpath,
};
