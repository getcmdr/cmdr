//! Each kind of work a run does, journaled as the operation it is.
//!
//! **Decision: a run journals no row of its own; its parts do, one ordinary
//! operation per kind of work.** The rollback planner picks each row's inverse
//! from its operation's KIND (`cmdr-operation-log`'s `action_table.rs`), so a
//! single `Sync` row holding copies beside trashes would need a per-row kind and
//! a planner that reads it. Journaling each part as a plain `Copy`, `Delete`,
//! `Trash`, or `Move` keeps today's eligibility rules exactly: new copies and
//! trashes are undoable, a permanent delete isn't, and an overwrite makes its
//! own part un-undoable without taking the run's new copies with it (overwriting
//! copies are a part of their own). The run hands back every part's id, in apply
//! order, for `undo_operations`. DETAILS § "Synchronize".
//!
//! A part's id is minted at the start, so the caller holds it before the run is
//! admitted; its row opens when the part first acts, so a part whose every item
//! was skipped journals nothing. ❗ Every row says the first part's start, however much later its own
//! part opened: an undo takes the latest start first, and only a tie falls back to the reverse of
//! the apply order. A plain copy opens the copy part before a replacement's old entry goes aside,
//! and by its own later start that entry would go back while the replacing copy stands at its name.

use std::sync::Arc;

use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};
use cmdr_operation_log::writer::OpenOperation;

use super::super::endings::{Endings, ItemEnding};
use super::super::journal;
use super::super::state::WriteOperationState;
use super::super::types::ConflictResolution;
use super::SyncSide;

/// One kind of work, on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartKind {
    /// Permanent deletes on a side.
    Delete(SyncSide),
    /// Trashes on a side.
    Trash(SyncSide),
    /// Set-asides on a side: a same-volume move into the run's folder.
    Aside(SyncSide),
    /// Copies from a side, overwriting or into empty places.
    Copy { from: SyncSide, overwrite: bool },
}

impl PartKind {
    fn op_kind(self) -> OpKind {
        match self {
            Self::Delete(_) => OpKind::Delete,
            Self::Trash(_) => OpKind::Trash,
            Self::Aside(_) => OpKind::Move,
            Self::Copy { .. } => OpKind::Copy,
        }
    }
}

/// Where a part journals: the volume ids its rows name.
pub(super) struct PartVolumes<'a> {
    /// The left folder's volume id.
    pub left: &'a str,
    /// The right folder's volume id.
    pub right: &'a str,
}

impl PartVolumes<'_> {
    fn of(&self, side: SyncSide) -> &str {
        match side {
            SyncSide::Left => self.left,
            SyncSide::Right => self.right,
        }
    }
}

struct Part {
    kind: PartKind,
    id: OperationId,
    planned: u64,
    state: Option<Arc<WriteOperationState>>,
    /// How the part's steps ended, for its journal header. ❌ Not `state.endings`: that's one
    /// driver call's, in files.
    endings: Endings,
}

/// The run's parts, each minted up front and opened when it first acts.
pub(super) struct Parts {
    parts: Vec<Part>,
    /// When the first part opened, on the journal's clock.
    started_at: Option<i64>,
}

impl Parts {
    /// A fresh id per part kind, in the order given (the run's apply order), with
    /// how many items each plans.
    pub(super) fn minted(order: Vec<(PartKind, u64)>) -> Self {
        Self {
            started_at: None,
            parts: order
                .into_iter()
                .map(|(kind, planned)| Part {
                    kind,
                    id: cmdr_operation_log::new_operation_id(),
                    planned,
                    state: None,
                    endings: Endings::default(),
                })
                .collect(),
        }
    }

    /// Every part's id, in apply order.
    pub(super) fn ids(&self) -> Vec<String> {
        self.parts.iter().map(|p| p.id.to_string()).collect()
    }

