//! What the backend broadcasts about each top-level source as it's finished with:
//! the engine's per-item [`WriteSourceItemDoneEvent`], and the batch of them the
//! app sends (`write-source-items-done`, #1968). Split out of `events.rs` (the
//! same rule: a broadcast payload and the enums that ride only it), and ❗ every
//! doc comment and `#[serde]` attribute here reaches `bindings.ts` verbatim.

use serde::{Deserialize, Serialize};

use cmdr_operation_log::types::SkipReason;

/// How one top-level source item ENDED.
///
/// `Done` is not "every byte moved": a directory merge that skipped three of a
/// hundred children still lands as `Done`, because the source as a whole was
/// carried out. `Skipped` means the operation deliberately left the item alone
/// and wrote nothing for it; `Failed` means it tried and couldn't.
///
/// ⚠️ **The LAST event a source gets is its verdict**, because a cross-filesystem
/// move speaks twice for one source and staging succeeding says nothing about where
/// the item ended up. A consumer recording a per-source status overwrites rather
/// than accumulating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum SourceItemOutcome {
    Done,
    Skipped,
    Failed,
}

/// Emitted when a top-level source item is FINISHED WITH, whichever way it ended:
/// carried out, deliberately skipped, or failed. So this is the per-path OUTCOME
/// stream, not a restatement of intent, and it costs one event per top-level item
/// rather than one list per operation. An item the operation never reached before a
/// cancel still emits nothing — nothing was decided about it.
///
/// The frontend uses it for gradual deselection during an operation, and
/// `source_removed` additionally drives the search-snapshot purge
/// (`#lib/search/snapshot-purge.ts`). Why the outcome rides on this event rather
/// than a sibling one, and where each non-`Done` verdict comes from: `DETAILS.md`
/// § "Per-source outcomes".
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteSourceItemDoneEvent {
    pub operation_id: String,
    pub source_path: String,
    /// Whether `source_path` is GONE from its original location now.
    ///
    /// ⚠️ Not "is this a move or a delete": a cross-FS move emits once when the
    /// item finishes STAGING (the source is still there, and a Skip in the
    /// rename phase may mean it stays) and again when the source-delete phase
    /// removes it. Anything that acts on a vanished file must read this flag,
    /// not infer removal from the operation type. ⚠️ Nor is it implied by
    /// `outcome`: a source skipped because it vanished under us reports
    /// `Skipped` AND `source_removed: true`.
    pub source_removed: bool,
    /// How the item ended. See [`SourceItemOutcome`].
    pub outcome: SourceItemOutcome,
    /// Why a `Skipped` item was left alone, when the engine knows a typed reason:
    /// a reviewed batch's re-check right before acting (a source that drifted, a
    /// destination that changed), a name the destination can't store, or an item with
    /// no contents to copy. `None` for every other outcome, and for a skip whose
    /// reason isn't recorded (a conflict policy's Skip).
    pub skip_reason: Option<SkipReason>,
}

/// The [`WriteSourceItemDoneEvent`]s one operation emitted in a short window,
/// in order: what reaches the frontend (`write-source-items-done`). The app's
/// sink gathers them (`host_wiring/operations/source_item_batch.rs`), so a 200,000-item
/// move sends a few thousand events instead of 200,000 (#1968). A consumer handles
/// every item of a batch, the way it handled one event per item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteSourceItemsDoneEvent {
    pub operation_id: String,
    /// At least one, in the order the operation finished them.
    pub items: Vec<SourceItemDone>,
}

impl WriteSourceItemsDoneEvent {
    /// A batch holding `event` alone.
    pub fn of_one(event: WriteSourceItemDoneEvent) -> Self {
        let (operation_id, item) = event.into_batch_item();
        Self {
            operation_id,
            items: vec![item],
        }
    }
}

/// One top-level source item a [`WriteSourceItemsDoneEvent`] reports: a
/// [`WriteSourceItemDoneEvent`] without the operation id the batch carries once.
/// Each field means exactly what it means there; read `source_removed`'s warnings
/// on [`WriteSourceItemDoneEvent::source_removed`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct SourceItemDone {
    pub source_path: String,
    /// Whether `source_path` is GONE from its original location now. Not "is
    /// this a move or a delete" (a cross-FS move's staging pass reports `false`),
    /// and not implied by `outcome` (a source skipped because it vanished reports
    /// `skipped` AND `true`): anything acting on a vanished file reads this flag.
    pub source_removed: bool,
    pub outcome: SourceItemOutcome,
    /// Why a `skipped` item was left alone, when the engine knows a typed reason.
    pub skip_reason: Option<SkipReason>,
}

impl WriteSourceItemDoneEvent {
    /// The operation id, and the rest of the event as a [`WriteSourceItemsDoneEvent`]
    /// item.
    pub fn into_batch_item(self) -> (String, SourceItemDone) {
        let Self {
            operation_id,
            source_path,
            source_removed,
            outcome,
            skip_reason,
        } = self;
        (
            operation_id,
            SourceItemDone {
                source_path,
                source_removed,
                outcome,
                skip_reason,
            },
        )
    }
}
