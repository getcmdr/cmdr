//! Extra data streams (Windows' alternate data streams) a transfer leaves behind (#1841, #2321).
//! Which streams count: `cmdr_fs::extra_streams`. [`Dropped`] says which of them don't get there:
//!
//! - **Onto a FAT or exFAT drive**, which keeps a file's bytes alone, all of them: Windows' own copy
//!   drops them without a word.
//! - **Through the volume engine** (a server, a phone, a bucket, a synchronize), the ones that hold no
//!   attribute: it carries attributes, and nobody sends the rest, though many servers could store them.
//!   The class for it is `MetadataClasses::OTHER_STREAMS`, which only a Windows disk reports, so
//!   ❌ nothing is asked per item on macOS and Linux.
//!
//! A person hears of it twice, like every other loss a destination can't help
//! (`transfer/volume/DETAILS.md` § "Copies keep the source's metadata"), and ❌ never as a question
//! mid-transfer:
//!
//! - **Before anything moves**: [`crate::Operations::find_stream_left_behind`] looks through the finished
//!   scan preview for one item that holds a stream, so the transfer dialog can say what stays
//!   behind while the originals are all still there.
//! - **On completion**: the engine counts what landed without its streams into
//!   `metadata_losses.rs`, off the source, before a move deletes it. The volume engine counts a file
//!   off the stream it reads and a folder as its metadata goes on, like every other class.
//!
//! ❗ **A move deletes an original that would lose streams only when the person confirmed with that
//! line on screen** (`VolumeCopyConfig::warned_of_lost_streams`). Every other move copies it and
//! leaves it where it is ([`DestinationStreams::would_lose`], [`would_lose_on_volume`]), and the completion counts it (#2325).
//!
//! **A copy onto a drive that keeps streams pays one volume question, ❌ nothing per file**
//! ([`DestinationStreams`]): only a drive that drops them makes the engine list a source's streams.

use cmdr_fs::volume::VolumeId;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::extra_streams::{
    holds_another_programs_stream_at, holds_extra_stream_at, try_holds_another_programs_stream_at,
    try_holds_extra_stream_at, volume_keeps_extra_streams, wears_every_stream_of,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{LOCAL_DISK_CAPS, MetadataClasses};
use cmdr_fs::volume::Volume;

use crate::state::WriteOperationState;

/// Which streams of an item a transfer leaves behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// Every one that counts: the drive holds none.
    All,
    /// The ones no attribute is kept in: the volume engine carries the attributes alone.
    OtherPrograms,
}

/// What this operation's destination does with extra streams, asked once per operation (the
/// destination folder and everything under it sit on one filesystem).
// DEFAULT-OK: an unasked cell, which claims nothing about the disk; the first item asks.
#[derive(Default)]
pub(crate) struct DestinationStreams {
    /// `Some(None)` once asked: a volume that can't say.
    keeps: OnceLock<Option<bool>>,
    /// Originals whose copy lacks one of their streams, whatever the volume keeps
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

