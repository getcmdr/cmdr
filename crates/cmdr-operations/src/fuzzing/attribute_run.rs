//! The Change attributes steps (`DETAILS.md` § "Attribute steps"): a change through the
//! managed start a click reaches, journaled into the program's own operation log, and an undo
//! of one of the program's earlier changes through `undo_operations`, History's path. Each
//! step's act carries what the engine journaled and the order its writes reached the volume,
//! so the oracle's clauses A1–A7 judge it.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::store::{open_read_connection, read_operation_items, reconstruct_dir_path};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::super::attribute_steps::change_of;
use super::super::personality::SideStack;
use super::super::program::{Program, Step, StepKind};
use super::super::scripted_volume::{Call, Side};
use super::super::world::{Sides, app};
use super::{InterruptFate, StepContext, StepOutcome, StepRecord, pick_sources, ran, record, settle, user_entries};
use crate::attributes::AttributesConfig;
use crate::host::OperationEventSink;
use crate::testing::TestOperationLog;
use crate::transfer::volume::{AttributesAct, JournalRow, StepAct, UndoAct};

/// The names the planted links take: no pool name reads like them.
const LINK_TO_A_FILE: &str = "link to a file";
const LINK_TO_A_FOLDER: &str = "link to a folder";

/// One Change attributes operation the program ran: what an undo step can pick.
pub(super) struct AttributesRun {
    side: Side,
    id: String,
    rows: Vec<JournalRow>,
}

/// The operation log a program that changes attributes journals into, which the attribute
/// steps read their rows from and the undo reverses through. Any other program runs
/// unjournaled, as it always has, so its calls stay what its seed pins.
pub(super) fn journal_for(program: &Program) -> Option<TestOperationLog> {
    program
        .steps
        .iter()
        .any(|step| step.kind == StepKind::ChangeAttributes)
        .then(|| TestOperationLog::opened("write-sequences"))
}

/// Before a change on a side whose backend holds links, plants two: one at the root to the
/// side's first file, one in the side's first folder pointing back at that folder (a walk
/// that followed it would never end). `(link, target)` for each; the caller removes them once
/// the step is judged ([`remove_links`]). Any other step plants none.
pub(super) fn plant_links(program: &Program, step: &Step, sides: &Sides) -> Vec<(String, String)> {
    let holds_links = program.world.pair.personality(step.side).backend().row().links;
    if step.kind != StepKind::ChangeAttributes || !holds_links {
        return Vec::new();
    }
    let stack = sides.get(step.side);
    let entries = user_entries(stack);
    let file = entries
        .iter()
        .find(|(_, is_dir)| !is_dir)
        .map(|(path, _)| path.wire().into_owned());
    let folder = entries
        .iter()
        .find(|(_, is_dir)| *is_dir)
        .map(|(path, _)| path.wire().into_owned());
    let mut links = Vec::new();
    if let Some(file) = file {
        links.push((format!("/{LINK_TO_A_FILE}"), file));
    }
    if let Some(folder) = folder {
        links.push((format!("{folder}/{LINK_TO_A_FOLDER}"), folder));
    }
    let held: Vec<String> = stack
        .store
        .held_entries()
        .into_iter()
        .map(|entry| entry.path.wire().into_owned())
        .collect();
    links.retain(|(link, _)| !held.contains(link));
    for (link, target) in &links {
        stack.store.plant_symlink(Path::new(link), Path::new(target));
    }
    links
}

/// Takes the planted links off again, so no later step meets them.
pub(super) async fn remove_links(stack: &SideStack, links: &[(String, String)]) {
    for (link, _) in links {
        // A link the step couldn't remove is still there: the delete removes the link alone.
        let _ = stack.store.delete(app(link)).await;
    }
}

/// Fills in what only the run knows once a step is disarmed: the `write_attributes` calls its
/// side took (`calls` are the step's), and whether an undo's interrupt fired.
pub(super) fn fill_in(record: &mut StepRecord, calls: &[Call], sides: &Sides, side: Side) {
    match &mut record.act {
        Some(StepAct::ChangeAttributes(change)) => change.writes = writes_on(calls, side),
        Some(StepAct::UndoAttributes(undo)) => {
            let side = sides
                .all()
                .into_iter()
                .find(|(side, _)| sides.id(*side) == undo.volume)
                .map_or(Side::A, |(side, _)| side);
            undo.writes = writes_on(calls, side);
            undo.interrupted = matches!(record.interrupt, InterruptFate::Fired(_));
        }
        _ => {}
    }
}

