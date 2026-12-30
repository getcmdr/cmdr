//! `operations_rollback`: take a finished operation back, through the engine's own undo.
//!
//! A rollback is a write, so it goes the way every agent write goes: planned first (the journal's
//! own gate, so a refusal comes before anyone is asked), a person's yes where one is due, then the
//! engine's `undo_operations` credited to the caller. The engine rechecks every item against what
//! the operation left and skips what drifted, what sits on a restore target, and what a copy's
//! original no longer backs, so this tool never overwrites or deletes the only copy: it reports
//! what it did and what it left, per reason, and says "rolled back" only for a whole one.
//!
//! **Whose operation decides who may say yes.** A person's yes (the host's question answered)
//! covers any operation. With nobody to ask (direct mode), a caller may roll back only what its
//! own kind started; a person's operation, or another agent's, refuses `needsPerson`. The
//! question names who started the operation, so a person agrees knowingly.
//!
//! **A running operation refuses `stillRunning`**: `queue` cancel stops it and keeps what it
//! wrote, and then it can be rolled back. The window's own rollback dialog stays the window's.
//!
//! **One that just ended is waited for.** Its end is journaled and announced a moment before the
//! engine takes it off its list, and `operation_status` calls it over from then on. So a rollback
//! asked for in that moment waits up to [`LETTING_GO`] for the engine to let go, ❌ and never starts
//! before it has: the operation may still hold its place in the queue.
//!
//! **The wait is bounded.** The undo runs on the host's runtime; the call waits up to
//! [`WAIT`] for its tally, then answers `rollingBack` and lets it finish (`operation_status`
//! reads where it stands), so a long reversal never outlives a client's call timeout.

use cmdr_fs::volume::VolumeId;
use std::time::Duration;

use cmdr_fs::rt;
use cmdr_operation_log::query;
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{
    ArchiveSubkind, ExecutionStatus, Initiator, LoggedNotSureItem, NotRollbackableReason, OpKind, OperationId,
    RollbackState, RowRole, SkipReason,
};
use cmdr_operations::{LifecycleStatus, Operations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::not_transferred::not_sure_json;
use crate::ctx::{CallCtx, Caution, Consent, ToolAnswer, ToolFailure};
use crate::host::{Credited, Host, WriteTargetRefusal};
use crate::json::{self, decode_request, failure_for, wire};
use crate::shown::shown;
use crate::tool::{Failure, Tool, WireRefusal};

/// How long one call waits for the undo's tally before answering `rollingBack`: under the minute
/// an MCP client's own call timeout commonly allows.
const WAIT: Duration = Duration::from_secs(50);

/// How long an operation that has ended gets to leave the engine's list. It takes milliseconds.
const LETTING_GO: Duration = Duration::from_secs(1);

/// `operations_rollback`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RollbackRequest {
    /// The operation to take back, once it's over. The same id as operations_list,
    /// operation_status, or a write's answer.
    pub(crate) operation_id: String,
    /// true answers what a rollback would take back, and whether it needs a person's yes, and
    /// starts nothing.
    pub(crate) dry_run: Option<bool>,
}

/// What a rollback of one operation would do, as the journal says before anything runs: the
/// facts a person is asked about, and what a `dryRun` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RollbackPlan {
    /// The operation to take back.
    pub operation_id: OperationId,
    /// What it did.
    pub kind: OpKind,
    /// Which archive edit it was, for the one-line summary a question words (`None` for any
    /// other kind, or an edit the journal recorded no subkind for).
    pub archive_subkind: Option<ArchiveSubkind>,
    /// The file it's about, for an edit alone (`OperationRow::edited_file`).
    pub edited_file: Option<String>,
    /// Who started it, as the journal credits it.
    pub started_by: Initiator,
    /// Part of it was taken back before: this run picks up the rest.
    pub rest: bool,
    /// How many items it planned, or did once it finished.
    pub item_count: u64,
    /// How it ended (done, canceled, or stopped on a problem): with `items_done`, what its
    /// one-line summary says, so the question describes what happened, not what was planned.
    pub execution_status: ExecutionStatus,
    /// Protected ground a restore would put an entry back into (a launch agent moved out of its
    /// folder, a browser profile): what a person's yes has to name. Empty for a plain rollback.
    pub cautions: Vec<Caution>,
    /// How many items it journaled as done (an upper bound on what comes back: undo skips what
    /// changed since).
    pub items: u64,
    /// How many it left out, where the journal knows.
    pub items_skipped: Option<u64>,
}