    /// `original`'s copy lacks a stream it has, though the drive could hold it.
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
        self.asks(Dropped::All)(original)
    }

    /// What says whether an original holds a stream that's `dropped`.
    fn asks(&self, dropped: Dropped) -> fn(&Path) -> io::Result<bool> {
        #[cfg(test)]
        if let Some(pretended) = self.pretended.get() {
            return *pretended;
        }
        match dropped {
            Dropped::All => try_holds_extra_stream_at,
            Dropped::OtherPrograms => try_holds_another_programs_stream_at,
        }
    }

    /// What says whether its first item has every stream of the second that counts.
    fn compares(&self) -> impl Fn(&Path, &Path) -> bool + Send + use<> {
        // A test that plays the streams plays the first item's too.
        #[cfg(test)]
        let pretended = self.pretended.get().copied();
        move |twin, original| {
            #[cfg(test)]
            if let Some(pretended) = pretended {
                return matches!(pretended(twin), Ok(true));
            }
            wears_every_stream_of(twin, original)
        }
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

/// Whether a move from `source` to `destination` through the volume engine leaves streams behind that
/// an original may hold, so each has to be asked. ❌ Never on macOS and Linux, whose disks report none.
pub(crate) fn leaves_streams_behind(source: &dyn Volume, destination: &dyn Volume) -> bool {
    let at_risk = destination
        .metadata_caps()
        .file_classes_at_risk_from(source.metadata_caps());
    at_risk.contains(MetadataClasses::OTHER_STREAMS)
}

/// [`DestinationStreams::would_lose`] for a move that [`leaves_streams_behind`]: whether deleting the
/// file or folder at `original` on `source`, by its own streams right now, loses something for good.
/// ❗ Any doubt is a yes, and so is a stop, which the caller asks about next.
pub(crate) async fn would_lose_on_volume(state: &WriteOperationState, source: &dyn Volume, original: &AppPath) -> bool {
    let Some(native) = crate::wire_paths::local_file(source, original) else {
        return true;
    };
    let ask = state.destination_streams.asks(Dropped::OtherPrograms);
    match state.unless_stopped(move || ask(&native)).await {
        Some(Ok(holds)) => holds,
        Some(Err(error)) => error.kind() != io::ErrorKind::NotFound,
        None => true,
    }
}

/// Whether the file or link at `copy`, which an undo is about to delete since `kept` stands, holds a
/// stream `kept` lacks (#2423): none is anywhere else then. ❗ Any doubt is a yes, but a `copy` that's
/// gone holds none. Asked only of a Windows disk that keeps streams.
pub(crate) async fn holds_more_streams(
    state: &WriteOperationState,
    copy: (&dyn Volume, &AppPath),
    kept: (&dyn Volume, &AppPath),
) -> bool {
    if !copy.0.metadata_caps().reports.contains(MetadataClasses::OTHER_STREAMS) {
        return false;
    }
    let Some(native) = crate::wire_paths::local_file(copy.0, copy.1) else {
        return true;
    };
    let twin = crate::wire_paths::local_file(kept.0, kept.1);
    // Off this computer the attributes went along where there's a place for them, and nothing else did.
    let keeps_attributes = kept.0.metadata_caps().stores.contains(MetadataClasses::XATTRS);
    let dropped = match twin.is_none() && keeps_attributes {
        true => Dropped::OtherPrograms,
        false => Dropped::All,
    };
    let ask = state.destination_streams.asks(dropped);
    let wears_all = state.destination_streams.compares();
    let look = move || match ask(&native) {
        Ok(false) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Ok(true) | Err(_) => !twin.is_some_and(|twin| wears_all(&twin, &native)),
    };
    // ❌ Not cut short by a stop: a file that's home by then is finished.
    let asked = state.scope().host().runtime().spawn_blocking(look).await;
    asked.unwrap_or(true)
}

/// What a finished preview's items answered, kept beside its result so a destination typed after
/// another one doesn't open every file again.
pub(crate) type FoundStream = std::sync::Arc<FoundStreams>;

/// One answer per [`Dropped`]: the item found, or `None` when no item holds one.
// DEFAULT-OK: nobody asked yet.
#[derive(Debug, Default)]
pub(crate) struct FoundStreams {
    all: OnceLock<Option<PathBuf>>,
    other_programs: OnceLock<Option<PathBuf>>,
}

impl FoundStreams {
    fn of(&self, dropped: Dropped) -> &OnceLock<Option<PathBuf>> {
        match dropped {
            Dropped::All => &self.all,
            Dropped::OtherPrograms => &self.other_programs,
        }
    }
}

/// How many paths are taken from the preview at a time, so its lock is never held over a file.
const PATHS_AT_ONCE: usize = 256;

impl crate::Operations {
    /// The name of one item in the finished scan preview `preview_id` that holds extra data
    /// streams which a transfer to `dir` on `volume_id` would leave behind; `None` when none does,
    /// they'd go along, nobody can say, or the preview is gone. For a transfer dialog's word before
    /// anything is copied or moved.
    ///
    /// Only for items on this computer's own drives: no other scan names a native path. On macOS and
    /// Linux it answers at once.
    ///
    /// ❗ Blocks, for an open per scanned item when none holds a stream, so ❌ never call it on an
    /// async worker. It stops as soon as the preview goes: taken by the transfer, or its dialog
    /// closed.
    pub fn find_stream_left_behind(&self, preview_id: &str, volume_id: &VolumeId, dir: &AppPath) -> Option<String> {
        if !LOCAL_DISK_CAPS.reports.contains(MetadataClasses::OTHER_STREAMS) {
            return None;
        }
        self.stream_in_preview(preview_id, self.dropped_at(volume_id, dir)?)
    }

    /// Which streams a transfer from one of this computer's drives to `dir` on `volume_id` leaves
    /// behind, `None` for none or when nobody can say.
    fn dropped_at(&self, volume_id: &VolumeId, dir: &AppPath) -> Option<Dropped> {
        let volumes = self.host().volumes();
        if volumes.local_disk(volume_id).is_some() || volumes.get(volume_id)?.local_path().is_some() {
            let keeps = volume_keeps_extra_streams(&crate::wire_paths::os_key(dir)?);
            return (keeps == Some(false)).then_some(Dropped::All);
        }
        // An archive holds no streams, and a move into one keeps the originals that have some,
        // warned or not (`held_by_archive.rs`), so the dialog's line would be wrong there.
        if crate::archive_edit::archive_and_inner(dir).is_some() {
            return None;
        }
        let stores = volumes.get(volume_id)?.metadata_caps().stores;
        (!stores.contains(MetadataClasses::OTHER_STREAMS)).then_some(Dropped::OtherPrograms)
    }

    /// The name of the first item of `preview_id` that holds a stream that's `dropped`.
    fn stream_in_preview(&self, preview_id: &str, dropped: Dropped) -> Option<String> {
        self.first_in_preview(
            preview_id,
            dropped,
            match dropped {
                Dropped::All => holds_extra_stream_at,
                Dropped::OtherPrograms => holds_another_programs_stream_at,
            },
        )
    }

    /// The name of the first item of `preview_id` that `holds` one, asked of each once per `dropped`
    /// and kept.
    fn first_in_preview(&self, preview_id: &str, dropped: Dropped, holds: impl Fn(&Path) -> bool) -> Option<String> {
        let answer = self.stores().previews().found_stream(preview_id)?;
        let found = answer.of(dropped).get_or_init(|| {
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
        let (tops, leaves_out) = previews.native_tops(preview_id)?;
        // A selected link goes along as the link, and a walk from one goes through it.
        let (links, tops): (Vec<PathBuf>, Vec<PathBuf>) = tops
            .into_iter()
            .partition(|top| cmdr_fs::disk::symlink_metadata(top).is_ok_and(|meta| meta.is_symlink()));
        let walked = tops.iter().flat_map(|top| {
            cmdr_fs::dir_read::walk(top)
                .filter_entry(|entry| {
                    entry.depth() == 0 || !leaves_out.leaves_out(entry.file_name(), entry.file_type().is_dir())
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