/// The `write_attributes` calls `side` took among `calls`, in order.
fn writes_on(calls: &[Call], side: Side) -> Vec<String> {
    calls
        .iter()
        .filter(|call| call.side == side && call.method == "write_attributes")
        .filter_map(|call| call.paths.first().map(|path| path.wire().into_owned()))
        .collect()
}

/// The operation's journal rows that carry an attributes change, in `seq` order.
fn rows_of(log: &TestOperationLog, id: &str) -> Vec<JournalRow> {
    log.writer().flush_blocking().expect("the journal flushes");
    let conn = open_read_connection(log.db()).expect("the journal opens for reading");
    read_operation_items(&conn, &cmdr_operation_log::types::OperationId::from_wire(id), 100_000)
        .expect("the journal's rows read")
        .into_iter()
        .filter_map(|row| {
            let change = row.attributes?;
            let dir = reconstruct_dir_path(&conn, row.source_dir_id).expect("a row's folder resolves");
            let path = format!("{}/{}", dir.trim_end_matches('/'), row.source_name);
            Some(JournalRow { path, change })
        })
        .collect()
}

impl StepContext<'_> {
    /// A Change attributes operation on the step's picks; `links` are the ones planted on
    /// its side for it.
    pub(super) async fn change_attributes(
        &mut self,
        step: &Step,
        links: Vec<(String, String)>,
        log: &TestOperationLog,
        runs: &mut Vec<AttributesRun>,
    ) -> StepRecord {
        let side = step.side;
        let stack = self.sides.get(side);
        let sources: Vec<AppPathBuf> = pick_sources(stack, step.sources);
        let (change, inside) = change_of(step);
        let volume = self.sides.id(side).to_owned();
        let resolved = format!(
            "ChangeAttributes {volume} {sources:?}, {}",
            super::super::attribute_steps::describe(step)
        );
        if sources.is_empty() {
            return record(resolved, StepOutcome::NothingToDo);
        }
        let model = stack.store.attribute_model_at(&sources[0]).await;
        let sink = self.sink(step);
        let started = self
            .engine
            .start_change_attributes(
                Arc::clone(&sink) as Arc<dyn OperationEventSink>,
                volume.clone(),
                sources.clone(),
                AttributesConfig {
                    change,
                    inside,
                    progress_interval_ms: 0,
                },
                Initiator::User,
            )
            .await;
        let id = started.as_ref().ok().map(|started| started.operation_id.clone());
        let outcome = settle(self.engine, &sink, started).await;
        let journal = id.as_ref().map(|id| rows_of(log, id)).unwrap_or_default();
        if let Some(id) = id {
            runs.push(AttributesRun {
                side,
                id,
                rows: journal.clone(),
            });
        }
        let act = StepAct::ChangeAttributes(AttributesAct {
            volume,
            sources: sources.iter().map(|path| path.wire().into_owned()).collect(),
            change,
            inside,
            model,
            links,
            journal,
            // The run fills in the step's writes off the trace.
            writes: Vec::new(),
        });
        ran(record(resolved, outcome), act, &sink)
    }

    /// An undo of one of the program's earlier changes (the step's `sources` byte picks
    /// which, modulo how many ran), through History's `undo_operations`.
    pub(super) async fn undo_attributes(&mut self, step: &Step, runs: &[AttributesRun]) -> StepRecord {
        let Some(run) = runs.get(usize::from(step.sources) % runs.len().max(1)) else {
            return record("UndoAttributes (no change ran)".to_owned(), StepOutcome::NothingToDo);
        };
        let volume = self.sides.id(run.side).to_owned();
        let resolved = format!("UndoAttributes {volume} {} ({} rows)", run.id, run.rows.len());
        let sink = self.sink(step);
        let report = self
            .engine
            .undo_operations(
                &[OperationId::from_wire(&run.id)],
                Initiator::User,
                Arc::clone(&sink) as Arc<dyn OperationEventSink>,
            )
            .await;
        let refused = report.operations.iter().any(|op| op.refusal.is_some());
        // A reversal reports through its tally, never a terminal event or a settle.
        let outcome = if refused {
            StepOutcome::NothingToDo
        } else {
            StepOutcome::Undone
        };
        let act = StepAct::UndoAttributes(UndoAct {
            volume,
            rows: run.rows.clone(),
            skipped: report.skipped,
            refused,
            // The run fills these in: the step's writes off the trace, and whether its
            // interrupt fired (a reversal cut short leaves rows uncounted).
            interrupted: false,
            writes: Vec::new(),
        });
        ran(record(resolved, outcome), act, &sink)
    }
}
