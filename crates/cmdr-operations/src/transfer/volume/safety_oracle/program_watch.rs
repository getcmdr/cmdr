//! Clause 1 over a whole program: damage split across two steps, each lawful on
//! its own, still shows at the end.

use std::collections::BTreeSet;

use super::super::snapshot::{NameClass, Snapshot, head, name_class};
use super::{Judged, USER_BYTES_LOST};

/// The end-of-program check: every content the starting world held that no
/// step released is still reachable at the end. Damage split across two steps
/// can't hide from it.
pub(crate) struct ProgramWatch {
    start: Snapshot,
    released: BTreeSet<Vec<u8>>,
    accounted: BTreeSet<Vec<u8>>,
}

impl ProgramWatch {
    /// Watches a program that starts from `start`.
    pub(crate) fn new(start: Snapshot) -> Self {
        Self {
            start,
            released: BTreeSet::new(),
            accounted: BTreeSet::new(),
        }
    }

    /// Takes in one judged step.
    pub(crate) fn observe(&mut self, judged: &Judged) {
        self.released.extend(judged.released.iter().cloned());
        self.accounted.extend(judged.accounted.iter().cloned());
    }

    /// Asserts clause 1 over the whole program, with its message.
    pub(crate) fn assert_nothing_lost(&self, end: &Snapshot) {
        for (volume, path, bytes) in self.start.files() {
            if name_class(path) == NameClass::Scratch || self.released.contains(bytes) {
                continue;
            }
            let reachable = end.files().any(|(_, at, held)| {
                held == bytes && (name_class(at) != NameClass::Scratch || self.accounted.contains(bytes))
            });
            assert!(
                reachable,
                "{USER_BYTES_LOST}: {volume}:{path} ({}) from the starting world is gone by the end of the program, and no step authorized it\n  end:{}",
                head(bytes),
                end.listing()
            );
        }
    }
}
