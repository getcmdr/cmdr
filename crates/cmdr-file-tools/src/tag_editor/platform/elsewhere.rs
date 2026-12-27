//! The tag editor on Linux and Windows: Finder tags stop at the Mac, so the commands answer
//! "nothing to do".

use cmdr_fs::deadline::TimedOut;
use cmdr_fs::entry::TagRef;
use cmdr_fs::volume::VolumeId;
use cmdr_listing::ListingId;

use crate::tags::TagSkip;

use super::super::{
    SystemTagColorNames, TagEditRefusal, TagEditReply, TagEditRequest, TagRenameCountRefusal, TagsOnSelection,
    writer_edits,
};

/// Why Spotlight has no hits to give: off a Mac there is only "not here".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightRefusal {
    /// Spotlight doesn't exist here.
    NotHere,
}

impl From<SpotlightRefusal> for TagRenameCountRefusal {
    fn from(refusal: SpotlightRefusal) -> Self {
        match refusal {
            SpotlightRefusal::NotHere => Self::NotSearchableHere,
        }
    }
}

/// The `get_tags_on_selection` command. No item here carries a tag.
pub async fn summarize_for_command(_listing_id: ListingId, paths: Vec<String>) -> TimedOut<TagsOnSelection> {
    TimedOut {
        data: TagsOnSelection {
            item_count: u32::try_from(paths.len()).unwrap_or(u32::MAX),
            unreadable: 0,
            gone: 0,
            tags: Vec::new(),
        },
        timed_out: false,
    }
}

/// The `edit_tags` command. Nothing to write, but the names are still checked like everywhere.
///
/// # Errors
///
/// The first edit whose name can't be written, or whose color isn't one of Finder's.
pub async fn edit_for_command(
    _listing_id: ListingId,
    _paths: Vec<String>,
    edits: Vec<TagEditRequest>,
    _report_skips: impl FnOnce(&[TagSkip]) + Send + 'static,
) -> Result<TimedOut<TagEditReply>, TagEditRefusal> {
    writer_edits(edits)?;
    Ok(TimedOut {
        data: TagEditReply::default(),
        timed_out: false,
    })
}

/// Spotlight is a Mac's: no hits to rename here.
///
/// # Errors
///
/// Always [`SpotlightRefusal::NotHere`].
pub(crate) async fn spotlight_items(
    _volumes: &cmdr_volumes::VolumeManager,
    _volume_id: &VolumeId,
    _name: &str,
    _cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<cmdr_fs::app_path::AppPathBuf>, SpotlightRefusal> {
    Err(SpotlightRefusal::NotHere)
}

/// No registry and no known tags off macOS: a merge takes what the files in scope carry.
pub fn merge_color(_to: &str, in_scope: Option<u8>) -> Option<u8> {
    in_scope
}

/// No system color tags off macOS.
pub fn system_color_names() -> SystemTagColorNames {
    SystemTagColorNames {
        by_color: vec![Vec::new(); 7],
        current_red: None,
    }
}

/// The `get_tag_suggestions` command. No tags to suggest.
pub fn suggestions_for_command() -> Vec<TagRef> {
    Vec::new()
}
