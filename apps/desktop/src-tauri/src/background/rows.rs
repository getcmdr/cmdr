//! What the menu bar item's transfer rows say, decided over plain data. Pure: the engine's
//! snapshots and progress ticks in, rows out, no AppKit and no clock. `tray.rs` draws them.
//!
//! The labels are raw `menu.tray.*` catalog keys through `menu_t`, which has no plural engine
//! (`intl/native_strings.rs`), so a row names where its work goes rather than how many items it
//! carries: `Copying to Backups · 42%`.

use cmdr_operations::{LifecycleStatus, OperationSnapshot, WriteOperationType, WriteProgressEvent};

/// How many transfers the menu names before `{count} more…`.
pub(crate) const MAX_TRANSFER_ROWS: usize = 3;

/// One live transfer, as far as its row cares.
#[derive(Debug, Clone, PartialEq)]
struct Transfer {
    id: String,
    operation_type: WriteOperationType,
    status: LifecycleStatus,
    destination: Option<String>,
    /// Done share, 0–1, once the operation has measured any (`shell_progress`'s rule).
    fraction: Option<f64>,
}

/// The queue's live transfers in registration order, fed like `shell_progress`.
#[derive(Debug, Default)]
pub(crate) struct Transfers {
    live: Vec<Transfer>,
}

/// Rename and create are over before anyone could read a row about them; the status corner and
/// the Dock bar leave them out for the same reason.
fn is_instant(operation_type: WriteOperationType) -> bool {
    matches!(
        operation_type,
        WriteOperationType::Rename | WriteOperationType::CreateFolder | WriteOperationType::CreateFile
    )
}

fn is_live(status: LifecycleStatus) -> bool {
    matches!(
        status,
        LifecycleStatus::Queued | LifecycleStatus::Running | LifecycleStatus::Paused
    )
}

impl Transfers {
    /// A new `operations-changed` snapshot: the live rows, each keeping the progress it had.
    pub(crate) fn note_operations(&mut self, operations: &[OperationSnapshot]) {
        let previous = std::mem::take(&mut self.live);
        self.live = operations
            .iter()
            .filter(|row| !is_instant(row.operation_type) && is_live(row.status))
            .map(|row| Transfer {
                id: row.operation_id.clone(),
                operation_type: row.operation_type,
                status: row.status,
                destination: row.destination.clone(),
                fraction: previous
                    .iter()
                    .find(|known| known.id == row.operation_id)
                    .and_then(|known| known.fraction),
            })
            .collect();
    }

    /// A progress tick. One for an operation the snapshot hasn't listed is dropped, so a late
    /// tick can't bring a gone operation back.
    pub(crate) fn note_progress(&mut self, event: &WriteProgressEvent) {
        if let Some(transfer) = self.live.iter_mut().find(|t| t.id == event.operation_id)
            && let Some(fraction) = crate::shell_progress::measured_fraction(event)
        {
            transfer.fraction = Some(fraction);
        }
    }

    /// The rows the menu draws.
    pub(crate) fn rows(&self) -> TransferRows {
        let shown = self.live.iter().take(MAX_TRANSFER_ROWS).map(row_of).collect();
        TransferRows {
            shown,
            more: self.live.len().saturating_sub(MAX_TRANSFER_ROWS),
        }
    }
}

/// The transfer rows: up to [`MAX_TRANSFER_ROWS`], then how many more.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TransferRows {
    pub(crate) shown: Vec<TransferRow>,
    pub(crate) more: usize,
}

/// One transfer's row, structured so a test asserts the decision, not one language's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransferRow {
    /// The `menu.tray.transfer.*` key naming the work.
    pub(crate) label_key: &'static str,
    /// Where it goes, as the destination folder's own name. `None` for work that goes nowhere
    /// (a delete), and the key then has no `{destination}`.
    pub(crate) destination: Option<String>,
    pub(crate) detail: Detail,
}

