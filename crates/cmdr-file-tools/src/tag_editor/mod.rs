//! The tag editor (the ⌃T popover): what a selection carries, its staged changes landing as
//! one write per file and ONE undoable operation, and the names it suggests. The writes go
//! through `tags_io` like every other tag write; renaming a tag across files is the engine's
//! (`cmdr_operations::tag_rename`). `crates/cmdr-file-tools/DETAILS.md` § "Finder tags".
//!
//! The wire types and the name check live here, on every platform, so the commands keep one
//! signature; `platform/` holds the macOS work and the "nothing to do" answer elsewhere.

use cmdr_fs::entry::TagRef;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::finder_tags::{InvalidTagName, InvalidTagRename, MAX_TAG_COLOR, TagEdit, TagRename, check_tag_name};
use cmdr_fs::volume::VolumeId;
use cmdr_operations::{TagRenameConfig, TagRenameReach, WriteOperationError};
use serde::{Deserialize, Serialize};

mod platform;

use super::from_app::from_app;
pub use platform::{
    SpotlightRefusal, edit_for_command, merge_color, suggestions_for_command, summarize_for_command, system_color_names,
};

/// What macOS calls the seven system color tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemTagColorNames {
    /// Per color index 1-7 (slot 0 is gray), its name in every language macOS ships.
    pub by_color: Vec<Vec<String>>,
    /// The name Finder gives a red tag on this Mac today, in the system's language ("Rot" on a
    /// German Mac, whatever Cmdr speaks). `None` where it isn't known.
    pub current_red: Option<String>,
}

/// What a selection carries, for the tag editor's rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagsOnSelection {
    /// How many items were asked about.
    pub item_count: u32,
    /// How many of them had tags Cmdr couldn't read or decode: an apply leaves those alone.
    pub unreadable: u32,
    /// How many of them aren't there any more. None of these is in `unreadable`.
    pub gone: u32,
    /// Each tag once (case and Unicode form folded), in the order the selection first shows it.
    pub tags: Vec<TagOnSelection>,
}

/// One tag on a selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagOnSelection {
    /// The first spelling the selection shows.
    pub name: String,
    /// That spelling's color index, `0` none … `7` orange.
    pub color: u8,
    /// How many of the readable items carry it, in any spelling.
    pub count: u32,
}

/// One staged change from the tag editor, or an MCP `add` / `remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TagEditRequest {
    /// Add this tag to every item that lacks it (in any spelling).
    Add {
        /// The tag's name, as it should be written.
        name: String,
        /// Its color index, `0` none … `7` orange.
        color: u8,
    },
    /// Remove every spelling of this tag from every item.
    Remove {
        /// The tag's name, in any spelling.
        name: String,
    },
}

/// What an apply did.
// DEFAULT-OK: zeroes claim nothing landed, which is what a reply that gave up can honestly
// say; the write runs on and still patches the listing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagEditReply {
    /// How many items now hold tags they didn't before.
    pub changed: u32,
    /// How many items were left alone because their tags couldn't be read.
    pub skipped: u32,
    /// The operation the history undoes, `None` when nothing changed.
    pub operation_id: Option<String>,
}

/// Why the tag editor's apply refused before touching anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TagEditRefusal {
    /// A name that's empty or only spaces.
    BlankName,
    /// A name holding a line break, which Finder's format reads as the color separator.
    NameWithLineBreak,
    /// A color index past Finder's seven.
    NotAColor {
        /// The index sent.
        color: u8,
    },
}

/// Where a tag rename looks, as the rename dialog offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TagRenameScope {
    /// The items directly in the folder.
    ThisFolder,
    /// The folder's items and everything inside its folders.
    FolderAndInside,
    /// Every item Spotlight finds with the tag on the folder's disk (local disks only).
    Spotlight,
}

/// A tag rename the dialog (or the MCP `tag_in_pane` tool) asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagRenameRequest {
    /// The tag's current name, in any spelling.
    pub from: String,
    /// The new name, written as given.
    pub to: String,
    /// The color renamed tags take when the new name is a tag that already exists (a merge),
    /// `None` to keep each file's own color.
    pub merge_color: Option<u8>,
    /// Where it looks.
    pub scope: TagRenameScope,
    /// The folder the scope starts from (the pane's folder), an app path.
    pub folder: String,
}

/// What a rename would reach, for the dialog's count line and its merge warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagRenameCountReply {
    /// Items within the scope carrying the old name.
    pub carrying: u32,
    /// Items within the scope already carrying the new name (a merge's other side).
    pub carrying_target: u32,
    /// The color renamed tags take when this rename merges: Finder's registry color for the new
    /// name, else what the files in scope carry, else the last color Cmdr saw. `None` when nothing
    /// knows the new name (each file keeps its own color) or the rename only respells.
    pub merge_color: Option<u8>,
}

/// Why a rename's count has no number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TagRenameCountRefusal {
    /// The dialog stopped it (closed, or another scope or name): nothing to show.
    Stopped,
    /// Nothing can search this scope here: Spotlight off a local disk, or a folder that isn't one.
    NotSearchableHere,
    /// Spotlight didn't answer in time, so its search was stopped.
    SpotlightTimedOut,
    /// Spotlight's search couldn't run or failed.
    SpotlightUnavailable,
    /// The walk couldn't finish: the drive stopped answering, or the volume left.
    CouldNotCount,
}

