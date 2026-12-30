//! PII-free analytics for completed write operations.
//!
//! Two families, because the ops arrive by two different roads:
//!
//! - **Progressed ops** (copy / move / delete / archive edit) settle through
//!   `TauriEventSink::emit_complete` (via `terminal_effects::complete`) with a
//!   `WriteCompleteEvent`, and [`emit_completion_analytics`] reads it.
//! - **Instant metadata ops** (rename / new folder / new file) never produce a
//!   `WriteCompleteEvent` at all — the engine's `manager::run_instant` returns
//!   their `Result` inline — so their driver's single exit reports an
//!   `InstantMutationFact` through `EngineEvents`, and `events.rs` captures it.
//!
//! Every emitted property is categorical (op kind, a coarse count bucket, a bool);
//! no names or paths ever cross.

use crate::analytics::item_count_bucket;
use cmdr_operations::{WriteCompleteEvent, WriteOperationType};
use serde_json::{Value, json};

/// Emits the PII-free analytics event for a completed write operation. Copy/Move → `file_transfer_completed`
/// (with `op`, an item-count bucket, and a `had_conflicts` bool); Delete/Trash → `delete_used` (with
/// a `trashed` bool and a count bucket). Every prop is categorical; no names or paths cross. The
/// `had_conflicts` proxy is `files_skipped > 0` (skips happen only via conflict resolution, see
/// `WriteCompleteEvent::files_skipped`).
pub(super) fn emit_completion_analytics(event: &WriteCompleteEvent) {
    let bucket = item_count_bucket(event.files_processed);
    // Each event name stays a LITERAL in its arm: the `analytics-event-catalog`
    // check reads emitters by matching `capture("…")`.
    match completion_category(event.operation_type) {
        Some(CompletionCategory::FileTransfer) => {
            crate::analytics::events::capture("file_transfer_completed", transfer_props(event));
        }
        Some(CompletionCategory::Delete) => {
            let trashed = event.operation_type == WriteOperationType::Trash;
            // What went: an item left out is among the processed ones.
            let bucket = item_count_bucket(event.files_processed.saturating_sub(event.files_skipped));
            crate::analytics::events::capture("delete_used", json!({ "trashed": trashed, "item_count": bucket }));
        }
        Some(CompletionCategory::ArchiveEdit) => {
            crate::analytics::events::capture("archive_edit_completed", json!({ "item_count": bucket }));
        }
        Some(CompletionCategory::Attributes) => {
            // Which kinds of skip happened, never how many or where: a categorical list.
            let skip_reasons: Vec<&str> = event
                .attribute_skips
                .iter()
                .flat_map(|s| {
                    [
                        ("not_owner", s.not_owner),
                        ("no_access", s.no_access),
                        ("locked", s.locked),
                        ("read_only_volume", s.read_only_volume),
                        ("link", s.link),
                        ("other_drive", s.other_drive),
                        ("unreadable", s.unreadable),
                        ("vanished", s.vanished),
                        ("not_fully_applied", s.not_fully_applied),
                        ("unavailable", s.unavailable),
                        ("other", s.other),
                    ]
                })
                .filter(|(_, count)| *count > 0)
                .map(|(reason, _)| reason)
                .collect();
            crate::analytics::events::capture(
                "attributes_changed",
                json!({ "item_count": bucket, "skip_reasons": skip_reasons }),
            );
        }
        None => {}
    }
}

/// What `file_transfer_completed` says. One that left files behind says so too, with a count bucket, and
/// those files, which `files_skipped` counts as well, are no conflicts.
fn transfer_props(event: &WriteCompleteEvent) -> Value {
    let op = if event.operation_type == WriteOperationType::Copy {
        "copy"
    } else {
        "move"
    };
    let left = event.not_transferred.as_ref();
    let skipped = event.files_skipped.saturating_sub(left.map_or(0, |list| list.files));
    let mut props = json!({
        "op": op,
        "item_count": item_count_bucket(event.files_processed),
        "had_conflicts": skipped > 0,
    });
    if let Some(list) = left {
        props["outcome"] = json!("partly_done");
        props["not_transferred"] = json!(item_count_bucket(list.files));
    }
    props
}

/// Which completion event a progressed op's `write-complete` counts under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionCategory {
    /// `file_transfer_completed`.
    FileTransfer,
    /// `delete_used`.
    Delete,
    /// `archive_edit_completed`.
    ArchiveEdit,
    /// `attributes_changed`.
    Attributes,
}

/// The completion category for `operation_type`, `None` for an instant op.
pub(super) fn completion_category(operation_type: WriteOperationType) -> Option<CompletionCategory> {
    match operation_type {
        // A synchronize run moves files between two folders, as a transfer does.
        WriteOperationType::Copy | WriteOperationType::Move | WriteOperationType::Sync => {
            Some(CompletionCategory::FileTransfer)
        }
        WriteOperationType::Delete | WriteOperationType::Trash => Some(CompletionCategory::Delete),
        WriteOperationType::ArchiveEdit | WriteOperationType::Compress => Some(CompletionCategory::ArchiveEdit),
        // Instant metadata ops (`manager::run_instant`) never reach this function:
        // they return their `Result` inline and produce no `WriteCompleteEvent`.
        // Their drivers report an `InstantMutationFact` instead (`create.rs`,
        // `rename.rs`), so these arms stay explicit — a catch-all `_`
        // would let a future progressed op type silently skip analytics instead of
        // failing to compile here.
        WriteOperationType::Rename | WriteOperationType::CreateFolder | WriteOperationType::CreateFile => None,
        // Only a tag write's reversal runs managed; the write reports its own facts.
        WriteOperationType::Tag => None,
        WriteOperationType::Attributes => Some(CompletionCategory::Attributes),
        // A save of an edited file answers its caller and emits no completion.
        WriteOperationType::Edit => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_that_left_files_behind_says_so_in_counts_alone() {
        let mut event = super::super::terminal_effects_tests::complete_event("op", WriteOperationType::Move);
        (event.files_processed, event.files_skipped) = (700, 4);
        assert_eq!(
            transfer_props(&event),
            json!({ "op": "move", "item_count": "101-1000", "had_conflicts": true })
        );

        event.not_transferred = super::super::terminal_effects_tests::left_behind(4);
        assert_eq!(
            transfer_props(&event),
            json!({
                "op": "move",
                "item_count": "101-1000",
                "had_conflicts": false,
                "outcome": "partly_done",
                "not_transferred": "2-10",
            }),
            "what couldn't go is no conflict, and nothing names a file"
        );

        event.files_skipped = 5;
        assert_eq!(transfer_props(&event)["had_conflicts"], json!(true));
    }
}
