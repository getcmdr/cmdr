//! Extra data streams (Windows' alternate data streams) a transfer's destination can't hold: FAT
//! and exFAT keep a file's bytes alone, and Windows' own copy drops the rest without a word
//! (#1841). Which streams count: `cmdr_fs::extra_streams`.
//!
//! A person hears of it twice, like every other loss a destination can't help
//! (`transfer/volume/DETAILS.md` § "Copies keep the source's metadata"), and ❌ never as a question
//! mid-transfer:
//!
//! - **Before anything moves**: [`crate::Operations::find_stream_left_behind`] looks through the finished
//!   scan preview for one item that holds a stream, so the transfer dialog can say what stays
//!   behind while the originals are all still there.
//! - **On completion**: the engine counts what landed without its streams into
//!   `metadata_losses.rs`, off the source, before a move deletes it.
//!
//! ❗ **A move deletes an original that would lose streams only when the person confirmed with that
//! line on screen** (`VolumeCopyConfig::warned_of_lost_streams`). Every other move copies it and
//! leaves it where it is ([`DestinationStreams::would_lose`]), and the completion counts it (#2325).
//!
//! **A copy onto a drive that keeps streams pays one volume question, ❌ nothing per file**
//! ([`DestinationStreams`]): only a drive that drops them makes the engine list a source's streams.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::extra_streams::{holds_extra_stream_at, try_holds_extra_stream_at, volume_keeps_extra_streams};
use cmdr_fs::ignore_poison::IgnorePoison;

/// What this operation's destination does with extra streams, asked once per operation (the
/// destination folder and everything under it sit on one filesystem).
// DEFAULT-OK: an unasked cell, which claims nothing about the disk; the first item asks.
#[derive(Default)]
pub(crate) struct DestinationStreams {
    /// `Some(None)` once asked: a volume that can't say.
    keeps: OnceLock<Option<bool>>,
    /// Originals whose copy got their own bytes alone, whatever the volume keeps
    /// ([`Self::note_copied_without`]).
    copied_without: Mutex<HashSet<PathBuf>>,
    #[cfg(test)]
    pretended: OnceLock<fn(&Path) -> io::Result<bool>>,
}

impl DestinationStreams {
    fn keeps_at(&self, landing: &Path) -> Option<bool> {
        *self.keeps.get_or_init(|| volume_keeps_extra_streams(landing))
    }

    /// Whether the volume holding `landing` drops them. A volume that can't say isn't taken to: a
    /// note about a loss that didn't happen is worse than none.
    pub(crate) fn drops_at(&self, landing: &Path) -> bool {
        self.keeps_at(landing) == Some(false)
    }

    /// Whether the volume holding `landing` says it keeps them.
    pub(crate) fn keeps_all_at(&self, landing: &Path) -> bool {
        self.keeps_at(landing) == Some(true)
    }

    /// `original` was copied by the plain loop, which leaves every stream behind (Windows, where
    /// `CopyFileExW` can't copy to that place).
    #[allow(dead_code, reason = "only Windows' native copy has the plain loop stand in for it")]
    pub(crate) fn note_copied_without(&self, original: &Path) {
        self.copied_without.lock_ignore_poison().insert(original.to_path_buf());
    }

