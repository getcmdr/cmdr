//! The `__MACOSX` entries a zip gets for what a Mac keeps beside a file's bytes (tags, comments,
//! resource forks), counted against what Cmdr's reader has room for (#2309).
//!
//! The reader counts their names with every other entry's, so they can double a zip's names and
//! push one past the limit whose plan fits. The plan can't know them: they depend on each file.
//! So they're looked for up front, and only where they could matter ([`push_over`]), and counted
//! again as they're written ([`SidecarNames`]), since a file can gain tags in between. ❌ Never
//! taken for granted: most files have none, and nobody should hear about an archive Cmdr can open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_archive::ArchiveIndex;
use cmdr_archive::mutator::sidecar_entry_name;
use cmdr_fs::ignore_poison::IgnorePoison;
use tokio_util::sync::CancellationToken;

use super::super::types::SidecarReaders;
use super::fresh_plan::{FreshPlan, PlannedSource};
use super::fresh_zip::{FreshZipError, HeldXattrs};

/// How many bytes the names of `plan`'s sidecars may add up to in a zip Cmdr opens.
pub(super) fn room_beside(plan: &FreshPlan, max_path_bytes: usize) -> usize {
    ArchiveIndex::room_for_sidecar_names(plan.entries.iter().map(|entry| entry.name.as_str()), max_path_bytes)
}

/// Whether the sidecars `plan` gets as things are now need more than `room`. Almost always
/// answered from the names alone: with a sidecar for every file they'd still fit. Only otherwise
/// does it look at the files, one after another, until it knows. Blocking.
pub(super) fn push_over(plan: &FreshPlan, room: usize, readers: SidecarReaders, cancel: &CancellationToken) -> bool {
    if !plan.sidecars {
        return false;
    }
    let could_have = || {
        plan.entries.iter().filter_map(|entry| match &entry.source {
            PlannedSource::Local(path) => Some((path, entry.name.as_str())),
            PlannedSource::Bytes(_) | PlannedSource::Remote(_) => None,
        })
    };
    // What a sidecar's name adds to its entry's, whatever the entry.
    let extra = sidecar_entry_name("a").len() - "a".len();
    let mut most = 0usize;
    if could_have().all(|(_, name)| {
        most = most.saturating_add(name.trim_end_matches('/').len() + extra);
        most <= room
    }) {
        return false;
    }
    let mut held = 0;
    could_have()
        .take_while(|_| !cancel.is_cancelled())
        .filter(|(path, _)| (readers.at)(path).is_some())
        .any(|(_, name)| {
            held += sidecar_entry_name(name).len();
            held > room
        })
}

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
    use crate::archive_edit::fresh_plan::PlannedEntry;
    use crate::archive_edit::left_out::LeftOut;
    use cmdr_fs::volume::InMemoryVolume;

    fn plan(names: &[&str]) -> FreshPlan {
        let entry = |name: &&str| PlannedEntry {
            name: name.to_string(),
            original: crate::testing::app_path_buf("/source"),
            look: None,
            source: PlannedSource::Local(name.into()),
            size: 0,
            is_directory: name.ends_with('/'),
            modified: None,
            unix_mode: None,
        };
        FreshPlan {
            source_volume: Arc::new(InMemoryVolume::new("source")),
            entries: names.iter().map(entry).collect(),
            source_bytes: 0,
            left_out: LeftOut::default(),
            sidecars: true,
        }
    }

    /// An ordinary selection is nowhere near the limit, so its files aren't opened for this.
    #[test]
    fn no_file_is_looked_at_when_a_sidecar_for_every_one_would_fit() {
        let plan = plan(&["docs/", "docs/a.txt"]);
        let most: usize = ["docs/", "docs/a.txt"]
            .map(|name| sidecar_entry_name(name).len())
            .iter()
            .sum();
        let readers = SidecarReaders {
            at: |path| panic!("looked at {}", path.display()),
            ..SidecarReaders::default()
        };
        assert!(!push_over(&plan, most, readers, &CancellationToken::new()));
    }

    /// Most files have none, so nobody hears about an archive that would open.
    #[test]
    fn only_the_sidecars_that_are_there_count() {
        let plan = plan(&["a.txt", "tagged.txt"]);
        let readers = SidecarReaders {
            at: |path| path.starts_with("tagged.txt").then(Vec::new),
            ..SidecarReaders::default()
        };
        let needed = sidecar_entry_name("tagged.txt").len();
        let over = |room| push_over(&plan, room, readers, &CancellationToken::new());
        assert!(!over(needed));
        assert!(over(needed - 1));
    }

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
