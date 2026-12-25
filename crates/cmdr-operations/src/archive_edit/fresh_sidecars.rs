//! The `__MACOSX` entries a zip gets for what a Mac keeps beside a file's bytes (tags, comments,
//! resource forks), counted against what Cmdr's reader has room for (#2309).
//!
//! The reader counts their names with every other entry's, so they can double a zip's names and
//! push one past the limit whose plan fits. The plan can't know them: they depend on each file.
//! So they're looked for up front, and only where they could matter (`fresh_sidecar_room.rs`), and
//! counted again as they're written ([`SidecarNames`]), since a file can gain tags in between. ❌ Never
//! taken for granted: most files have none, and nobody should hear about an archive Cmdr can open.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_archive::mutator::{AttributesPrint, sidecar_entry_name};
use cmdr_fs::ignore_poison::IgnorePoison;

use super::super::types::SidecarReaders;
use super::fresh_zip_error::FreshZipError;

/// What each entry's sidecar holds of its original's xattrs, by the entry's index, as the last
/// run wrote it. An entry that isn't here has none in the archive.
pub(super) type HeldXattrs = Arc<Mutex<HashMap<usize, AttributesPrint>>>;

/// What the producer does about the sidecars it writes, one for each run of one compress.
// DEFAULT-OK: a producer nobody gave work reads the disk's own and counts and notes nothing
#[derive(Clone, Default)]
pub(super) struct SidecarWork {
    pub(super) readers: SidecarReaders,
    /// Counts their names. `None` for a producer no compress holds to a limit.
    pub(super) names: Option<Arc<SidecarNames>>,
    /// Where it notes what each holds, when the compress moves its sources.
    pub(super) held: Option<HeldXattrs>,
}

impl SidecarWork {
    /// A run starts the archive over, after one a dropped share cut off.
    pub(super) fn start_over(&self) {
        if let Some(held) = &self.held {
            held.lock_ignore_poison().clear();
        }
        if let Some(names) = &self.names {
            *names.written.lock_ignore_poison() = Written::default();
        }
    }

    /// Counts the sidecar of the entry named `entry`, before it's written.
    ///
    /// # Errors
    ///
    /// Why the producer stops, when there's no room for it.
    pub(super) fn take(&self, entry: &str) -> Result<(), FreshZipError> {
        self.names.as_ref().map_or(Ok(()), |names| names.take(entry))
    }
}

/// What to do when the sidecars' names pass the room there is: go on, or stop with this. Runs on
/// the producer's thread, and may wait for a person there.
pub(super) type OnNoRoom = Box<dyn Fn() -> Result<(), FreshZipError> + Send + Sync>;

/// Counts the names of the sidecars a producer writes.
pub(super) struct SidecarNames {
    room: usize,
    on_no_room: OnNoRoom,
    /// Someone said to go on without room. Kept across runs, so a dropped share doesn't bring the
    /// question back.
    goes_on: AtomicBool,
    written: Mutex<Written>,
}

/// The sidecars of the run underway.
// DEFAULT-OK: a run that wrote no sidecar yet has written none
#[derive(Default)]
struct Written {
    entries: u64,
    name_bytes: usize,
}

impl SidecarNames {
    pub(super) fn new(room: usize, on_no_room: OnNoRoom) -> Self {
        Self {
            room,
            on_no_room,
            goes_on: AtomicBool::new(false),
            written: Mutex::default(),
        }
    }

    /// For an archive the person already said to make: only counts.
    pub(super) fn without_limit() -> Self {
        Self::new(usize::MAX, Box::new(|| Ok(())))
    }

    fn take(&self, entry: &str) -> Result<(), FreshZipError> {
        let name_bytes = {
            let mut written = self.written.lock_ignore_poison();
            written.entries += 1;
            written.name_bytes += sidecar_entry_name(entry).len();
            written.name_bytes
        };
        if name_bytes > self.room && !self.goes_on.load(Ordering::Relaxed) {
            (self.on_no_room)()?;
            self.goes_on.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    /// How many the last run wrote.
    pub(super) fn entries(&self) -> u64 {
        self.written.lock_ignore_poison().entries
    }

    /// Whether the archive went past its room on someone's say.
    pub(super) fn went_over(&self) -> bool {
        self.goes_on.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dropped share restarts the archive, and its sidecars are counted from nothing again.
    #[test]
    fn a_run_that_starts_over_counts_from_nothing_and_keeps_the_yes() {
        let asked = Arc::new(Mutex::new(0));
        let counts_questions = {
            let asked = Arc::clone(&asked);
            Box::new(move || {
                *asked.lock_ignore_poison() += 1;
                Ok(())
            })
        };
        let room = sidecar_entry_name("a.txt").len();
        let work = SidecarWork {
            names: Some(Arc::new(SidecarNames::new(room, counts_questions))),
            ..SidecarWork::default()
        };
        let names = work.names.as_ref().expect("counted");
        for _run in 0..2 {
            work.start_over();
            work.take("a.txt").expect("it fits");
            assert_eq!((names.entries(), names.went_over()), (1, false));
        }
        for _run in 0..2 {
            work.start_over();
            work.take("a.txt").expect("it fits");
            work.take("b.txt").expect("a yes");
            assert_eq!((names.entries(), names.went_over()), (2, true));
        }
        assert_eq!(*asked.lock_ignore_poison(), 1);
    }
}