/// The missing volume of [`RollbackToolRefusal::VolumeUnavailable`], shaped as the journal's own
/// refusal rides the wire (`detail.volumeId`).
#[derive(Serialize, Debug, PartialEq, Eq, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissingVolume {
    volume_id: VolumeId,
}

/// What `operations_rollback` refuses. Every one happens before anything is set `rolling_back` or
/// touched, so a refusal means nothing changed.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum RollbackToolRefusal {
    /// No journal row with this id.
    UnknownOperation,
    /// It's being rolled back right now.
    AlreadyRollingBack,
    /// Every item came back already.
    AlreadyRolledBack,
    /// The operation is itself a rollback.
    IsARollback,
    /// The journal marked it beyond undo, and why.
    NotRollbackable { detail: NotRollbackableReason },
    /// A volume it touched isn't connected.
    VolumeUnavailable { detail: MissingVolume },
    /// It hasn't finished.
    StillRunning { operation_id: String },
    /// Only a person can say yes to this one, and nobody was asked.
    NeedsPerson {
        started_by: Initiator,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        cautions: Vec<Caution>,
    },
    /// A restore would put an entry where no agent puts one: Cmdr's own data.
    WriteProtected { path: String, kind: WriteTargetRefusal },
    /// Nothing proves where a restore would land (a hung mount), so it fails closed.
    WriteTargetUnchecked { path: String },
    /// The operation has too many entries to check where each would land.
    RestoreUnchecked { operation_id: String },
}

