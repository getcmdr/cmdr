//! Which "Open with" picks "Send to" remembers. Pure, so every OS tests the rule, though only
//! macOS's menu asks it (`menu/open_with/platform/macos_send_to.rs`).

use cmdr_fs::file_extension::{NameKind, has_package_suffix};

/// Where an "Open with" pick came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickedFrom {
    /// A remembered app: it moves up.
    SendTo,
    /// A listed candidate.
    Listed,
    /// "Other…": the list didn't have it.
    Other,
}

/// Whether a pick goes first in "Send to": from "Send to" or "Other…" always, a listed app only
/// when a row is a folder. A listed app picked for files alone stays out: its type's own list
/// already offers it, and the short list stays for what it's for.
pub fn should_remember(picked: PickedFrom, rows_hold_a_folder: bool) -> bool {
    match picked {
        PickedFrom::SendTo | PickedFrom::Other => true,
        PickedFrom::Listed => rows_hold_a_folder,
    }
}

/// Whether a row is a folder, for "Send to" and the "Other…" panel's words. A package (`.rtfd`,
/// `.app`) is an item macOS shows as a file, so it counts as one.
pub fn rows_hold_a_folder(kinds: impl IntoIterator<Item = NameKind>) -> bool {
    kinds.into_iter().any(|kind| kind == NameKind::Folder)
}

/// A row's kind read off its name, for the moment before macOS has said (`NSURLIsPackageKey`,
/// on the menu's fact thread): a folder with a known package suffix is a package. A package
/// suffix the list doesn't know reads as a folder until macOS answers.
pub fn kind_by_name(name: &str, is_directory: bool) -> NameKind {
    NameKind::of(is_directory, is_directory && has_package_suffix(name))
}
