//! What a compress's plan leaves out of the archive, and what the completion says of it.

use cmdr_archive::mutator::MutationProgress;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;

use crate::endings::{ItemEnding, LeftOut as Why, OwnReason};
use crate::state::WriteOperationState;
use crate::transfer::volume::{failed_path_text, label_of};
pub(super) use crate::types::Unpackable;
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

impl Unpackable {
    /// Whether a listed entry is a symlink or a special file, which the plan leaves out.
    /// Local and ADB listings carry the full `st_mode` in `permissions`, and SFTP
    /// its file-type bits alone (`cmdr-sftp`'s `mapping.rs`), so the type answers
    /// without opening anything. ❗ That matters: a read of a FIFO blocks, and on
    /// SFTP it blocks the one `sftp-server` every operation shares. SMB and MTP have
    /// no special files and report no type bits, which never reads as special.
    pub(super) fn of(entry: &FileEntry) -> Option<Self> {
        const S_IFMT: u32 = 0o170_000;
        const REPRESENTABLE: [u32; 3] = [0o100_000, 0o040_000, 0o120_000]; // file, directory, symlink
        let kind = entry.permissions & S_IFMT;
        if entry.is_symlink {
            return Some(Self::Link);
        }
        (kind != 0 && !REPRESENTABLE.contains(&kind)).then_some(Self::SpecialFile)
    }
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

    /// Says how each item ended, once the archive is published: what it `packed`, and these. ❌ Not
    /// before, since one archive holds them all.
    pub(super) fn settle_beside(&self, packed: &MutationProgress, state: &WriteOperationState) {
        state.settle(ItemEnding::landed(packed.bytes_total), packed.entries_changed);
        state.settle_unreached();
        let other = self.count - self.links - self.special_files;
        for (why, items) in [
            (Unpackable::Link, self.links),
            (Unpackable::SpecialFile, self.special_files),
            (Unpackable::Other, other),
        ] {
            let why = Why::InOwnWords(OwnReason::Packing(why));
            state.settle(ItemEnding::LeftOut { why, bytes: 0 }, items);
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