impl WireRefusal for RollbackToolRefusal {
    fn message(&self) -> String {
        match self {
            Self::UnknownOperation => "No operation has that id, so nothing happened.".to_string(),
            Self::AlreadyRollingBack => "It's already rolling back, so nothing happened.".to_string(),
            Self::AlreadyRolledBack => "It's already rolled back, so nothing happened.".to_string(),
            Self::IsARollback => {
                "It's a rollback of another operation, and a rollback can't be rolled back, so nothing happened."
                    .to_string()
            }
            Self::NotRollbackable { detail } => {
                format!("This operation can't be rolled back ({detail:?}), so nothing happened.")
            }
            Self::VolumeUnavailable { detail } => {
                format!(
                    "A volume it touched isn't connected ({}), so nothing happened.",
                    detail.volume_id
                )
            }
            Self::StillRunning { operation_id } => format!(
                "Operation {operation_id} is still running, so nothing happened. Roll it back once it has settled; if queue lists it, queue cancel stops it and keeps what it wrote."
            ),
            Self::WriteProtected { .. } => "Cmdr keeps agents from putting things there: restoring would put an entry back into Cmdr's own data. Nothing happened. Tell the user.".to_string(),
            Self::WriteTargetUnchecked { path } => format!("Cmdr couldn't prove where {path} is, so it refused to restore into it. Check that the volume answers, then retry."),
            Self::RestoreUnchecked { operation_id } => format!("Operation {operation_id} has too many entries to check where each would go back, so nothing happened. The user can roll it back in Cmdr."),
            Self::NeedsPerson { cautions, .. } if !cautions.is_empty() => "Putting things back would land in protected ground (credentials, private data, or a place a program starts from), which needs the person's yes to exactly that. Nobody was asked (direct mode), so nothing happened.".to_string(),
            Self::NeedsPerson { started_by, .. } => match started_by {
                Initiator::User => "A person started this operation, and only a person can say yes to undoing it. Nobody was asked (direct mode), so nothing happened.".to_string(),
                _ => "Another caller started this operation, so undoing it needs a person's yes. Nobody was asked (direct mode), so nothing happened.".to_string(),
            },
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![
            Self::UnknownOperation,
            Self::AlreadyRollingBack,
            Self::AlreadyRolledBack,
            Self::IsARollback,
            Self::NotRollbackable {
                detail: NotRollbackableReason::PermanentDelete,
            },
            Self::VolumeUnavailable {
                detail: MissingVolume {
                    volume_id: VolumeId::from_wire("backup"),
                },
            },
            Self::StillRunning {
                operation_id: "op-1".to_string(),
            },
            Self::NeedsPerson {
                started_by: Initiator::User,
                cautions: Vec::new(),
            },
            Self::WriteProtected {
                path: String::new(),
                kind: WriteTargetRefusal::CmdrData,
            },
            Self::WriteTargetUnchecked { path: String::new() },
            Self::RestoreUnchecked {
                operation_id: "op-1".to_string(),
            },
        ]
    }
}

/// The journal's refusal as this tool's. A selection refusal can't happen (a tool's rollback
/// always takes the whole operation), so it's the host's problem, ❌ never a token.
fn refusal_of(refusal: RollbackRefusal) -> Failure<RollbackToolRefusal> {
    Failure::Tool(match refusal {
        RollbackRefusal::UnknownOperation => RollbackToolRefusal::UnknownOperation,
        RollbackRefusal::AlreadyRollingBack => RollbackToolRefusal::AlreadyRollingBack,
        RollbackRefusal::AlreadyRolledBack => RollbackToolRefusal::AlreadyRolledBack,
        RollbackRefusal::IsARollback => RollbackToolRefusal::IsARollback,
        RollbackRefusal::NotRollbackable(detail) => RollbackToolRefusal::NotRollbackable { detail },
        RollbackRefusal::VolumeUnavailable { volume_id } => RollbackToolRefusal::VolumeUnavailable {
            detail: MissingVolume {
                volume_id: volume_id.clone(),
            },
        },
        RollbackRefusal::Selection(_) => {
            return Failure::internal("a whole-operation rollback was refused for its selection");
        }
    })
}

/// What the call answers.
#[derive(Debug)]
pub(crate) enum RollbackAnswer {
    /// A `dryRun`: what it would take back, and whether it needs a person's yes.
    DryRun { plan: RollbackPlan, needs_person: bool },
    /// It ran to its end.
    Done { plan: RollbackPlan, tally: Tally },
    /// It's still going when the wait ran out, or the call was stopped.
    Running { plan: RollbackPlan },
}

/// What a finished undo reports: the engine's own counts and the per-reason skips.
#[derive(Debug)]
pub(crate) struct Tally {
    restored: u64,
    skipped: u64,
    skips: Vec<SkipView>,
    /// It ended before it got to every item.
    stopped_early: bool,
    final_state: Option<RollbackState>,
    /// What the operation itself was never sure of, so its rollback left it alone.
    not_sure: Vec<LoggedNotSureItem>,
}

/// The most journal rows one rollback's restore targets are read from.
const MAX_ROWS_CHECKED: u32 = 20_000;
const PAGE: u32 = 1_000;

/// Read the journal for `operation_id` and answer what a rollback of it would be, or why it can't
/// be, before anything is set or asked. `cancel` ends the wait for an operation that just ended.
async fn plan_for(
    host: &Host,
    operation_id: &OperationId,
    cancel: &CancellationToken,
) -> Result<RollbackPlan, Failure<RollbackToolRefusal>> {
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    // A running or queued operation has no ending to take back; its journal row may not even exist
    // yet. A retained failure is over.
    let running = || {
        engine
            .list_operations()
            .iter()
            .any(|op| op.operation_id == operation_id.as_str() && op.status != LifecycleStatus::Failed)
    };
    if running() && has_ended(host, engine, operation_id).await {
        // Out of time, or stopped, is no answer of its own: the list is asked again right below.
        tokio::select! {
            biased;
            () = cancel.cancelled() => {}
            _ = rt::time::timeout(LETTING_GO, engine.operation_left_the_list(operation_id)) => {}
        }
    }
    if running() {
        return Err(Failure::Tool(RollbackToolRefusal::StillRunning {
            operation_id: operation_id.to_string(),
        }));
    }
    let row = match engine.rollback_gate(operation_id) {
        Ok(row) => row,
        // An operation has no undo until it ends, and the engine doesn't know every running one: the
        // app's own tag edits are only in the journal.
        Err(RollbackRefusal::NotRollbackable(_))
            if journaled_status(host, engine, operation_id)
                .await?
                .is_some_and(is_going) =>
        {
            return Err(Failure::Tool(RollbackToolRefusal::StillRunning {
                operation_id: operation_id.to_string(),
            }));
        }
        Err(refusal) => return Err(refusal_of(refusal)),
    };
    let cautions = restore_cautions(host, operation_id, row.kind).await?;
    Ok(RollbackPlan {
        operation_id: operation_id.clone(),
        kind: row.kind,
        archive_subkind: row.archive_subkind,
        edited_file: row.edited_file,
        started_by: row.initiator,
        rest: row.rollback_state == RollbackState::PartiallyRolledBack && !row.nothing_rolled_back,
        item_count: row.item_count,
        execution_status: row.execution_status,
        cautions,
        items: row.items_done,
        items_skipped: row.items_skipped,
    })
}

/// Whether an operation that's still on the engine's list is over by every other account: the
/// host's settled record, or the journal's row. A journal nobody can read says neither, so the
/// engine's list stands.
async fn has_ended(host: &Host, engine: &Operations, operation_id: &OperationId) -> bool {
    if host
        .settled_ops()
        .is_some_and(|settled| settled.settled(operation_id).is_some())
    {
        return true;
    }
    let journaled = journaled_status(host, engine, operation_id).await;
    journaled.ok().flatten().is_some_and(|status| !is_going(status))
}

/// How the journal's row of `operation_id` stands, `None` without one.
async fn journaled_status(
    host: &Host,
    engine: &Operations,
    operation_id: &OperationId,
) -> Result<Option<ExecutionStatus>, Failure<RollbackToolRefusal>> {
    let Some(writer) = engine.operation_log().writer() else {
        return Ok(None);
    };
    let (db, id) = (writer.db_path().to_path_buf(), operation_id.clone());
    let row = host
        .runtime()
        .spawn_blocking(move || open_read_connection(&db).and_then(|conn| read_operation(&conn, &id)))
        .await
        .map_err(Failure::internal)?
        .map_err(Failure::internal)?;
    Ok(row.map(|row| row.execution_status))
}

/// Whether a row with this status has no ending yet.
fn is_going(status: ExecutionStatus) -> bool {
    matches!(status, ExecutionStatus::Queued | ExecutionStatus::Running)
}

/// The protected ground a rollback's restores would land in. A rollback is a write: a restore puts an
/// entry back where it was (a move, a trash, or a rename taken back), and a place that takes no new
/// entry from an agent (Cmdr's own data) refuses, while credentials, private data, and places a
/// program starts from by itself are a caution a person's yes has to name. A copy's or a create's
/// rollback only removes, and a tag's only writes tags, so none of them restores an entry.
async fn restore_cautions(
    host: &Host,
    operation_id: &OperationId,
    kind: OpKind,
) -> Result<Vec<Caution>, Failure<RollbackToolRefusal>> {
    if !matches!(kind, OpKind::Move | OpKind::Trash | OpKind::Rename) {
        return Ok(Vec::new());
    }
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;
    let Some(writer) = engine.operation_log().writer() else {
        return Ok(Vec::new());
    };
    let (db, id) = (writer.db_path().to_path_buf(), operation_id.clone());
    let targets = host
        .runtime()
        .spawn_blocking(move || restore_targets(&db, &id))
        .await
        .map_err(Failure::internal)?
        .map_err(Failure::internal)?;
    let Some(targets) = targets else {
        return Err(Failure::Tool(RollbackToolRefusal::RestoreUnchecked {
            operation_id: operation_id.to_string(),
        }));
    };
    let mut cautions: Vec<Caution> = Vec::new();
    for path in targets {
        match gate.write_target(&path).await {
            Ok(()) => {}
            Err(WriteTargetRefusal::CmdrData) => {
                return Err(Failure::Tool(RollbackToolRefusal::WriteProtected {
                    path,
                    kind: WriteTargetRefusal::CmdrData,
                }));
            }
            Err(WriteTargetRefusal::Unchecked) => {
                return Err(Failure::Tool(RollbackToolRefusal::WriteTargetUnchecked { path }));
            }
            Err(kind) => {
                let caution = Caution::LandsInProtected {
                    kinds: vec![kind],
                    path,
                    inside: None,
                    more: 0,
                };
                if !cautions.contains(&caution) {
                    cautions.push(caution);
                }
            }
        }
    }
    Ok(cautions)
}

/// Where the operation's restores would put entries: each moved row's original place, without a
/// place under another (restoring a folder restores what's in it). `None` when the journal holds
/// more rows than [`MAX_ROWS_CHECKED`], since an unchecked restore would otherwise ride a yes.
fn restore_targets(db: &std::path::Path, operation_id: &OperationId) -> Result<Option<Vec<String>>, String> {
    let conn = open_read_connection(db).map_err(|e| e.to_string())?;
    let mut paths: Vec<String> = Vec::new();
    let mut offset = 0;
    loop {
        let detail = query::get_operation(&conn, operation_id, PAGE, offset)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "the operation left the journal".to_string())?;
        if detail.total_items > MAX_ROWS_CHECKED {
            return Ok(None);
        }
        paths.extend(
            detail
                .items
                .iter()
                .filter(|item| item.row_role == RowRole::RollbackUnit)
                .filter(|item| item.dest_path.as_ref().is_some_and(|dest| *dest != item.source_path))
                .map(|item| item.source_path.clone()),
        );
        offset += PAGE;
        if offset >= detail.total_items {
            break;
        }
    }
    paths.sort();
    paths.dedup();
    let mut kept: Vec<String> = Vec::new();
    for path in paths {
        // Sorted, so a place under another follows it.
        if !kept.last().is_some_and(|parent| {
            path.strip_prefix(parent.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        }) {
            kept.push(path);
        }
    }
    Ok(Some(kept))
}

/// May this call roll `plan` back? A person's yes to THIS operation and to the protected ground its
/// restores land in, or nobody to ask (the debug door in a build that honors direct mode), no
/// agent identified, the operation the caller's own kind's, and no protected ground to name.
/// An identified agent always needs a person, also for its own operation: the journal says which
/// agent started it (`OperationRow::agent`), and undoing it unasked comes with a grant.
fn permitted(call: &CallCtx, plan: &RollbackPlan) -> Result<(), Failure<RollbackToolRefusal>> {
    let needs_person = || {
        Failure::Tool(RollbackToolRefusal::NeedsPerson {
            started_by: plan.started_by,
            cautions: plan.cautions.clone(),
        })
    };
    match &call.consent {
        Consent::AgreedRollback { operation_id, cautions } if *operation_id == plan.operation_id => {
            // A restore into ground the question didn't name is nobody's yes.
            match plan.cautions.iter().all(|caution| cautions.contains(caution)) {
                true => Ok(()),
                false => Err(needs_person()),
            }
        }
        Consent::AgreedRollback { .. } | Consent::Agreed(_) => Err(Failure::internal(
            "the question the person answered was about another operation",
        )),
        Consent::NobodyToAsk
            if call.agent.is_none() && call.initiator == plan.started_by && plan.cautions.is_empty() =>
        {
            Ok(())
        }
        Consent::NobodyToAsk | Consent::NotAsked => Err(needs_person()),
    }
}

/// The tool.
struct RollbackOperation;

impl Tool for RollbackOperation {
    type Request = RollbackRequest;
    type Answer = RollbackAnswer;
    type Refusal = RollbackToolRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: RollbackRequest,
    ) -> Result<RollbackAnswer, Failure<RollbackToolRefusal>> {
        if request.operation_id.is_empty() {
            return Err(Failure::InvalidParam {
                field: "operationId",
                takes: Some("an operation id"),
            });
        }
        let plan = plan_for(host, &OperationId::from_wire(request.operation_id), &call.cancel).await?;
        if request.dry_run == Some(true) {
            let needs_person = permitted(call, &plan).is_err();
            return Ok(RollbackAnswer::DryRun { plan, needs_person });
        }
        permitted(call, &plan)?;

        let engine = host.engine().ok_or(Failure::Unavailable("engine"))?.clone();
        let sink = engine
            .host()
            .operation_sink()
            .ok_or(Failure::Unavailable("operationSink"))?;
        let (id, initiator) = (plan.operation_id.clone(), call.initiator);
        let mut credit = Credited::later(host, call);
        let mut undo = host.runtime().spawn(async move {
            engine
                .undo_operations_announced(&[id], initiator, sink, &mut credit)
                .await
        });
        let deadline = rt::time::now() + WAIT;
        let report = tokio::select! {
            biased;
            joined = &mut undo => joined.map_err(Failure::internal)?,
            // Stopped, or too slow: the undo goes on (it's a managed operation, journaled either
            // way), and `operation_status` says where it stands.
            () = call.cancel.cancelled() => return Ok(RollbackAnswer::Running { plan }),
            () = rt::time::sleep_until(deadline) => return Ok(RollbackAnswer::Running { plan }),
        };
        let outcome = report
            .operations
            .into_iter()
            .next()
            .ok_or_else(|| Failure::internal("the undo reported no operation"))?;
        match outcome.refusal.clone() {
            // The gate found the row a moment ago, so "unknown" here is the reversal dying without
            // a report: items may have moved, and the journal says how far it got.
            Some(RollbackRefusal::UnknownOperation) => Err(Failure::internal(
                "the reversal stopped without reporting; operation_status says how far it got",
            )),
            Some(refusal) => Err(refusal_of(refusal)),
            None => Ok(RollbackAnswer::Done {
                plan,
                tally: Tally {
                    restored: outcome.restored,
                    skipped: outcome.skipped,
                    skips: outcome
                        .skips
                        .into_iter()
                        .map(|group| SkipView {
                            reason: group.reason,
                            count: group.count,
                            example: group.example_name,
                        })
                        .collect(),
                    stopped_early: outcome.stopped_early,
                    final_state: outcome.final_state,
                    not_sure: outcome.not_sure,
                },
            }),
        }
    }