/// Why a rename has no reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReachRefusal {
    /// The folder isn't an app path.
    NotAFolder,
    /// Spotlight's answer.
    Spotlight(SpotlightRefusal),
}

impl From<ReachRefusal> for TagRenameCountRefusal {
    fn from(refusal: ReachRefusal) -> Self {
        match refusal {
            ReachRefusal::NotAFolder => Self::NotSearchableHere,
            ReachRefusal::Spotlight(why) => why.into(),
        }
    }
}

/// The engine's rename for `request`, or why there's none: a name Finder can't hold.
pub fn engine_rename(request: &TagRenameRequest) -> Result<TagRename, InvalidTagRename> {
    TagRename::new(&request.from, &request.to, request.merge_color)
}

/// The engine's config for `request` (the dialog's start and the MCP `tag_in_pane` tool's), or the typed
/// refusal a start makes.
pub async fn rename_config(
    volume_id: VolumeId,
    request: TagRenameRequest,
    progress_interval_ms: u64,
) -> Result<TagRenameConfig, WriteOperationError> {
    let rename = engine_rename(&request).map_err(|_| WriteOperationError::InvalidName {
        path: request.to.clone(),
        message: ErrorDetail::path(request.to.clone()),
    })?;
    // No cancel here: the dialog's count already searched, and the deadline bounds this one.
    let reach = engine_reach(&volume_id, &request, &tokio_util::sync::CancellationToken::new())
        .await
        .map_err(|_| WriteOperationError::AttributesUnavailable {
            path: request.folder.clone(),
            reason: cmdr_fs::metadata::AttributesUnavailable::NotSupportedHere,
        })?;
    Ok(TagRenameConfig {
        rename,
        reach,
        progress_interval_ms,
    })
}

/// Where `request` looks on `volume_id`, as the engine's reach. Spotlight's hits are kept to
/// this volume: a hit on another drive belongs to that drive's volume, and one operation writes
/// through one. Its search is bounded and stops on `cancel` (`platform::spotlight_items`).
///
/// # Errors
///
/// [`ReachRefusal`]: the folder isn't an app path, or Spotlight has no hits to give.
pub(crate) async fn engine_reach(
    volume_id: &VolumeId,
    request: &TagRenameRequest,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<TagRenameReach, ReachRefusal> {
    let folder = cmdr_fs::app_path::app_text::parse_on_volume(&request.folder).map_err(|_| ReachRefusal::NotAFolder)?;
    Ok(match request.scope {
        TagRenameScope::ThisFolder => TagRenameReach::Folder(folder),
        TagRenameScope::FolderAndInside => TagRenameReach::FolderAndInside(folder),
        TagRenameScope::Spotlight => TagRenameReach::Items(
            platform::spotlight_items((from_app().volumes)(), volume_id, &request.from, cancel)
                .await
                .map_err(ReachRefusal::Spotlight)?,
        ),
    })
}

/// The rename dialog's count for `request`: the engine's finding walk within its reach, and the
/// color a merge would take ([`merge_color`]: Finder's registry, then what the scope carries).
///
/// # Errors
///
/// [`TagRenameCountRefusal`]: stopped, a scope nothing searches here, Spotlight timing out or
/// failing, or a walk that couldn't finish.
pub async fn count_rename(
    engine: &cmdr_operations::Operations,
    volume_id: &VolumeId,
    request: &TagRenameRequest,
    rename: &TagRename,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<TagRenameCountReply, TagRenameCountRefusal> {
    let reach = engine_reach(volume_id, request, cancel).await?;
    let stopped_or_failed = || {
        if cancel.is_cancelled() {
            TagRenameCountRefusal::Stopped
        } else {
            TagRenameCountRefusal::CouldNotCount
        }
    };
    let count = engine
        .tag_rename_count(volume_id, rename, &reach, cancel)
        .await
        .ok_or_else(stopped_or_failed)?;
    let merge_color = if rename.respells() {
        None
    } else {
        merge_color(rename.to(), count.target_color)
    };
    Ok(TagRenameCountReply {
        carrying: u32::try_from(count.carrying).unwrap_or(u32::MAX),
        carrying_target: u32::try_from(count.carrying_target).unwrap_or(u32::MAX),
        merge_color,
    })
}

/// The wire edits as the writer's, each name checked first: the popover's apply and the MCP
/// `tag` tool's `add` / `remove` both go through it.
///
/// # Errors
///
/// The first edit whose name can't be written, or whose color isn't one of Finder's.
pub(crate) fn writer_edits(edits: Vec<TagEditRequest>) -> Result<Vec<TagEdit>, TagEditRefusal> {
    edits
        .into_iter()
        .map(|edit| {
            let name = match &edit {
                TagEditRequest::Add { name, .. } | TagEditRequest::Remove { name } => name,
            };
            check_tag_name(name).map_err(|reason| match reason {
                InvalidTagName::Blank => TagEditRefusal::BlankName,
                InvalidTagName::LineBreak => TagEditRefusal::NameWithLineBreak,
            })?;
            Ok(match edit {
                TagEditRequest::Add { color, .. } if color > MAX_TAG_COLOR => {
                    return Err(TagEditRefusal::NotAColor { color });
                }
                TagEditRequest::Add { name, color } => TagEdit::Add(TagRef { name, color }),
                TagEditRequest::Remove { name } => TagEdit::Remove(name),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;
