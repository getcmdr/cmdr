//! What a local pass does about photos whose bytes are only in the cloud: it leaves them out, says how
//! many, and never opens one (getcmdr/cmdr#2421).
//!
//! A pass asks twice. Here, up front and by metadata alone, so such a photo never joins the pass's work
//! or its progress total. Then the engine's own read asks again (`backend/platform/local_read.rs`),
//! because a provider can free a file any time in between.
//!
//! "Only in the cloud" is no outcome the store knows: ❌ no row, no `Failed`, no attempt used up. A
//! photo that has an entry keeps it, however changed the freed file looks.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::cloud_files::{BytesPlace, DeviceFiles};
use cmdr_fs::native_text::os_path;
use cmdr_fs::volume::VolumeId;

use super::MediaScheduler;
use super::enrich::{EnrichGates, ImageEntry, WalkedDirs};
use super::left_out::{LeftOut, count_in_folder};
use crate::media_index::coverage::online_only;
use crate::media_index::store::{MediaStatusRow, needs_clip, needs_enrichment};

/// How many photos an ask places between two looks at the pass's stop signal.
const ASKS_PER_STOP_CHECK: usize = 256;

/// Asks where the bytes of every image the pass would read are, and leaves out the ones only the cloud
/// has. Also answers how many of those have no entry, per folder: the photos that "aren't indexed".
///
/// "Couldn't tell" isn't left out here: it's no proof of a cloud, and the read won't open it either.
/// `None` when `cancel` stopped it part-way, so nobody publishes half a count.
pub(crate) fn ask(
    images: &[ImageEntry],
    statuses: &HashMap<String, MediaStatusRow>,
    stamp: &str,
    gates: &EnrichGates,
    files: &dyn DeviceFiles,
    cancel: &dyn Fn() -> bool,
) -> Option<(LeftOut, HashMap<String, u64>)> {
    let mut left_out = LeftOut::default();
    let mut without_entry = HashMap::new();
    let mut asked = 0usize;
    for (index, image) in images.iter().enumerate() {
        if (gates.is_excluded)(&image.path) || !(gates.should_enrich)(&image.path) {
            continue;
        }
        let stored = statuses.get(&image.path);
        if !needs_enrichment(stored, image.mtime, image.size, stamp) && !needs_clip(stored, gates.clip_stamp) {
            continue;
        }
        asked += 1;
        if asked.is_multiple_of(ASKS_PER_STOP_CHECK) && cancel() {
            return None;
        }
        if files.place_of(os_path(&image.path)) == BytesPlace::OnlineOnly {
            left_out.insert(index, images.len());
            if stored.is_none() {
                count_in_folder(&mut without_entry, &image.path);
            }
        }
    }
    Some((left_out, without_entry))
}

impl MediaScheduler {
    /// Leaves the cloud-only photos out of a pass over `images`, and publishes how many there are
    /// BEFORE the pass's work, which can run for hours: for the folders `walked`, or for the whole
    /// volume when that's `None`.
    pub(super) fn leave_out_online_only(
        &self,
        volume_id: &VolumeId,
        images: &[ImageEntry],
        statuses: &HashMap<String, MediaStatusRow>,
        gates: &EnrichGates,
        walked: Option<WalkedDirs<'_>>,
    ) -> LeftOut {
        let stamp = self.backend.analysis_stamp();
        let found = ask(
            images,
            statuses,
            &stamp,
            gates,
            self.files.as_ref(),
            &super::gate::should_stop,
        );
        // A stopped ask leaves nothing out, and the pool it precedes stops before its first image.
        let Some((left_out, without_entry)) = found else {
            return LeftOut::default();
        };
        match walked {
            Some(walked) => online_only::patch_walked_dirs(volume_id, walked, &without_entry),
            None => online_only::replace(volume_id, without_entry),
        }
        left_out
    }

    /// This scheduler over a test's own files, in the place of the disk's.
    #[cfg(test)]
    pub(crate) fn over_files(mut self, files: Arc<dyn DeviceFiles>) -> Self {
        self.files = files;
        self
    }
}

/// The disk's own files, whose places production passes ask about.
pub(super) fn system_files() -> Arc<dyn DeviceFiles> {
    Arc::new(cmdr_fs::cloud_files::SystemFiles)
}
