//! Which OS edits Finder tags: macOS. The others answer "nothing to do"
//! (`docs/guides/platform-seams.md`).

#[cfg(any(target_os = "macos", test))]
mod color_names;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_os = "windows"), path = "elsewhere.rs")]
mod imp;

pub(crate) use imp::spotlight_items;
pub use imp::{
    SpotlightRefusal, edit_for_command, merge_color, suggestions_for_command, summarize_for_command, system_color_names,
};
