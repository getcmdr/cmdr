//! Finder tags, answering the listing engine's questions about them: does this volume hold
//! tags, and what are these rows' tags.

use std::future::Future;
use std::pin::Pin;

use cmdr_fs::entry::TagRef;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_listing::host::TagReader;

/// Reads through `file_system::tags_io`, whose I/O budget the visible-range read and the
/// watcher's re-reads share. Tags exist on macOS only (`tags_io` is the per-OS arm).
pub(crate) struct AppTags;

impl TagReader for AppTags {
    fn reads_tags(&self, volume: &dyn Volume) -> bool {
        crate::file_system::tags_io::holds_tags(volume)
    }

    fn read_tags<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        paths: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Vec<(String, Vec<TagRef>)>> + Send + 'a>> {
        Box::pin(async move {
            // QA and E2E hold: a delay per whole-folder chunk, never on the visible-range read.
            if let Some(ms) = crate::test_mode::tag_read_delay::e2e_tag_read_delay_ms() {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            }
            crate::file_system::tags_io::read_chunk(volume_id.as_str(), paths).await
        })
    }
}
