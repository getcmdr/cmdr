//! One chunk of metadata writes, recorded before it happens: the rows go to the history first, the
//! writer writes, and [`IntendedRows::settle`] says what became of each (`DETAILS.md` § "A metadata
//! write is recorded before it happens").

use std::sync::Arc;

use super::OperationJournal;
use crate::types::OperationId;
use crate::writer::JournalItem;

/// The rows of one chunk, on their way from "about to be written" to what happened.
///
/// Dropping it unsettled leaves its rows pending, which is what a crash leaves too: nobody can say
/// what became of their items, so the undo looks.
#[must_use = "its rows stay pending until it's settled"]
pub struct IntendedRows {
    op_id: OperationId,
    /// `None` for an operation that isn't journaled.
    journal: Option<Arc<dyn OperationJournal>>,
    /// The first row's `seq`, when they're committed. Without it each write that lands is recorded
    /// after it, as any other row is.
    first_seq: Option<i64>,
    /// By row, whether its write was reported, landed or in doubt.
    reported: Vec<bool>,
    written: Vec<JournalItem>,
}

impl IntendedRows {
    /// Commit `rows`, in the order their items are about to be written.
    pub(crate) fn commit(
        op_id: &OperationId,
        journal: Option<&Arc<dyn OperationJournal>>,
        rows: Vec<JournalItem>,
    ) -> Self {
        let reported = vec![false; rows.len()];
        let first_seq = match journal {
            Some(journal) if !rows.is_empty() => journal.intend_items(op_id, rows),
            _ => None,
        };
        Self {
            op_id: op_id.clone(),
            journal: journal.cloned(),
            first_seq,
            reported,
            written: Vec::new(),
        }
    }

    /// The write of row `at` landed, and `row` is what it left, which may not be what was intended.
    pub fn wrote(&mut self, at: usize, mut row: JournalItem) {
        self.reported[at] = true;
        match (self.first_seq, &self.journal) {
            (Some(first), _) => {
                row.seq = first + at as i64;
                self.written.push(row);
            }
            (None, Some(journal)) => journal.record_items(&self.op_id, vec![row]),
            (None, None) => {}
        }
    }

    /// Nobody can say whether the write of row `at` landed: the volume left in the middle of it. The
    /// row stays pending.
    pub fn in_doubt(&mut self, at: usize) {
        self.reported[at] = true;
    }

    /// Every write of the chunk is over: the ones reported landed, and the others never happened.
    pub fn settle(self) {
        let (Some(first), Some(journal)) = (self.first_seq, &self.journal) else {
            return;
        };
        let never_written = (first..)
            .zip(&self.reported)
            .filter(|(_, reported)| !**reported)
            .map(|(seq, _)| seq)
            .collect();
        journal.settle_items(&self.op_id, self.written, never_written);
    }
}
