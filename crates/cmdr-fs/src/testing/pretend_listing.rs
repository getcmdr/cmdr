//! A stand-in for what a mounted share lists, since no local disk lists one name twice.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::ignore_poison::IgnorePoison;

static LISTINGS: Mutex<Vec<(PathBuf, Vec<String>)>> = Mutex::new(Vec::new());

/// While it lives, `cmdr-local`'s check for names two files share (`twin_names.rs`) reads these
/// names for the folder instead of listing it. A lookup, a pane's listing, and an operation still
/// meet the disk. Keyed by folder, so tests with folders of their own never meet.
#[must_use]
pub struct PretendListing(PathBuf);

impl PretendListing {
    /// Makes `dir` list `names`.
    pub fn of(dir: &Path, names: &[&str]) -> Self {
        let names = names.iter().map(ToString::to_string).collect();
        LISTINGS.lock_ignore_poison().push((dir.to_path_buf(), names));
        Self(dir.to_path_buf())
    }
}

impl Drop for PretendListing {
    fn drop(&mut self) {
        LISTINGS.lock_ignore_poison().retain(|(dir, _)| *dir != self.0);
    }
}

/// What a living [`PretendListing`] makes `dir` list.
pub fn pretend_names_in(dir: &Path) -> Option<Vec<String>> {
    let listings = LISTINGS.lock_ignore_poison();
    (listings.iter().find(|(listed, _)| listed == dir)).map(|(_, names)| names.clone())
}
