//! Counts a transfer's names that Windows can't use as they are, while its
//! scan walks (`cmdr_fs::validation::windows_portability`), so the dialog can
//! warn before any byte moves. Destination-blind on purpose: the destination
//! can change while the dialog is open, and its `NameRules` decide which
//! classes it warns about.
//!
//! ❗ A counter and a few examples per class, ❌ never a list of names: a
//! million-file tree costs three counters and nine short strings. One string
//! scan per name, no allocation unless the name is a hit. A name counts in
//! every class it falls in, so the dialog's per-class sum can count a name in
//! two warned classes twice: an overcount of names, ❌ never a class missed.

use std::path::Path;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::copy_filter::CopyFilter;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::validation::{PortabilityWarning, windows_portability};
use cmdr_fs::volume::{CopyScanResult, ScanRecorder};

use super::super::types::NamePortabilityTally;

/// How many names each class keeps as examples.
pub(crate) const NAME_TALLY_EXAMPLES: usize = 3;

/// The running tally, and the recorder a volume walk feeds: it forwards every
/// entry to `inner` (the transfer tree's recorder) and counts its name.
pub(crate) struct NameTally {
    tally: Mutex<NamePortabilityTally>,
    inner: Option<Arc<dyn ScanRecorder>>,
    filter: CopyFilter,
}

impl NameTally {
    /// A tally that forwards each recorded entry to `inner` too.
    pub(crate) fn forwarding_to(inner: Option<Arc<dyn ScanRecorder>>) -> Self {
        Self {
            tally: Mutex::new(NamePortabilityTally::default()),
            inner,
            filter: CopyFilter::default(),
        }
    }

    /// Says nothing about a file `filter` leaves out. Only a SELECTED one is ever recorded, by a
    /// backend that walks every source it's given.
    pub(crate) fn leaving_out(self, filter: CopyFilter) -> Self {
        Self { filter, ..self }
    }

    fn note_file(&self, path: &AppPath) {
        if !self.filter.leaves_out_item(path) {
            self.note_path(path);
        }
    }

    /// Counts the last name of `path`, as a person reads it (an escape as U+FFFD).
    pub(crate) fn note_path(&self, path: &AppPath) {
        if let Some(name) = path.file_name() {
            self.note_name(&name.shown());
        }
    }

    /// Counts the last name of the local walk's native `path`, as a person reads it.
    pub(crate) fn note_native(&self, path: &Path) {
        if let Some(name) = path.file_name() {
            self.note_name(&name.to_string_lossy());
        }
    }

    fn note_name(&self, name: &str) {
        let classes = windows_portability(name);
        if classes.iter().all(Option::is_none) {
            return;
        }
        // A counter: a poisoned one still counts.
        let mut tally = self.tally.lock_ignore_poison();
        for warning in classes.into_iter().flatten() {
            let class = match warning {
                PortabilityWarning::WindowsCharacter { .. } => &mut tally.windows_characters,
                PortabilityWarning::ReservedName { .. } => &mut tally.reserved_names,
                PortabilityWarning::EndsWithSpaceOrPeriod => &mut tally.ends_with_space_or_period,
            };
            class.count += 1;
            if class.examples.len() < NAME_TALLY_EXAMPLES {
                class.examples.push(name.to_owned());
            }
        }
    }

    /// What the walk counted.
    pub(crate) fn finish(&self) -> NamePortabilityTally {
        self.tally.lock_ignore_poison().clone()
    }
}

impl ScanRecorder for NameTally {
    fn file(&self, path: &AppPath, size: u64) {
        self.note_file(path);
        if let Some(inner) = &self.inner {
            inner.file(path, size);
        }
    }

    fn file_of_unknown_size(&self, path: &AppPath) {
        self.note_file(path);
        if let Some(inner) = &self.inner {
            inner.file_of_unknown_size(path);
        }
    }

    fn dir(&self, path: &AppPath) {
        self.note_path(path);
        if let Some(inner) = &self.inner {
            inner.dir(path);
        }
    }

    /// A subtree counted without a walk: only its own name is seen. Its
    /// children's names stay uncounted, which undercounts, never invents.
    fn subtree(&self, path: &AppPath, scan: &CopyScanResult) {
        self.note_path(path);
        if let Some(inner) = &self.inner {
            inner.subtree(path, scan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_class_counts_every_name_and_keeps_a_few() {
        let tally = NameTally::forwarding_to(None);
        for i in 0..10 {
            tally.note_path(&cmdr_fs::testing::app_path_of_wire(&format!("/src/{i}:00.txt")));
        }
        tally.note_path(cmdr_fs::app_path!("/src/con.txt"));
        tally.note_path(cmdr_fs::app_path!("/src/notes."));
        tally.note_path(cmdr_fs::app_path!("/src/fine.txt"));
        let tally = tally.finish();
        assert_eq!(tally.windows_characters.count, 10);
        assert_eq!(tally.windows_characters.examples, ["0:00.txt", "1:00.txt", "2:00.txt"]);
        assert_eq!(tally.reserved_names.count, 1);
        assert_eq!(tally.reserved_names.examples, ["con.txt"]);
        assert_eq!(tally.ends_with_space_or_period.count, 1);
    }

    /// A name in several classes counts in each: a destination that warns about only one of
    /// them still hears about it.
    #[test]
    fn a_name_counts_in_every_class_it_falls_in() {
        let tally = NameTally::forwarding_to(None);
        tally.note_path(cmdr_fs::app_path!("/src/CON.a:b"));
        tally.note_path(cmdr_fs::app_path!("/src/a?."));
        let tally = tally.finish();
        assert_eq!(tally.windows_characters.count, 2);
        assert_eq!(tally.reserved_names.count, 1, "CON.a:b is a device name too");
        assert_eq!(tally.reserved_names.examples, ["CON.a:b"]);
        assert_eq!(tally.ends_with_space_or_period.count, 1, "a?. ends with a period too");
    }

    /// A million names cost a counter each: the examples never grow past
    /// their cap, however many names the walk meets.
    #[test]
    fn a_huge_tree_keeps_only_the_examples() {
        let tally = NameTally::forwarding_to(None);
        for i in 0..100_000 {
            tally.note_path(&cmdr_fs::testing::app_path_of_wire(&format!("/src/{i}?")));
        }
        let tally = tally.finish();
        assert_eq!(tally.windows_characters.count, 100_000);
        assert_eq!(tally.windows_characters.examples.len(), NAME_TALLY_EXAMPLES);
    }
}
