//! macOS writes Finder tags: extended attributes through `Volume`, journaled, and the open panes' rows
//! refreshed.

use cmdr_fs::volume::VolumeId;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_agent_tools::{TagAction, TagChange, TagColor, TagSkip, TagSkipReason, Tags, TagsWritten};
use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};

use crate::file_system::tags::TagReadError;
use crate::file_system::tags_io::{TagVerb, TagWriteError, TagWrites, refresh_rows};

#[path = "macos_write.rs"]
mod write_through;

use write_through::apply_tag_action;
pub(crate) use write_through::{color_of, rename_config, write};

/// Finder tags are written here, by the one write the pane `tag` tool makes.
pub(crate) fn tag_writer() -> Option<Arc<dyn Tags>> {
    Some(Arc::new(AppTags))
}

/// The app's tag writes.
struct AppTags;

impl Tags for AppTags {
    fn write<'a>(&'a self, change: TagChange) -> Pin<Box<dyn Future<Output = TagsWritten> + Send + 'a>> {
        Box::pin(write_colors(change))
    }
}

/// The Finder color index (1..=7) of a color: what a tag's `color` field holds on disk.
fn color_index(color: TagColor) -> u8 {
    match color {
        TagColor::Gray => 1,
        TagColor::Green => 2,
        TagColor::Purple => 3,
        TagColor::Blue => 4,
        TagColor::Yellow => 5,
        TagColor::Red => 6,
        TagColor::Orange => 7,
    }
}

fn verb_of(action: TagAction) -> TagVerb {
    match action {
        TagAction::Set => TagVerb::Set,
        TagAction::Toggle => TagVerb::Toggle,
        TagAction::Clear => TagVerb::Clear,
    }
}

async fn write_colors(change: TagChange) -> TagsWritten {
    let colors: Vec<u8> = change.colors.iter().copied().map(color_index).collect();
    let mut written = TagWrites::by(change.initiator);
    let applied = apply_tag_action(
        Some(change.volume_id.as_str()),
        verb_of(change.action),
        &change.paths,
        &colors,
        &mut written,
    )
    .await;
    let changed = written.changed_count() as u64;
    // What landed stays in the history, even when a later file refused: those files changed.
    let operation_id = written.finish_off_thread(applied.is_ok()).await;
    match applied {
        Ok(outcome) => {
            refresh_open_panes(
                change.volume_id.as_str(),
                outcome.updates.iter().map(|(path, _)| path.as_str()),
            );
            TagsWritten {
                changed,
                unchanged: (outcome.updates.len() as u64).saturating_sub(changed),
                skipped: outcome
                    .skipped
                    .iter()
                    .map(|skip| TagSkip {
                        path: skip.path.clone(),
                        reason: match skip.reason {
                            TagReadError::Unreadable(_) => TagSkipReason::Unreadable,
                            TagReadError::Undecodable => TagSkipReason::Undecodable,
                        },
                    })
                    .collect(),
                operation_id,
                stopped_at: None,
            }
        }
        // The colors above are the seven real ones (`each_color_is_the_finder_index_its_name_has`),
        // so a color the store refuses can't happen. If it ever did, files before it may have
        // changed: the answer keeps what landed and the operation, like a refused write, and names
        // no file (`stopped_at` is for a file a write refused at).
        Err(TagWriteError::NotAColor(_)) => TagsWritten {
            changed,
            unchanged: 0,
            skipped: Vec::new(),
            operation_id,
            stopped_at: None,
        },
        Err(TagWriteError::Refused { path, .. }) => TagsWritten {
            changed,
            unchanged: 0,
            skipped: Vec::new(),
            operation_id,
            stopped_at: Some(path),
        },
    }
}

/// Re-reads the rows the panes show for `paths`, so the colored dots show at once. A pane
/// showing none of them costs nothing (`tags_io::refresh_rows`).
fn refresh_open_panes<'a>(volume_id: &str, paths: impl Iterator<Item = &'a str>) {
    let mut by_folder: BTreeMap<String, (AppPathBuf, Vec<AppPathBuf>)> = BTreeMap::new();
    for text in paths {
        let Ok(path) = cmdr_fs::app_path::app_text::parse_on_volume(text) else {
            continue;
        };
        if let Some(parent) = path.parent() {
            let folder = by_folder
                .entry(parent.wire().into_owned())
                .or_insert_with(|| (parent.to_owned(), Vec::new()));
            folder.1.push(path);
        }
    }
    let volume_id = VolumeId::from_wire(volume_id);
    for (_, (folder, rows)) in by_folder {
        refresh_rows(&volume_id, &folder, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_system::tags::{TAGS_XATTR, system_color_name};
    use cmdr_fs::testing::test_volume_id;
    use cmdr_operation_log::types::Initiator;

    /// The seam's colors name Finder's own indexes.
    #[test]
    fn each_color_is_the_finder_index_its_name_has() {
        for (color, name) in [
            (TagColor::Red, "red"),
            (TagColor::Orange, "orange"),
            (TagColor::Yellow, "yellow"),
            (TagColor::Green, "green"),
            (TagColor::Blue, "blue"),
            (TagColor::Purple, "purple"),
            (TagColor::Gray, "gray"),
        ] {
            let canonical = system_color_name(color_index(color)).expect("a system color");
            assert!(canonical.eq_ignore_ascii_case(name), "{canonical} vs {name}");
        }
    }

    /// A real write over a local disk: what changed, what was already as asked, and a file whose tags
    /// can't be read whole is left alone and named, its bytes untouched.
    #[tokio::test]
    async fn the_seam_writes_counts_and_skips_as_the_tool_answers() {
        crate::host_wiring::file_tools::connect();
        const DISK: &str = "hosted-tags-test-disk";
        let disk =
            cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
        crate::volume_registry::get_volume_manager().register(&test_volume_id(DISK), Arc::new(disk));
        let dir = crate::test_support::TestDir::new(&format!("hosted_tags_{}", std::process::id()));
        let plain = dir.join("plain.txt");
        let garbled = dir.join("garbled.txt");
        std::fs::write(&plain, b"x").unwrap();
        std::fs::write(&garbled, b"x").unwrap();
        xattr::set(&garbled, TAGS_XATTR, b"garbage").unwrap();
        let paths = vec![
            plain.to_string_lossy().into_owned(),
            garbled.to_string_lossy().into_owned(),
        ];
        let change = |action, colors: Vec<TagColor>| TagChange {
            volume_id: test_volume_id(DISK),
            paths: paths.clone(),
            action,
            colors,
            initiator: Initiator::AiClient,
        };

        let first = write_colors(change(TagAction::Set, vec![TagColor::Red])).await;
        assert_eq!((first.changed, first.unchanged), (1, 0));
        assert_eq!(first.skipped.len(), 1);
        assert_eq!(first.skipped[0].path, paths[1]);
        assert_eq!(first.skipped[0].reason, TagSkipReason::Undecodable);
        assert!(first.stopped_at.is_none());
        assert!(
            xattr::get(&plain, TAGS_XATTR).unwrap().is_some(),
            "the readable file was tagged"
        );
        assert_eq!(
            xattr::get(&garbled, TAGS_XATTR).unwrap().as_deref(),
            Some(&b"garbage"[..]),
            "the one it couldn't read whole is left as it was"
        );

        let again = write_colors(change(TagAction::Set, vec![TagColor::Red])).await;
        assert_eq!(
            (again.changed, again.unchanged),
            (0, 1),
            "already as asked writes nothing"
        );
    }
}
