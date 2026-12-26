//! Breadcrumb ring buffer for error report triage.
//!
//! Records a rolling window of recent FE/BE events so triagers can see what led up
//! to an error. Sentry-style, but kept tiny: bounded queue, fire-and-forget recording,
//! shipped as part of the error report bundle's manifest.
//!
//! ## Why not just use logs?
//!
//! Logs are noisy and unstructured. Breadcrumbs are a closed set of curated events.
//! The `Command` event is the "what did the user just do" signal:
//! `handleCommandExecute` pushes one on every dispatch, and the most recent such
//! entry is what triagers read first.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::ignore_poison::IgnorePoison;

/// Maximum number of breadcrumbs retained. Once exceeded, the oldest is dropped.
/// Sized so the bundle stays small (each entry is ~100-300 bytes serialized) but
/// covers a meaningful window of activity (typically a few minutes of normal use).
pub const MAX_BREADCRUMBS: usize = 50;

/// Cap on the only retained string payload. Command ids are compile-time labels in
/// the frontend command registry, not user-authored text.
pub const MAX_COMMAND_ID_CHARS: usize = 128;

/// The frontend registry is authoritative. `build.rs` compiles its tuple into
/// this slice so this privacy boundary cannot drift onto a hand-maintained copy.
const COMMAND_IDS: &[&str] = include!(concat!(env!("OUT_DIR"), "/command_ids.rs"));

/// Diagnostic-safe event facts accepted by the breadcrumb buffer.
///
/// `deny_unknown_fields` is the fail-closed IPC boundary: adding a JSON key or sending
/// the former free-form `kind` / `message` / `ctx` shape rejects the whole event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BreadcrumbEvent {
    Command {
        command_id: String,
    },
    /// The compose dialog opened. `from` says which surface offered it, so a triager
    /// knows whether the person reported a copy that stopped, a folder that wouldn't
    /// list, or something slow, without reading the note.
    ErrorReportDialogOpened {
        has_initial_note: bool,
        from: ErrorReportEntry,
    },
    ErrorReportAmendDialogOpened,
    /// A slowness notice was on screen: the new-folder / new-file dialog's "still
    /// creating", or a transfer's stall notice. Recorded when the notice appears AND when
    /// the person reports from it, so a bundle shows the slowness even when the report
    /// comes later through the Help menu.
    OperationSlow {
        operation: SlowOperation,
        /// Whole seconds the operation had made no visible progress for.
        still_for_secs: u32,
        /// Which side a stalled transfer waits on; `None` for a create, which has one side.
        waiting_on: Option<SlowWaitingOn>,
    },
    ErrorReportDialogClosed,
    FeedbackDialogOpened,
    FeedbackDialogClosed,
}

/// The surface a compose-mode error report was opened from. One variant per KIND of
/// surface, not per component: the toast frame, the transfer error dialog, a failed queue
/// row, and so on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ErrorReportEntry {
    /// Help > Send error report…, or the same command from the palette.
    HelpMenu,
    /// An error toast whose text is the whole story.
    ErrorToast,
    /// An update that didn't download or install (Settings or the update-check toast).
    UpdateFailure,
    /// The copy / move / delete error dialog.
    TransferError,
    /// A backgrounded operation that stopped: its toast, or its row in the queue window.
    QueueFailure,
    /// The pane's "couldn't list this folder" screen.
    ListingFailure,
    /// A new folder or file the volume refused while its dialog was open.
    CreateRefusal,
    /// A direct SMB connection that didn't come about.
    ConnectionFailure,
    /// A "taking long?" link on a slowness notice.
    SlowOperation,
    /// The screen a window shows when its page threw while rendering.
    PageCrash,
}

