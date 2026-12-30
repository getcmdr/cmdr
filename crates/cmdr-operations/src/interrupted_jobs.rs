//! What the last run never finished, for the message at the next start (`DETAILS.md` § "Telling the
//! person what a crash cut off").
//!
//! An operation notes in its journal what its queue row says ([`JobSaid`]), since a crash in the
//! middle of one big file leaves no row of any item to name it by. The operation log hands out what
//! its open had to end (`crates/cmdr-operation-log/src/interrupted.rs`), ❌ nothing here looks for
//! traces on a disk.

use std::collections::BTreeMap;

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
    };
    JobNote {
        run: descriptor.operation_id.clone(),
        text: serde_json::to_string(&said).expect("texts and numbers always serialize"),
    }
}

impl super::Operations {
    /// What the last run never finished, newest first, for one message. A synchronize run is one job,
    /// however many operations it logged. Empty when it finished everything, or what it didn't was
    /// stopped by somebody. Once: a second call answers nothing, and so does every later run.
    pub fn take_interrupted_jobs(&self) -> Vec<InterruptedJob> {
        jobs_of(self.operation_log().take_interrupted())
    }
}

fn jobs_of(operations: Vec<InterruptedOperation>) -> Vec<InterruptedJob> {
    // Per job, its newest operation.
    let mut jobs: BTreeMap<OperationId, InterruptedOperation> = BTreeMap::new();
    let age = |op: &InterruptedOperation| (op.operation.started_at, op.operation.op_id.clone());
    for op in operations {
        let run = match &op.job {
            Some(job) => job.run.clone(),
            None => OperationId::from_wire(op.operation.op_id.as_str()),
        };
        if jobs.get(&run).is_none_or(|known| age(known) < age(&op)) {
            jobs.insert(run, op);
        }
    }
    let mut jobs: Vec<_> = jobs.into_values().collect();
    jobs.sort_by_key(|op| std::cmp::Reverse(age(op)));
    jobs.into_iter().map(job_of).collect()
}

fn job_of(op: InterruptedOperation) -> InterruptedJob {
    let row = &op.operation;
    let JobSaid {
        operation_type,
        mut summary,
        extracts,
    } = op.job.as_ref().and_then(read_note).unwrap_or_else(|| JobSaid {
        operation_type: type_of(row.kind, row.archive_subkind),
        summary: OperationSummaryText {
            items: Some(OperationItems {
                count: u32::try_from(row.item_count).unwrap_or(u32::MAX),
                kinds: None,
                names: Vec::new(),
                from: None,
                to: None,
                zip_edit: None,
            }),
            ..OperationSummaryText::default()
        },
        extracts: false,
    });
    if op.reverses.is_some() {
        summary.destination = None;
        if let Some(items) = &mut summary.items {
            items.to = None;
        }
    }
    InterruptedJob {
        operation_type,
        reverses: op.reverses,
        extracts,
        summary,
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