    fn shape(answer: RollbackAnswer, _budget: usize) -> Value {
        match answer {
            RollbackAnswer::DryRun { plan, needs_person } => wire(&json!({
                "dryRun": true,
                "wouldRollBack": plan_view(&plan),
                "needsPerson": needs_person,
            })),
            RollbackAnswer::Running { plan } => wire(&json!({
                "operationId": plan.operation_id.as_str(),
                "outcome": "rollingBack",
                "note": "It's still going. operation_status shows it finish: its rollbackState leaves rollingBack.",
            })),
            RollbackAnswer::Done { plan, tally } => done_view(&plan, &tally),
        }
    }
}

/// How a rollback ended, in words that never overstate: `rolledBack` only when every item is back.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// Every item came back or was already back.
    #[serde(rename = "rolledBack")]
    Whole,
    /// Some came back and some stayed.
    #[serde(rename = "partiallyRolledBack")]
    Partly,
    /// Nothing came back (everything was left alone, or the run stopped first).
    #[serde(rename = "nothingRolledBack")]
    Nothing,
}

fn ending_of(tally: &Tally) -> Ending {
    match tally.final_state {
        Some(RollbackState::RolledBack) => Ending::Whole,
        _ if tally.restored == 0 && !tally.skips.iter().any(|skip| skip.reason.is_home()) => Ending::Nothing,
        _ => Ending::Partly,
    }
}