/// What follows the label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Detail {
    /// `· 42%`. Capped at 99 while the work is listed, the Dock bar's rule.
    Percent(u8),
    /// `· Paused`.
    Paused,
    /// `· Waiting`: queued behind other work.
    Waiting,
    /// Nothing yet: still counting what to do.
    Counting,
}

fn row_of(transfer: &Transfer) -> TransferRow {
    let destination = transfer.destination.as_deref().map(folder_name);
    let (to_key, plain_key) = label_keys(transfer.operation_type);
    let (label_key, destination) = match (to_key, destination) {
        (Some(key), Some(name)) => (key, Some(name)),
        _ => (plain_key, None),
    };
    let detail = match (transfer.status, transfer.fraction) {
        (LifecycleStatus::Paused, _) => Detail::Paused,
        (LifecycleStatus::Queued, _) => Detail::Waiting,
        (_, Some(fraction)) => Detail::Percent(percent(fraction)),
        (_, None) => Detail::Counting,
    };
    TransferRow {
        label_key,
        destination,
        detail,
    }
}

fn percent(fraction: f64) -> u8 {
    // Clamped to 0–99 first, so the cast can't truncate.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0–99 above"
    )]
    let whole = (fraction * 100.0).floor().clamp(0.0, 99.0) as u8;
    whole
}

/// The key naming where the work goes (with `{destination}`), if the kind goes anywhere, and
/// the plain key. Exhaustive, so a new operation type has to say what its row reads.
fn label_keys(operation_type: WriteOperationType) -> (Option<&'static str>, &'static str) {
    match operation_type {
        WriteOperationType::Copy => (Some("menu.tray.transfer.copyTo"), "menu.tray.transfer.copy"),
        WriteOperationType::Move => (Some("menu.tray.transfer.moveTo"), "menu.tray.transfer.move"),
        WriteOperationType::Compress => (Some("menu.tray.transfer.compressTo"), "menu.tray.transfer.compress"),
        WriteOperationType::Delete => (None, "menu.tray.transfer.delete"),
        WriteOperationType::Trash => (None, "menu.tray.transfer.trash"),
        WriteOperationType::ArchiveEdit => (None, "menu.tray.transfer.archiveEdit"),
        WriteOperationType::Tag => (None, "menu.tray.transfer.tag"),
        WriteOperationType::Sync => (None, "menu.tray.transfer.sync"),
        WriteOperationType::Attributes => (None, "menu.tray.transfer.attributes"),
        // Filtered out before a row is made; named so the match stays exhaustive.
        WriteOperationType::Rename | WriteOperationType::CreateFolder | WriteOperationType::CreateFile => {
            (None, "menu.tray.transfer.copy")
        }
    }
}

/// A destination's own name: the last part of its path or URL (`/Volumes/Backups` →
/// `Backups`, `smb://nas/share/photos` → `photos`). Judged by shape alone, never a syscall.
fn folder_name(destination: &str) -> String {
    let trimmed = destination.trim_end_matches(['/', '\\']);
    match trimmed.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => destination.to_string(),
    }
}

/// Looks a raw catalog key up with its `{token}` values: `menu_t_with` in the app, a stub in
/// tests.
pub(crate) type Translate<'a> = &'a dyn Fn(&str, &[(&str, &str)]) -> String;

/// A row's text, in the user's language.
pub(crate) fn transfer_label(row: &TransferRow, t_with: Translate<'_>) -> String {
    let label = match &row.destination {
        Some(name) => t_with(row.label_key, &[("destination", name)]),
        None => t_with(row.label_key, &[]),
    };
    match row.detail {
        Detail::Percent(percent) => t_with(
            "menu.tray.transferProgress",
            &[("label", &label), ("percent", &percent.to_string())],
        ),
        Detail::Paused => t_with("menu.tray.transferPaused", &[("label", &label)]),
        Detail::Waiting => t_with("menu.tray.transferWaiting", &[("label", &label)]),
        Detail::Counting => label,
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
