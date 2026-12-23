//! What a compress's plan leaves out of the archive, and what the completion says of it.

use cmdr_fs::app_path::AppPath;

use crate::transfer::volume::{failed_path_text, label_of};
use crate::types::{LeftOutOfArchive, LeftOutReason, TopLevelSkipped};

/// How many left-out items the completion names.
const NAMED_LEFT_OUT: usize = 3;

/// What the plan leaves out of the archive.
// DEFAULT-OK: a plan that hasn't walked anything has left nothing out
#[derive(Debug, Default, Clone)]
pub(super) struct LeftOut {
    pub(super) count: usize,
    names: Vec<String>,
    links: usize,
    special_files: usize,
    /// Those of them the person picked.
    pub(super) tops: TopLevelSkipped,
}

/// Why one item is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unpackable {
    /// Never followed: its target may be an ancestor, or elsewhere in the selection.
    Link,
    /// A fifo, socket, or device, which a zip can't hold.
    SpecialFile,
    /// Anything else: its name, the person's own answer, an agent's limits.
    Other,
}

impl LeftOut {
    pub(super) fn note(&mut self, path: &AppPath, why: Unpackable) {
        self.count += 1;
        match why {
            Unpackable::Link => self.links += 1,
            Unpackable::SpecialFile => self.special_files += 1,
            Unpackable::Other => {}
        }
        if self.names.len() < NAMED_LEFT_OUT {
            self.names
                .push(label_of(path).unwrap_or_else(|| failed_path_text(path)));
        }
    }

    /// [`Self::note`] for an item the person picked. `is_folder`: as the pane showed it, so a link
    /// to a folder is one.
    pub(super) fn note_top(&mut self, path: &AppPath, why: Unpackable, is_folder: bool) {
        self.note(path, why);
        if is_folder {
            self.tops.folders += 1;
        } else {
            self.tops.files += 1;
        }
    }

    /// `None` when nothing was left out.
    pub(super) fn for_event(&self) -> Option<LeftOutOfArchive> {
        let reason = match (self.links, self.special_files) {
            _ if self.count == 0 => return None,
            (links, special) if links + special < self.count => LeftOutReason::Other,
            (_, 0) => LeftOutReason::Links,
            (0, _) => LeftOutReason::SpecialFiles,
            _ => LeftOutReason::LinksAndSpecialFiles,
        };
        Some(LeftOutOfArchive {
            item_count: u32::try_from(self.count).unwrap_or(u32::MAX),
            names: self.names.clone(),
            reason,
        })
    }
}