    /// The state `kind` runs on, made and journaled the first time it's asked
    /// for. `trash_side` names the local volume a trash part's rows file under
    /// (`local_start::one_local_side`), asked only for a trash.
    pub(super) fn open(
        &mut self,
        kind: PartKind,
        parent: &WriteOperationState,
        volumes: &PartVolumes<'_>,
        initiator: Initiator,
        trash_side: impl FnOnce() -> Option<(String, std::path::PathBuf)>,
    ) -> Arc<WriteOperationState> {
        let started_at = *self.started_at.get_or_insert_with(journal::now_secs);
        let part = self.part_mut(kind);
        if let Some(state) = &part.state {
            // Each driver call speaks for itself alone.
            state.endings.start_over();
            return Arc::clone(state);
        }
        let child = WriteOperationState::child_of(parent);
        let state = Arc::new(match kind {
            PartKind::Copy { from, overwrite } => child
                .with_journal_volumes(volumes.of(from).to_string(), volumes.of(from.other()).to_string())
                .with_conflict_policy(policy(overwrite)),
            PartKind::Aside(side) => {
                child.with_journal_volumes(volumes.of(side).to_string(), volumes.of(side).to_string())
            }
            PartKind::Delete(_) | PartKind::Trash(_) => child,
        });
        let scope = state.scope();
        if let PartKind::Trash(_) = kind
            && let Some((volume_id, root)) = trash_side()
        {
            // Filed under the drive holding it, as the batch trash files its rows.
            scope.journal_local_sides((&volume_id, &root), (&volume_id, &root));
        }
        let (source, dest) = match kind {
            PartKind::Copy { from, .. } => (volumes.of(from).to_owned(), Some(volumes.of(from.other()))),
            PartKind::Delete(side) => (volumes.of(side).to_owned(), None),
            PartKind::Aside(side) => (volumes.of(side).to_owned(), Some(volumes.of(side))),
            PartKind::Trash(_) => (scope.local_header_ids().0.to_string(), None),
        };
        scope.open_journal(OpenOperation {
            op_id: part.id.clone(),
            kind: kind.op_kind(),
            archive_subkind: None,
            initiator,
            source_volume_id: Some(source),
            dest_volume_id: dest.map(str::to_owned),
            item_count: part.planned,
            started_at,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        });
        part.state = Some(Arc::clone(&state));
        state
    }

    /// Counts `n` more of `kind`'s items as carried out, for its journal header.
    pub(super) fn note_done(&mut self, kind: PartKind, n: usize) {
        let ending = match kind {
            PartKind::Delete(_) | PartKind::Trash(_) => ItemEnding::Removed { bytes: 0 },
            PartKind::Aside(_) | PartKind::Copy { .. } => ItemEnding::landed(0),
        };
        self.part_mut(kind).endings.record(ending, n);
    }

    /// Finalizes every part that opened, with the run's own ending.
    pub(super) fn finalize(self, status: ExecutionStatus) {
        for part in self.parts {
            if let Some(state) = part.state {
                part.endings
                    .plan(usize::try_from(part.planned).unwrap_or(usize::MAX), 0);
                journal::finalize_op_recorded(state.scope(), part.kind.op_kind(), status, &part.endings);
            }
        }
    }

    fn part_mut(&mut self, kind: PartKind) -> &mut Part {
        // Every kind the run reaches was minted from the same plan.
        let index = self.parts.iter().position(|p| p.kind == kind);
        match index {
            Some(index) => &mut self.parts[index],
            None => {
                self.parts.push(Part {
                    kind,
                    id: cmdr_operation_log::new_operation_id(),
                    planned: 0,
                    state: None,
                    endings: Endings::default(),
                });
                let last = self.parts.len() - 1;
                &mut self.parts[last]
            }
        }
    }
}

/// The conflict policy a copy part runs under: a clash is replaced only by an
/// overwriting copy, and the target binding holds that to what was reviewed.
pub(super) fn policy(overwrite: bool) -> ConflictResolution {
    if overwrite {
        ConflictResolution::Overwrite
    } else {
        ConflictResolution::Skip
    }
}
