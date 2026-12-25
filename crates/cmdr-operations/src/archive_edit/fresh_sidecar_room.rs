//! Whether the `__MACOSX` entries a zip is about to get leave it small enough for Cmdr's reader,
//! looked up before the packing. `fresh_sidecars.rs` counts them again while they're written.

use cmdr_archive::ArchiveIndex;
use cmdr_archive::mutator::sidecar_entry_name;
use tokio_util::sync::CancellationToken;

use super::super::types::SidecarReaders;
use super::fresh_plan::{FreshPlan, PlannedSource};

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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::archive_edit::fresh_plan::PlannedEntry;
    use crate::archive_edit::left_out::LeftOut;
    use cmdr_fs::volume::InMemoryVolume;

    fn plan(names: &[&str]) -> FreshPlan {
        let entry = |name: &&str| PlannedEntry {
            name: name.to_string(),
            original: crate::testing::app_path_buf("/source"),
            look: None,
            node: None,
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
            grown: Default::default(),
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
}