/// One group of items the undo left alone: why, how many, and the first one's name.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
struct SkipView {
    reason: SkipReason,
    count: u64,
    #[serde(serialize_with = "shown")]
    example: String,
}

fn plan_view(plan: &RollbackPlan) -> Value {
    json!({
        "operationId": plan.operation_id.as_str(),
        "kind": plan.kind,
        "startedBy": plan.started_by,
        "items": plan.items,
        "picksUpTheRest": plan.rest,
        "cautions": plan.cautions,
    })
}

/// Why not everything came back: the undo stopped, or it left items alone. The skips say which.
fn note_on(ending: Ending, tally: &Tally) -> Option<&'static str> {
    if tally.stopped_early {
        Some(
            "The rollback stopped before it got to every item, so the rest are as they were. Rolling back again takes them up.",
        )
    } else if ending != Ending::Whole {
        Some(
            "Items that changed since, or whose old place is taken, were left as they are, and nothing was overwritten. Rolling back again retries them.",
        )
    } else {
        None
    }
}

fn done_view(plan: &RollbackPlan, tally: &Tally) -> Value {
    let ending = ending_of(tally);
    let mut view = json!({
        "operationId": plan.operation_id.as_str(),
        "outcome": ending,
        "restored": tally.restored,
        "skipped": tally.skipped,
        "rollbackState": tally.final_state,
    });
    if !tally.skips.is_empty() {
        view["skips"] = wire(&tally.skips);
    }
    if tally.stopped_early {
        view["stoppedEarly"] = json!(true);
    }
    if !tally.not_sure.is_empty() {
        view["notSure"] = not_sure_json(&tally.not_sure);
        view["notSureNote"] = json!(
            "The operation never heard whether these arrived, so the rollback left them alone. Look whether each is at mayBeAt, and tell the user."
        );
    }
    if let Some(note) = note_on(ending, tally) {
        view["note"] = json!(note);
    }
    view
}

