//! The one Finder tag write behind the pane `tag` tool and the agents' `Tags` seam.

use cmdr_fs::entry::TagRef;
use cmdr_fs::volume::VolumeId;
use futures_util::future::{BoxFuture, FutureExt};

use crate::file_system::tag_editor::{TagRenameRequest, TagRenameScope};
use crate::file_system::tags::{TagToggleOutcome, system_color_name};
use crate::file_system::tags_io::{
    TagVerb, TagWriteError, TagWrites, apply_merge, clear_tags, edit_tags, read_for_merge, toggle_colors,
};
use cmdr_operations::{TagRenameConfig, WriteOperationError};
use cmdr_tools::from_app::{
    TagEdits, TagRenameAsk, TagRenameWhere, TagWriteAsk, TagsApplied, TagsLeftAlone, TagsWritten,
};

/// How often a tag rename reports its progress.
const RENAME_PROGRESS_INTERVAL_MS: u64 = 200;

/// Writes what `ask` says and journals it as one operation.
pub(crate) fn write(ask: TagWriteAsk) -> BoxFuture<'static, TagsWritten> {
    async move {
        let volume_id = ask.volume_id.as_ref();
        let mut written = TagWrites::by(ask.initiator);
        let applied = match &ask.edits {
            TagEdits::Set(colors) => {
                apply_tag_action(
                    volume_id.map(VolumeId::as_str),
                    TagVerb::Set,
                    &ask.paths,
                    colors,
                    &mut written,
                )
                .await
            }
            TagEdits::Toggle(colors) => {
                apply_tag_action(
                    volume_id.map(VolumeId::as_str),
                    TagVerb::Toggle,
                    &ask.paths,
                    colors,
                    &mut written,
                )
                .await
            }
            TagEdits::Clear => {
                apply_tag_action(
                    volume_id.map(VolumeId::as_str),
                    TagVerb::Clear,
                    &ask.paths,
                    &[],
                    &mut written,
                )
                .await
            }
            TagEdits::Named(edits) => {
                edit_tags(volume_id.map(VolumeId::as_str), ask.paths.clone(), edits, &mut written).await
            }
        };
        // What landed stays in the history, even when a later file refused: those files changed.
        let operation_id = written.finish_off_thread(applied.is_ok()).await;
        TagsWritten {
            applied: applied.map(told).map_err(|e| e.to_string()),
            operation_id,
        }
    }
    .boxed()
}

fn told(outcome: TagToggleOutcome) -> TagsApplied {
    TagsApplied {
        updates: outcome.updates,
        skipped: outcome
            .skipped
            .into_iter()
            .map(|skip| TagsLeftAlone {
                path: skip.path,
                why: skip.reason.to_string(),
            })
            .collect(),
    }
}

/// The color the tag `name` has, by Finder's registry.
pub(crate) fn color_of(name: &str) -> Option<u8> {
    crate::file_system::tag_editor::merge_color(name, None)
}

/// The engine's config for a tag rename.
pub(crate) fn rename_config(ask: TagRenameAsk) -> BoxFuture<'static, Result<TagRenameConfig, WriteOperationError>> {
    let request = TagRenameRequest {
        from: ask.from,
        to: ask.to,
        merge_color: ask.merge_color,
        scope: match ask.scope {
            TagRenameWhere::ThisFolder => TagRenameScope::ThisFolder,
            TagRenameWhere::FolderAndInside => TagRenameScope::FolderAndInside,
            TagRenameWhere::Spotlight => TagRenameScope::Spotlight,
        },
        folder: ask.folder,
    };
    crate::file_system::tag_editor::rename_config(ask.volume_id.to_string(), request, RENAME_PROGRESS_INTERVAL_MS)
        .boxed()
}

/// Applies the tag mutation and returns the resulting per-path tag sets so the
/// caller can patch the listing cache, plus the files left alone. `set` preserves
/// colorless (custom-named) tags and any existing colored tag whose color is
/// requested; `toggle` uses Finder's all-have→remove rule per color; `clear`
/// removes every tag.
///
/// `set` and `toggle` both MERGE with what's on disk, so a file whose existing tags
/// can't be read or fully decoded is skipped and reported, never treated as
/// untagged (that would drop its custom tags). `clear` keeps nothing, so a value it
/// can't decode is cleared all the same, but a file it can't READ is skipped too: with no
/// before to journal, the clear couldn't be undone.
///
/// Every file it changes lands in `written`, the record the caller journals for undo. The
/// pane tool and the agent tools' `Tags` seam (`macos.rs`) both write through this.
pub(super) async fn apply_tag_action(
    volume_id: Option<&str>,
    verb: TagVerb,
    paths: &[String],
    colors: &[u8],
    written: &mut TagWrites,
) -> Result<TagToggleOutcome, TagWriteError> {
    match verb {
        TagVerb::Clear => clear_tags(volume_id, paths.to_vec(), written).await,
        TagVerb::Toggle => toggle_colors(volume_id, paths.to_vec(), colors, written).await,
        TagVerb::Set => {
            let (current, skipped) = read_for_merge(volume_id, paths.to_vec()).await;
            let updates = apply_merge(current, |tags| desired_tags_for_set(tags, colors), written).await?;
            Ok(TagToggleOutcome { updates, skipped })
        }
    }
}