/// Which operation a slowness breadcrumb is about. Mirrors the frontend's
/// `WriteOperationType` wire values; kept here rather than imported so the privacy
/// boundary owns its own closed vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SlowOperation {
    Copy,
    Move,
    Delete,
    Trash,
    Rename,
    CreateFolder,
    CreateFile,
    ArchiveEdit,
    Compress,
    Tag,
    /// A Synchronize folders run.
    Sync,
    /// A change of attributes (mode, flags, DOS).
    Attributes,
}

/// Which side a stalled transfer is waiting on, from the backend's own classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SlowWaitingOn {
    Destination,
    Source,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Breadcrumb {
    /// ISO-8601 UTC timestamp.
    pub at: String,
    pub event: BreadcrumbEvent,
}

static BUFFER: Mutex<VecDeque<Breadcrumb>> = Mutex::new(VecDeque::new());

/// The last slowness breadcrumb kept, and when, for [`is_echo`].
static LAST_SLOW: Mutex<Option<(BreadcrumbEvent, Instant)>> = Mutex::new(None);

/// How close behind the last one a slowness breadcrumb must come to be its echo.
const SLOW_ECHO_WINDOW: Duration = Duration::from_secs(2);

/// Is `event` the same slowness `last` already recorded, from another surface?
///
/// A stall shows on every surface that follows the operation (the progress
/// dialog and its row in the queue window, each in its own webview), and each
/// records its notice as it appears, so one stall landed as two breadcrumbs a
/// millisecond apart (ERR-Z3MBR). The two read the backend's stillness a moment
/// apart, so their seconds may differ by one.
fn is_echo(event: &BreadcrumbEvent, last: &BreadcrumbEvent, since_last: Duration) -> bool {
    match (event, last) {
        (
            BreadcrumbEvent::OperationSlow {
                operation,
                still_for_secs,
                waiting_on,
            },
            BreadcrumbEvent::OperationSlow {
                operation: last_operation,
                still_for_secs: last_still_for_secs,
                waiting_on: last_waiting_on,
            },
        ) => {
            since_last < SLOW_ECHO_WINDOW
                && operation == last_operation
                && waiting_on == last_waiting_on
                && still_for_secs.abs_diff(*last_still_for_secs) <= 1
        }
        _ => false,
    }
}

/// Whether a slowness breadcrumb is an echo to drop; notes it as the last one
/// kept when it isn't. Any other event is never an echo.
fn drop_as_echo(event: &BreadcrumbEvent) -> bool {
    if !matches!(event, BreadcrumbEvent::OperationSlow { .. }) {
        return false;
    }
    let now = Instant::now();
    let mut last = LAST_SLOW.lock_ignore_poison();
    if let Some((last_event, at)) = last.as_ref()
        && is_echo(event, last_event, now.duration_since(*at))
    {
        return true;
    }
    *last = Some((event.clone(), now));
    false
}

fn is_authoritative_command_id(command_id: &str) -> bool {
    command_id.chars().count() <= MAX_COMMAND_ID_CHARS && COMMAND_IDS.contains(&command_id)
}

/// Append a breadcrumb. Drops the oldest entry if the buffer is full.
///
/// Silent on overflow / lock poisoning. Breadcrumbs are best-effort instrumentation,
/// not a feature we'd ever surface a failure for.
pub fn record(event: BreadcrumbEvent) {
    match &event {
        BreadcrumbEvent::Command { command_id } if !is_authoritative_command_id(command_id) => {
            return;
        }
        _ => {}
    }
    if drop_as_echo(&event) {
        return;
    }
    let crumb = Breadcrumb {
        at: cmdr_fs::timestamps::now_rfc3339(),
        event,
    };
    let Ok(mut guard) = BUFFER.lock() else {
        return;
    };
    if guard.len() >= MAX_BREADCRUMBS {
        guard.pop_front();
    }
    guard.push_back(crumb);
}

/// Snapshot of the current ring buffer, oldest first. Used at bundle-build time.
pub fn snapshot() -> Vec<Breadcrumb> {
    let Ok(guard) = BUFFER.lock() else {
        return Vec::new();
    };
    guard.iter().cloned().collect()
}