/// `operations_rollback`: take a finished operation back, planned and (outside direct mode)
/// agreed to by a person first, credited to the caller.
pub async fn operations_rollback(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<RollbackOperation>(host, ctx, params).await
}

/// Plan a rollback from a call's params, for the host's ask: what a person is shown and agrees to.
/// A refusal (unknown id, not rollbackable, still running) comes back as the call's own failure,
/// so nobody is asked about something that can't run.
pub async fn plan_rollback(
    host: &Host,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<RollbackPlan, ToolFailure> {
    let request = decode_request::<RollbackRequest>(params)?;
    if request.operation_id.is_empty() {
        return Err(failure_for::<RollbackRequest, RollbackToolRefusal>(
            Failure::InvalidParam {
                field: "operationId",
                takes: Some("an operation id"),
            },
            params,
        ));
    }
    plan_for(host, &OperationId::from_wire(request.operation_id), cancel)
        .await
        .map_err(|failure| failure_for::<RollbackRequest, _>(failure, params))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop is no reason to blame the items: "changed since" about ones nobody looked at is
    /// untrue.
    #[test]
    fn the_note_says_whether_the_rollback_stopped_or_left_items_alone() {
        let note = |ending, stopped_early| {
            let tally = Tally {
                restored: 3,
                skipped: 0,
                skips: Vec::new(),
                stopped_early,
                final_state: None,
                not_sure: Vec::new(),
            };
            note_on(ending, &tally)
        };
        assert_eq!(note(Ending::Whole, false), None);
        assert!(note(Ending::Partly, false).is_some_and(|said| said.contains("changed since")));
        for ending in [Ending::Partly, Ending::Nothing] {
            assert!(note(ending, true).is_some_and(|said| said.contains("stopped before")));
        }
    }
}