    /// Whether a move to `landing` loses something for good when it deletes `original`, a file or a
    /// folder, by its own streams right now. ❗ Any doubt is a yes, unlike [`Self::drops_at`]'s: a volume
    /// that can't say, and an original whose streams didn't list. One that's gone has none left.
    pub(crate) fn would_lose(&self, landing: &Path, original: &Path) -> bool {
        if self.keeps_all_at(landing) && !self.copied_without.lock_ignore_poison().contains(original) {
            return false;
        }
        match self.streams_of(original) {
            Ok(holds) => holds,
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    fn streams_of(&self, original: &Path) -> io::Result<bool> {
        #[cfg(test)]
        if let Some(pretended) = self.pretended.get() {
            return pretended(original);
        }
        try_holds_extra_stream_at(original)
    }

    /// Plays a FAT stick, which no test may mount.
    #[cfg(test)]
    pub(crate) fn drop_all_for_test(&self) {
        let _ = self.keeps.set(Some(false));
    }

    /// Plays an NTFS disk, for an OS whose volumes can't say.
    #[cfg(test)]
    pub(crate) fn keep_all_for_test(&self) {
        let _ = self.keeps.set(Some(true));
    }

    /// Plays NTFS originals, for an OS or a failure that has none: `streams_of` answers for each.
    #[cfg(test)]
    pub(crate) fn pretend_for_test(&self, streams_of: fn(&Path) -> io::Result<bool>) {
        let _ = self.pretended.set(streams_of);
    }
}

/// What a finished preview's items answered, kept beside its result so a destination typed after
/// another one doesn't open every file again.
pub(crate) type FoundStream = std::sync::Arc<OnceLock<Option<PathBuf>>>;

/// How many paths are taken from the preview at a time, so its lock is never held over a file.
const PATHS_AT_ONCE: usize = 256;

impl crate::Operations {
    /// The name of one item in the finished scan preview `preview_id` that holds extra data
    /// streams which the drive holding `dir` on `volume_id` would drop; `None` when none does, the
    /// drive keeps them or can't say, or the preview is gone. For a transfer dialog's word before
    /// anything is copied or moved.
    ///
    /// Only between two of this computer's own drives, where the local engines count the same loss
    /// ([`self`]). On macOS and Linux it answers at once.
    ///
    /// ❗ Blocks, for an open per scanned item when none holds a stream, so ❌ never call it on an
    /// async worker. It stops as soon as the preview goes: taken by the transfer, or its dialog
    /// closed.
    pub fn find_stream_left_behind(&self, preview_id: &str, volume_id: &str, dir: &AppPath) -> Option<String> {
        let on_this_computer = self.host().volumes().local_disk(volume_id).is_some()
            || self.host().volumes().get(volume_id)?.local_path().is_some();
        if !on_this_computer || volume_keeps_extra_streams(&crate::wire_paths::os_key(dir)?) != Some(false) {
            return None;
        }
        self.stream_in_preview(preview_id)
    }

    /// The name of the first item of `preview_id` that holds an extra stream.
    fn stream_in_preview(&self, preview_id: &str) -> Option<String> {
        self.first_in_preview(preview_id, holds_extra_stream_at)
    }

    /// The name of the first item of `preview_id` that `holds` one, asked of each once and kept.
    fn first_in_preview(&self, preview_id: &str, holds: impl Fn(&Path) -> bool) -> Option<String> {
        let answer = self.stores().previews().found_stream(preview_id)?;
        let found = answer.get_or_init(|| {
            self.first_listed(preview_id, &holds)
                .or_else(|| self.first_walked(preview_id, &holds))
        });
        let name = found.as_ref()?.file_name()?;
        Some(
            cmdr_fs::app_path::AppNameBuf::from_native_os(name)
                .ok()?
                .shown()
                .into_owned(),
        )
    }

    /// [`Self::first_in_preview`] over the files and folders the boot drive's scan listed.
    fn first_listed(&self, preview_id: &str, holds: &impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let previews = self.stores().previews();
        let mut from = 0;
        while let Some(paths) = previews.local_paths_from(preview_id, from, PATHS_AT_ONCE) {
            if paths.is_empty() {
                break;
            }
            from += paths.len();
            if let Some(found) = paths.into_iter().find(|path| holds(path)) {
                return Some(found);
            }
        }
        None
    }

    /// [`Self::first_in_preview`] for items on another drive of this computer, whose scan counts
    /// without listing (`CachedScanResult::from_volume_batch`): walks them again, past what the
    /// scan left out.
    fn first_walked(&self, preview_id: &str, holds: &impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let previews = self.stores().previews();
        let (tops, os_junk) = previews.native_tops(preview_id)?;
        // A selected link goes along as the link, and a walk from one goes through it.
        let (links, tops): (Vec<PathBuf>, Vec<PathBuf>) = tops
            .into_iter()
            .partition(|top| cmdr_fs::disk::symlink_metadata(top).is_ok_and(|meta| meta.is_symlink()));
        let walked = tops.iter().flat_map(|top| {
            cmdr_fs::dir_read::walk(top)
                .filter_entry(|entry| {
                    entry.depth() == 0 || !os_junk.leaves_out(entry.file_name(), entry.file_type().is_dir())
                })
                .flatten()
                .map(cmdr_fs::dir_read::WalkEntry::into_path)
        });
        links
            .into_iter()
            .chain(walked)
            .enumerate()
            .take_while(|(nth, _)| nth % PATHS_AT_ONCE != 0 || previews.found_stream(preview_id).is_some())
            .map(|(_, path)| path)
            .find(|path| holds(path))
    }
}

#[cfg(test)]
#[path = "stream_losses_tests.rs"]
mod tests;
