//! `tags_io` off macOS: Finder tags stop at the Mac, so what the rest of the app calls
//! on every platform answers "nothing to do". The real one: `tags_io.rs`.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::deadline::TimedOut;
use cmdr_fs::volume::VolumeId;
use cmdr_listing::ListingId;

const NOTHING_TO_DO: TimedOut<()> = TimedOut {
    data: (),
    timed_out: false,
};

/// No volume stores Finder tags off macOS.
pub fn holds_tags(_volume: &dyn cmdr_fs::volume::Volume) -> bool {
    false
}

/// One chunk of a tag sweep. A row off macOS holds no tags to read.
pub async fn read_chunk(_volume_id: &str, _paths: Vec<String>) -> Vec<(String, Vec<cmdr_fs::entry::TagRef>)> {
    Vec::new()
}

/// The `enrich_tags` command. A row off macOS holds no tags to read.
pub async fn enrich_listing(_listing_id: ListingId, _paths: Vec<String>) -> TimedOut<()> {
    NOTHING_TO_DO
}

/// A watcher saw `paths` change. No tags to read again.
pub fn refresh_rows(_volume_id: &VolumeId, _parent: &AppPath, _paths: Vec<AppPathBuf>) {}

/// The `toggle_tags` command. No tags to toggle.
pub async fn toggle_for_command(
    _listing_id: ListingId,
    _paths: Vec<String>,
    _color: u8,
    _report_skips: impl FnOnce(&[super::tags::TagSkip]) + Send + 'static,
) -> TimedOut<()> {
    NOTHING_TO_DO
}
