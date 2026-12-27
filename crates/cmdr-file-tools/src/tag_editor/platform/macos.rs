//! The tag editor on macOS: what the selection carries, the staged changes landing as one
//! write per file and ONE undoable operation, and the names it suggests. The writes go
//! through `tags_io` like every other tag write.

use cmdr_fs::deadline::{TimedOut, timeout_detached_typed};
use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::{TagEdit, tag_key};
use cmdr_fs::volume::VolumeId;
use cmdr_listing::{ListingId, Listings, RowFacts};
use cmdr_operation_log::types::Initiator;

#[path = "macos_color_names.rs"]
mod color_names;
#[path = "macos_spotlight.rs"]
mod spotlight;
pub use color_names::system_color_names;
pub use spotlight::SpotlightRefusal;
pub(crate) use spotlight::spotlight_items;

use super::super::{TagEditRefusal, TagEditReply, TagEditRequest, TagOnSelection, TagsOnSelection, writer_edits};
use crate::from_app::from_app;
use crate::tags::{TagReadError, TagSkip};
use crate::tags_io::{READ_TIMEOUT, TagWrites, WRITE_TIMEOUT, read_for_merge, volume_of_listing, wait_on};

/// What `paths` carry, for the popover's tri-state rows: each tag once ([`tag_key`]), in the
/// order the selection first shows it, with how many files carry it. Read the way a write
/// reads (strict), so the rows describe exactly what an apply merges into; a file it can't
/// read or decode counts as `unreadable`, one that's gone as `gone`, and the apply will skip both too.
pub(crate) async fn summarize(volume_id: Option<&VolumeId>, paths: Vec<String>) -> TagsOnSelection {
    let item_count = count_u32(paths.len());
    let (current, skipped) = read_for_merge(volume_id, paths).await;
    let mut tags: Vec<TagOnSelection> = Vec::new();
    for file in &current {
        let mut seen_here: Vec<String> = Vec::new();
        for tag in &file.tags {
            let key = tag_key(&tag.name).into_owned();
            if seen_here.contains(&key) {
                continue;
            }
            match tags.iter_mut().find(|row| tag_key(&row.name) == key) {
                Some(row) => row.count += 1,
                None => tags.push(TagOnSelection {
                    name: tag.name.clone(),
                    color: tag.color,
                    count: 1,
                }),
            }
            seen_here.push(key);
        }
    }
    let gone = skipped
        .iter()
        .filter(|skip| matches!(skip.reason, TagReadError::Gone(_)))
        .count();
    TagsOnSelection {
        item_count,
        unreadable: count_u32(skipped.len() - gone),
        gone: count_u32(gone),
        tags,
    }
}

/// The `get_tags_on_selection` command: [`summarize`] for `listing_id`'s rows. The reply
/// gives up after the read tier and answers an empty summary with `timed_out`.
pub async fn summarize_for_command(listing_id: ListingId, paths: Vec<String>) -> TimedOut<TagsOnSelection> {
    let app = from_app();
    let volume_id = volume_of_listing((app.listings)(), &listing_id);
    let wait = wait_on((app.volumes)(), volume_id.as_ref(), READ_TIMEOUT);
    let item_count = count_u32(paths.len());
    let work = async move { Ok::<_, ()>(summarize(volume_id.as_ref(), paths).await) };
    match timeout_detached_typed(wait, || (), |_| (), work).await {
        Ok(data) => TimedOut { data, timed_out: false },
        Err(()) => TimedOut {
            data: TagsOnSelection {
                item_count,
                unreadable: 0,
                gone: 0,
                tags: Vec::new(),
            },
            timed_out: true,
        },
    }
}

/// The `edit_tags` command: the popover's staged changes on `listing_id`'s rows, one write per
/// file, journaled as ONE `tag` operation credited to the person (its id comes back for the
/// toast's Undo). `report_skips` hears which files were left alone, like a toggle's. The reply gives up after
/// the write tier; the write lands and patches the listing all the same.
///
/// # Errors
///
/// A refused name or color, before anything is read.
pub async fn edit_for_command(
    listing_id: ListingId,
    paths: Vec<String>,
    edits: Vec<TagEditRequest>,
    report_skips: impl FnOnce(&[TagSkip]) + Send + 'static,
) -> Result<TimedOut<TagEditReply>, TagEditRefusal> {
    let edits = writer_edits(edits)?;
    let app = from_app();
    let listings = (app.listings)();
    let volume_id = volume_of_listing(listings, &listing_id);
    let wait = wait_on((app.volumes)(), volume_id.as_ref(), WRITE_TIMEOUT);
    let work = async move {
        let edited = edit_and_patch(listings, &listing_id, volume_id.as_ref(), paths, &edits, report_skips);
        Ok::<_, ()>(edited.await)
    };
    Ok(match timeout_detached_typed(wait, || (), |_| (), work).await {
        Ok(data) => TimedOut { data, timed_out: false },
        Err(()) => TimedOut {
            data: TagEditReply::default(),
            timed_out: true,
        },
    })
}

async fn edit_and_patch(
    listings: &Listings,
    listing_id: &ListingId,
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
    edits: &[TagEdit],
    report_skips: impl FnOnce(&[TagSkip]),
) -> TagEditReply {
    let mut written = TagWrites::by(Initiator::User);
    let edited = crate::tags_io::edit_tags(volume_id, paths, edits, &mut written).await;
    let changed = count_u32(written.changed_count());
    let operation_id = written.finish_off_thread(edited.is_ok()).await;
    let skipped = match edited {
        Ok(outcome) => {
            report_skips(&outcome.skipped);
            let skipped = count_u32(outcome.skipped.len());
            if !outcome.updates.is_empty() {
                listings.apply_row_facts(listing_id, RowFacts::Tags(outcome.updates));
            }
            skipped
        }
        Err(e) => {
            log::warn!(target: "tags", "a tag edit stopped partway: {e}");
            0
        }
    };
    TagEditReply {
        changed,
        skipped,
        operation_id: operation_id.map(|id| id.to_string()),
    }
}

/// The `get_tag_suggestions` command: every tag Cmdr has shown or written, Finder's own list,
/// and the seven colors (`known_tags::suggestions`).
pub fn suggestions_for_command() -> Vec<TagRef> {
    crate::tags_io::known_tags::suggestions()
}

/// The color a rename into `to` takes when it merges (`known_tags::merge_color`): Finder's
/// registry first, then `in_scope`, then the last color Cmdr saw.
pub fn merge_color(to: &str, in_scope: Option<u8>) -> Option<u8> {
    crate::tags_io::known_tags::merge_color(to, in_scope)
}

fn count_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
#[path = "macos_test.rs"]
mod tests;