#[cfg(test)]
pub fn reset_for_test() {
    if let Ok(mut g) = BUFFER.lock() {
        g.clear();
    }
    *LAST_SLOW.lock_ignore_poison() = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Serializes tests in this module so they don't race on the global BUFFER
    // when nextest runs them in parallel.
    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn records_only_typed_command_and_boolean_facts() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        record(BreadcrumbEvent::Command {
            command_id: "pane.switch".to_string(),
        });
        record(BreadcrumbEvent::ErrorReportDialogOpened {
            has_initial_note: true,
            from: ErrorReportEntry::QueueFailure,
        });
        record(BreadcrumbEvent::OperationSlow {
            operation: SlowOperation::CreateFolder,
            still_for_secs: 4,
            waiting_on: None,
        });

        let snap = snapshot();
        let serialized = serde_json::to_value(&snap).expect("typed breadcrumbs serialize");

        assert_eq!(
            serialized[0]["event"],
            serde_json::json!({ "type": "command", "commandId": "pane.switch" })
        );
        assert_eq!(
            serialized[1]["event"],
            serde_json::json!({ "type": "errorReportDialogOpened", "hasInitialNote": true, "from": "queueFailure" })
        );
        assert_eq!(
            serialized[2]["event"],
            serde_json::json!({
                "type": "operationSlow",
                "operation": "create_folder",
                "stillForSecs": 4,
                "waitingOn": null
            })
        );
        assert!(serialized[0]["at"].as_str().is_some());
        assert!(serialized[1]["at"].as_str().is_some());
    }

    fn slow(still_for_secs: u32, waiting_on: Option<SlowWaitingOn>) -> BreadcrumbEvent {
        BreadcrumbEvent::OperationSlow {
            operation: SlowOperation::Move,
            still_for_secs,
            waiting_on,
        }
    }

    /// ERR-Z3MBR: the progress dialog and the queue window each recorded the
    /// same stall as it appeared, so every one landed twice.
    #[test]
    fn one_stall_shown_on_two_surfaces_records_one_breadcrumb() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        record(slow(12, Some(SlowWaitingOn::Destination)));
        record(slow(12, Some(SlowWaitingOn::Destination)));
        assert_eq!(snapshot().len(), 1);
    }

    #[test]
    fn only_the_same_slowness_close_behind_is_an_echo() {
        let destination = slow(12, Some(SlowWaitingOn::Destination));
        let moment = Duration::from_millis(1);
        assert!(is_echo(
            &slow(13, Some(SlowWaitingOn::Destination)),
            &destination,
            moment
        ));
        assert!(!is_echo(&destination, &destination, SLOW_ECHO_WINDOW));
        assert!(!is_echo(
            &slow(14, Some(SlowWaitingOn::Destination)),
            &destination,
            moment
        ));
        assert!(!is_echo(&slow(12, Some(SlowWaitingOn::Unknown)), &destination, moment));
        let copy = BreadcrumbEvent::OperationSlow {
            operation: SlowOperation::Copy,
            still_for_secs: 12,
            waiting_on: Some(SlowWaitingOn::Destination),
        };
        assert!(!is_echo(&copy, &destination, moment));
        assert!(!is_echo(
            &BreadcrumbEvent::ErrorReportDialogClosed,
            &destination,
            moment
        ));
    }

    #[test]
    fn rejects_unknown_fields_and_nested_values_instead_of_serializing_them() {
        let sentinels = [
            serde_json::json!({
                "type": "command",
                "commandId": "pane.switch",
                "PRIVATE_KEY_SENTINEL": { "nested": ["PRIVATE_VALUE_SENTINEL"] }
            }),
            serde_json::json!({
                "type": "errorReportDialogOpened",
                "hasInitialNote": true,
                "from": "helpMenu",
                "PRIVATE_KEY_SENTINEL": "PRIVATE_VALUE_SENTINEL"
            }),
            serde_json::json!({
                "type": "operationSlow",
                "operation": "copy",
                "stillForSecs": 12,
                "waitingOn": "destination",
                "path": "PRIVATE_VALUE_SENTINEL"
            }),
            serde_json::json!({
                "type": "errorReportDialogOpened",
                "hasInitialNote": false,
                "from": "PRIVATE_VALUE_SENTINEL"
            }),
            serde_json::json!({
                "kind": "command",
                "message": "PRIVATE_MESSAGE_SENTINEL",
                "ctx": { "PRIVATE_KEY_SENTINEL": { "nested": "PRIVATE_VALUE_SENTINEL" } }
            }),
        ];

        for sentinel in sentinels {
            assert!(
                serde_json::from_value::<BreadcrumbEvent>(sentinel).is_err(),
                "open or unknown breadcrumb shapes must fail closed"
            );
        }
    }

    #[test]
    fn ring_buffer_drops_oldest_when_full() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        for command_id in COMMAND_IDS.iter().take(MAX_BREADCRUMBS + 5) {
            record(BreadcrumbEvent::Command {
                command_id: (*command_id).to_string(),
            });
        }
        let snap = snapshot();
        assert_eq!(snap.len(), MAX_BREADCRUMBS);
        assert_eq!(
            snap[0].event,
            BreadcrumbEvent::Command {
                command_id: COMMAND_IDS[5].to_string()
            }
        );
        assert_eq!(
            snap.last().expect("snapshot is non-empty").event,
            BreadcrumbEvent::Command {
                command_id: COMMAND_IDS[MAX_BREADCRUMBS + 4].to_string()
            }
        );
    }

    #[test]
    fn rejects_empty_oversized_and_unknown_command_ids() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        record(BreadcrumbEvent::Command {
            command_id: String::new(),
        });
        record(BreadcrumbEvent::Command {
            command_id: "c".repeat(MAX_COMMAND_ID_CHARS + 1),
        });
        record(BreadcrumbEvent::Command {
            command_id: "pane.privateNote".to_string(),
        });
        assert!(snapshot().is_empty());
    }

    #[test]
    fn rust_validator_tracks_every_frontend_command_id_and_rejects_near_misses() {
        let authored: Vec<&str> = include_str!("../../../src/lib/commands/command-ids.ts")
            .split_once("export const COMMAND_IDS = [")
            .and_then(|(_, after_start)| after_start.split_once("] as const").map(|(body, _)| body))
            .expect("the frontend command-id tuple keeps its documented shape")
            .lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix("',"))
            })
            .collect();

        assert_eq!(
            COMMAND_IDS, authored,
            "the generated Rust vocabulary must match COMMAND_IDS in order"
        );
        for id in authored {
            assert!(
                is_authoritative_command_id(id),
                "Rust must accept frontend command id `{id}`"
            );
            let near_miss = format!("{id}.private");
            assert!(
                !is_authoritative_command_id(&near_miss),
                "Rust must reject a near miss of `{id}`"
            );
        }
        assert!(!is_authoritative_command_id("pane.switcH"));
        assert!(!is_authoritative_command_id("pane.switch "));
    }

    #[test]
    fn direct_ipc_command_records_a_registry_id_but_drops_a_short_private_string() {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset_for_test();
        for command_id in ["pane.switch", "private medical note"] {
            let event = serde_json::from_value(serde_json::json!({
                "type": "command",
                "commandId": command_id
            }))
            .expect("the closed enum still deserializes the command variant at the IPC edge");

            crate::commands::error_reporter::record_breadcrumb(event);
        }

        let recorded: Vec<BreadcrumbEvent> = snapshot().into_iter().map(|breadcrumb| breadcrumb.event).collect();
        assert_eq!(
            recorded,
            [BreadcrumbEvent::Command {
                command_id: "pane.switch".to_string()
            }],
            "unregistered text must never enter the breadcrumb buffer"
        );
    }
}
