//! Which text editors this OS lists for F4, and how it hands a file to one. A platform seam
//! (`docs/guides/platform-seams.md`).

use super::TextEditorList;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// An open rule's Edit app before the stored choice, pure so it's tested on every OS (only macOS has
/// open rules).
#[cfg(any(target_os = "macos", test))]
mod edit_rule;

/// Windows' editor rules, pure so they're tested on every OS (`windows.rs` asks the Shell).
#[cfg(any(target_os = "windows", test))]
mod windows_rules;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&str) -> TextEditorList = list_text_editors;
}

/// The text editors this OS lists, the system default, and which one the stored setting names
/// (`chosen_id`, canonical). Blocks; the command bounds it.
pub use imp::list_text_editors;

/// macOS: F4's launch for a native file, through `open` (`-t`, `-b`, or `-a`), in the app an open
/// rule names for Edit or else the stored choice.
#[cfg(target_os = "macos")]
pub use imp::open_in_editor;

/// Windows: F4's launch for the wire text `path`, on a Shell thread under its own deadline.
/// The `playwright-e2e` build records the file instead (`commands/file_actions/platform/windows.rs`),
/// so nothing there calls this; it stays compiled so the E2E build still type-checks the real launch.
#[cfg(target_os = "windows")]
#[cfg_attr(
    feature = "playwright-e2e",
    expect(unused_imports, reason = "the E2E build records instead of launching")
)]
pub use imp::open_in_editor;
