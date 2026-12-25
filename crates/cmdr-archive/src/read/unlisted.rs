//! Counts the files an archive holds that its listing leaves out, so a person who copied
//! everything they could see learns that the archive holds more before they delete it.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};

/// The left-out files seen so far, one per name: older versions of a file under one name are
/// normal in a tar, and a second copy of a left-out one is no second file.
///
/// It holds a hash of each name, ❌ never the name: a hostile archive can bring a million names of
/// 64 KiB, and only the count is ever told.
// DEFAULT-OK: nothing left out yet.
#[derive(Default)]
pub(super) struct UnlistedFiles {
    hasher: RandomState,
    names: HashSet<u64>,
}

impl UnlistedFiles {
    /// Notes the file named `name`: a raw name the sanitizer refused, or an accepted path the tree
    /// has no place for. No text is both, so one set holds them.
    pub(super) fn note(&mut self, name: &str) {
        self.names.insert(self.hasher.hash_one(name));
    }

    pub(super) fn count(&self) -> usize {
        self.names.len()
    }
}
