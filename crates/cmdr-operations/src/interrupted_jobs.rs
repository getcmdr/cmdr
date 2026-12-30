//! What the last run never finished, for the message at the next start (`DETAILS.md` § "Telling the
//! person what a crash cut off").
//!
//! An operation notes in its journal what its queue row says ([`JobSaid`]), since a crash in the
//! middle of one big file leaves no row of any item to name it by. The operation log hands out what
//! its open had to end (`crates/cmdr-operation-log/src/interrupted.rs`), ❌ nothing here looks for
//! traces on a disk.

use std::collections::{BTreeMap, HashSet};

use cmdr_operation_log::store::OperationRow;
use cmdr_operation_log::types::{ArchiveSubkind, OpKind, OperationId};
use cmdr_operation_log::{InterruptedOperation, JobNote};
use serde::{Deserialize, Serialize};

use super::manager::{OperationDescriptor, OperationItems, OperationSummaryText};
use super::types::WriteOperationType;

/// One job a crash or a force quit cut off, by what its queue row said.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct InterruptedJob {
    pub operation_type: WriteOperationType,
    /// Whether it had begun. One that hadn't still waited in the queue, and changed nothing.
    pub started: bool,
    /// The kind of the operation it was undoing, for a rollback.
    pub reverses: Option<OpKind>,
    /// It was taking files out of the archive `summary` names, one by one.
    pub extracts: bool,
    /// Holds the name of a lone item only. A rollback's are the items it was putting back or
    /// deleting, without a destination.
    pub summary: OperationSummaryText,
}

/// The text of a [`JobNote`]. ❗ Durable: a name here is a fact of every journal. One that doesn't read
/// costs the message its names.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobSaid {
    operation_type: WriteOperationType,
    summary: OperationSummaryText,
    /// A copy that's an extract: its one source reads as a file, and lands file by file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    extracts: bool,
    /// For a rollback. Read for one that never began: its row says it otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reverses: Option<OpKind>,
}

/// What `descriptor`'s operation notes in its journal.
pub(super) fn note_of(descriptor: &OperationDescriptor) -> JobNote {
    note(descriptor, false)
}

/// [`note_of`] for the copy that is an extract. Noted before the operation registers, since the first
/// note counts.
pub(super) fn note_of_extract(descriptor: &OperationDescriptor) -> JobNote {
    note(descriptor, true)
}

fn note(descriptor: &OperationDescriptor, extracts: bool) -> JobNote {
    let mut summary = descriptor.summary.clone();
    if let Some(items) = &mut summary.items
        && items.count != 1
    {
        // The message counts several, so their names needn't be kept twice.
        items.names.clear();
    }
    let said = JobSaid {
        operation_type: descriptor.operation_type,
        summary,
        extracts,
        reverses: descriptor.reverses,
    };
    JobNote {
        run: descriptor.operation_id.clone(),
        text: serde_json::to_string(&said).expect("texts and numbers always serialize"),
    }
}

impl super::Operations {
    /// What the last run never finished, for one message: what had begun, newest first, then what still
    /// waited in the queue, in its order. A synchronize run is one job,
    /// however many operations it logged. Empty when it finished everything, or what it didn't was
    /// stopped by somebody. Once: a second call answers nothing, and so does every later run.
    pub fn take_interrupted_jobs(&self) -> Vec<InterruptedJob> {
        jobs_of(self.operation_log().take_interrupted())
    }
}

fn jobs_of(operations: Vec<InterruptedOperation>) -> Vec<InterruptedJob> {
    let (began, waited): (Vec<_>, Vec<_>) = operations.into_iter().partition(|op| op.operation.is_some());
    // Per job, its newest operation.
    let mut jobs: BTreeMap<OperationId, InterruptedOperation> = BTreeMap::new();
    let age = |op: &InterruptedOperation| op.operation.as_ref().map(|row| (row.started_at, row.op_id.clone()));
    for op in began {
        let run = match (&op.job, &op.operation) {
            (Some(job), _) => job.run.clone(),
            (None, Some(row)) => OperationId::from_wire(row.op_id.as_str()),
            (None, None) => continue,
        };
        if jobs.get(&run).is_none_or(|known| age(known) < age(&op)) {
            jobs.insert(run, op);
        }
    }
    let known: HashSet<OperationId> = jobs.keys().cloned().collect();
    let mut jobs: Vec<_> = jobs.into_values().collect();
    jobs.sort_by_key(|op| std::cmp::Reverse(age(op)));
    // A run whose first part had begun may still be noted as waiting.
    let waited = waited
        .into_iter()
        .filter(|op| op.job.as_ref().is_some_and(|job| !known.contains(&job.run)));
    jobs.into_iter().chain(waited).filter_map(job_of).collect()
}

/// `None` for one with neither a row nor a note that reads: nobody could say what it was.
fn job_of(op: InterruptedOperation) -> Option<InterruptedJob> {
    let started = op.operation.is_some();
    let JobSaid {
        operation_type,
        mut summary,
        extracts,
        reverses,
    } = op
        .job
        .as_ref()
        .and_then(read_note)
        .or_else(|| op.operation.as_ref().map(said_by_row))?;
    let reverses = if started { op.reverses } else { reverses };
    if reverses.is_some() {
        summary.destination = None;
        if let Some(items) = &mut summary.items {
            items.to = None;
        }
    }
    Some(InterruptedJob {
        operation_type,
        started,
        reverses,
        extracts,
        summary,
    })
}

/// What a row says of a job with no note.
fn said_by_row(row: &OperationRow) -> JobSaid {
    JobSaid {
        operation_type: type_of(row.kind, row.archive_subkind),
        summary: OperationSummaryText {
            items: Some(OperationItems {
                count: u32::try_from(row.item_count).unwrap_or(u32::MAX),
                kinds: None,
                names: Vec::new(),
                from: None,
                to: None,
                zip_edit: None,
                extracts: false,
            }),
            ..OperationSummaryText::default()
        },
        extracts: false,
        reverses: None,
    }
}

fn read_note(job: &JobNote) -> Option<JobSaid> {
    serde_json::from_str(&job.text)
        // ❌ Never the error's own text, which can quote a file's name.
        .inspect_err(|e| {
            let (kind, column) = (e.classify(), e.column());
            log::warn!(target: "operation_log", "what a cut-off job was doing doesn't read: {kind:?} at {column}");
        })
        .ok()
}

/// The type of an operation with no note.
fn type_of(kind: OpKind, subkind: Option<ArchiveSubkind>) -> WriteOperationType {
    match kind {
        OpKind::Copy => WriteOperationType::Copy,
        OpKind::Move => WriteOperationType::Move,
        OpKind::Delete => WriteOperationType::Delete,
        OpKind::Trash => WriteOperationType::Trash,
        OpKind::Rename => WriteOperationType::Rename,
        OpKind::CreateFolder => WriteOperationType::CreateFolder,
        OpKind::CreateFile => WriteOperationType::CreateFile,
        OpKind::ArchiveEdit if subkind == Some(ArchiveSubkind::Compress) => WriteOperationType::Compress,
        OpKind::ArchiveEdit => WriteOperationType::ArchiveEdit,
        OpKind::Tag => WriteOperationType::Tag,
        OpKind::Attributes => WriteOperationType::Attributes,
        OpKind::Edit => WriteOperationType::Edit,
    }
}

#[cfg(test)]
#[path = "interrupted_jobs_tests.rs"]
mod tests;
