//! macOS and Linux: no Shell to ask.

use std::path::PathBuf;

/// None for each.
pub(crate) fn of_programs(programs: Vec<PathBuf>) -> Vec<Option<String>> {
    vec![None; programs.len()]
}

/// None.
pub(crate) fn at_location(_location: &str, _index: i32, _size: u32) -> Option<image::RgbaImage> {
    None
}