/// The desired tag set for `set`: keep every colorless (custom-named) tag, keep an
/// existing colored tag whose color is requested (preserving a custom name), drop
/// colored tags whose color isn't requested, and add the canonical system tag for
/// a requested color the file lacks. Pure, so it's unit-testable.
fn desired_tags_for_set(current: &[TagRef], colors: &[u8]) -> Vec<TagRef> {
    let mut out: Vec<TagRef> = current.iter().filter(|t| t.color == 0).cloned().collect();
    for &color in colors {
        if out.iter().any(|t| t.color == color) {
            continue; // deduped requested colors
        }
        if let Some(existing) = current.iter().find(|t| t.color == color) {
            out.push(existing.clone());
        } else if let Some(name) = system_color_name(color) {
            out.push(TagRef {
                name: name.to_string(),
                color,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str, color: u8) -> TagRef {
        TagRef {
            name: name.to_string(),
            color,
        }
    }

    #[test]
    fn set_keeps_colorless_tags_and_adds_canonical_color() {
        // A custom colorless "Important" tag survives; blue gets its canonical tag.
        let current = vec![tag("Important", 0)];
        let desired = desired_tags_for_set(&current, &[4]);
        assert_eq!(desired, vec![tag("Important", 0), tag("Blue", 4)]);
    }

    #[test]
    fn set_preserves_a_custom_named_tag_of_a_requested_color() {
        // A custom red-colored tag is kept (name preserved) rather than replaced
        // by the canonical "Red".
        let current = vec![tag("Urgent", 6)];
        let desired = desired_tags_for_set(&current, &[6]);
        assert_eq!(desired, vec![tag("Urgent", 6)]);
    }

    #[test]
    fn set_drops_colored_tags_not_requested() {
        let current = vec![tag("Red", 6), tag("Blue", 4)];
        let desired = desired_tags_for_set(&current, &[4]);
        assert_eq!(desired, vec![tag("Blue", 4)]);
    }

    /// #541: `set` merges with the file's existing tags, so one it can't decode is
    /// skipped and named, its bytes untouched.
    #[tokio::test]
    async fn set_and_toggle_skip_a_file_with_undecodable_tags() {
        crate::host_wiring::file_tools::connect();
        use crate::file_system::tags::TAGS_XATTR;
        const DISK: &str = "mcp-tags-test-disk";
        let disk =
            cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
        crate::volume_registry::get_volume_manager()
            .register(&cmdr_fs::testing::test_volume_id(DISK), std::sync::Arc::new(disk));
        let dir = crate::test_support::TestDir::new(&format!("mcp_tags_skip_{}", std::process::id()));
        let bad = dir.join("bad.txt");
        let good = dir.join("good.txt");
        std::fs::write(&bad, b"x").unwrap();
        std::fs::write(&good, b"x").unwrap();
        xattr::set(&bad, TAGS_XATTR, b"garbage").unwrap();
        let paths = vec![bad.to_string_lossy().into_owned(), good.to_string_lossy().into_owned()];

        for action in [TagVerb::Set, TagVerb::Toggle] {
            let mut written = TagWrites::unrecorded();
            let outcome = apply_tag_action(Some(DISK), action, &paths, &[6, 4], &mut written)
                .await
                .unwrap();
            assert_eq!(
                xattr::get(&bad, TAGS_XATTR).unwrap().as_deref(),
                Some(&b"garbage"[..]),
                "{action:?} must leave the undecodable value alone"
            );
            assert_eq!(outcome.skipped.len(), 1, "one skip reported by {action:?}");
            assert_eq!(outcome.skipped[0].path, paths[0]);
            assert_eq!(outcome.updates.len(), 1, "{action:?} still writes the readable file");
        }
    }

    #[test]
    fn set_dedupes_repeated_requested_colors() {
        let desired = desired_tags_for_set(&[], &[6, 6]);
        assert_eq!(desired, vec![tag("Red", 6)]);
    }
}
