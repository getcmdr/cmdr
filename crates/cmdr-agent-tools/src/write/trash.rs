//! `trash`: items go to the Trash, by path, with no pane or dialog. Never a delete: a place
//! with no Trash refuses `noTrashHere` before anything starts.
//!
//! A trash is a source leaving its place whole, like a rename, so it runs the transfer layer's
//! gate for sources that leave (`check_leaving_sources`: the name rules, then the ground under
//! each source, with Cmdr's own data refused outright), and the engine's walk names every protected
//! entry a folder carries along (`protected_a_move_carries` with no destination), so a person's yes
//! covers exactly them. The start holds to what a person agreed to, and the engine walks again
//! after admission and refuses what the yes didn't cover, before anything goes.

use cmdr_operation_log::types::{NotRollbackableReason, OperationId};
use cmdr_operations::{
    ClashAnswer, ConflictResolution, PlannedWrite, Reversibility, ReversibilityUnknown, WriteOperationConfig,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::carried::carried_cautions;
use super::gate::check_leaving_sources;
use super::intent::{ReversibilityView, plan as plan_intent};
use super::place::{PlacedMiss, app_path, leaf_of, volume_id_of};
use super::transfer::{
    MAX_SOURCES, Planned, Seams, answers_for, fingerprint, held_to_the_yes, intent_to_run, place_the_sources, seams_for,
};
use super::transfer_refusal::TransferRefusal;
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{Credited, Host};
use crate::json::{self, decode_request, failure_for, wire};
use crate::path_fields::WriteSourceText;
use crate::tool::{Failure, Tool};

/// A trash's request: items on one volume.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TrashRequest {
    /// The items to move to the Trash: absolute or ~-relative paths, all on one volume.
    #[schemars(length(min = 1, max = MAX_SOURCES))]
    pub(crate) paths: Vec<WriteSourceText>,
    /// From list_volumes or a result's location; omit for paths on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// true answers what would happen (what undo could reverse, any protected ground a person
    /// would be asked about) and starts nothing.
    pub(crate) dry_run: Option<bool>,
}

/// What a trash answers.
pub(super) enum TrashAnswer {
    /// The engine accepted it (queued or running): follow `operation_id`.
    Started {
        operation_id: OperationId,
        sources: usize,
        reversibility: Reversibility,
    },
    /// `dryRun`: the plan, and nothing else happened.
    DryRun(Box<WriteIntent>),
    /// A path couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// Plan a trash: place, gate, check there's a Trash, walk, fingerprint, and ask the engine about undo.
pub(crate) async fn plan(
    host: &Host,
    request: &TrashRequest,
    cancel: &CancellationToken,
) -> Result<Planned, Failure<TransferRefusal>> {
    let Seams { engine, gate, facts } = seams_for(host, &request.paths, MAX_SOURCES).await?;
    let (volume_id, sources, source_paths) = match place_the_sources(
        &facts,
        volume_id_of(request.volume_id.clone()).as_ref(),
        request.paths.iter().map(|path| path.0.as_str()),
    )? {
        Ok(placed) => placed,
        Err(miss) => return Ok(Planned::Miss(miss)),
    };

    // Sources that LEAVE their place: the name rules, and the ground under each (Cmdr's own data
    // refuses outright; a source above an anchored rule is a caution).
    let mut cautions = check_leaving_sources(&**gate, &sources).await.map_err(Failure::Tool)?;

    // The engine's verdict, asked before the walks: it knows whether this place has a Trash.
    // Whatever has none, or is inside an archive, is refused here, never started.
    let mut intent = plan_intent(
        engine,
        PlannedWrite::Trash,
        volume_id.clone(),
        sources.clone(),
        source_paths.clone(),
        None,
        ConflictResolution::Skip,
    )
    .await;
    let first = sources.first().map(|place| place.path.clone()).unwrap_or_default();
    match no_trash(intent.reversibility) {
        Some(Why::NoTrash) => return Err(Failure::Tool(TransferRefusal::NoTrashHere { path: first })),
        // Nothing says there is no Trash: the engine couldn't place it. Never "delete it yourself".
        Some(Why::Unplaced) => return Err(Failure::Tool(TransferRefusal::SourceUnchecked { path: first })),
        None => {}
    }

    // A trash takes a folder whole: every protected entry under one is a question for a person.
    let carried = engine
        .protected_a_move_carries(&volume_id, &source_paths, None, cancel)
        .await
        .map_err(|unchecked| Failure::Tool(TransferRefusal::SourceUnchecked { path: unchecked.path }))?;
    for caution in carried_cautions(&**gate, &sources, None, &carried)
        .await
        .map_err(Failure::Tool)?
    {
        if !cautions.contains(&caution) {
            cautions.push(caution);
        }
    }

    intent.expected_sources = Some(fingerprint(engine, &volume_id, &source_paths, &sources).await?);
    intent.cautions = cautions;
    intent.carried = carried;
    Ok(Planned::Ready(Box::new(intent)))
}

/// Why a trash can't go ahead, from the engine's verdict.
enum Why {
    /// A volume with none, or an archive: a Trash doesn't exist there.
    NoTrash,
    /// The engine couldn't place the sources (a volume that dropped, a snapshot route): unknown.
    Unplaced,
}

fn no_trash(verdict: Reversibility) -> Option<Why> {
    match verdict {
        Reversibility::Unknown(ReversibilityUnknown::NoTrashHere)
        | Reversibility::Not(NotRollbackableReason::ZipEditUnsupported) => Some(Why::NoTrash),
        Reversibility::Unknown(ReversibilityUnknown::PlacesUnresolved) => Some(Why::Unplaced),
        _ => None,
    }
}

/// Start the trash, from what a person agreed to when they were asked, else from a fresh plan.
async fn start(host: &Host, call: &CallCtx, request: &TrashRequest) -> Result<TrashAnswer, Failure<TransferRefusal>> {
    // A dry run answers a fresh plan and starts nothing, whatever a person agreed to.
    if request.dry_run == Some(true) {
        return Ok(match plan(host, request, &call.cancel).await? {
            Planned::Ready(intent) => TrashAnswer::DryRun(intent),
            Planned::Miss(miss) => TrashAnswer::Miss(miss),
        });
    }
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;
    let intent = match intent_to_run(call, PlannedWrite::Trash, plan(host, request, &call.cancel)).await? {
        Ok(intent) => intent,
        Err(miss) => return Ok(TrashAnswer::Miss(miss)),
    };
    let Some(expected) = intent.expected_sources.clone() else {
        return Err(Failure::internal("the trash's intent lacks its sources"));
    };

    // Held to what was planned: the gate over every source again (a folder on a source's path may
    // have become a link meanwhile), and the yes covering what it showed, no more. What a folder
    // carries isn't walked again here: the engine walks after admission and refuses anything the
    // yes didn't cover (`StartAnswers::agreed`).
    let source_paths: Vec<_> = intent
        .sources
        .iter()
        .map(|place| app_path(&place.path, "paths"))
        .collect::<Result<_, _>>()?;
    let fresh = check_leaving_sources(&**gate, &intent.sources)
        .await
        .map_err(Failure::Tool)?;
    held_to_the_yes(call, &intent, fresh).map_err(Failure::Tool)?;

    let sink = engine
        .host()
        .operation_sink()
        .ok_or(Failure::Unavailable("operationSink"))?;
    let config = WriteOperationConfig {
        answers: Some(answers_for(ClashAnswer::Skip, &intent, call.agreed().is_some())),
        ..WriteOperationConfig::default()
    };
    let sources = source_paths.len();
    let started = engine
        .trash_files_start(sink, source_paths, None, config, call.initiator, Some(expected))
        .await
        .map_err(|error| Failure::Tool(TransferRefusal::EngineRefused { error: Box::new(error) }))?;
    let operation_id = Credited::started_as(host, call, started.operation_id);
    Ok(TrashAnswer::Started {
        operation_id,
        sources,
        reversibility: intent.reversibility,
    })
}

/// A trash's wire answer.
fn shape(answer: TrashAnswer) -> Value {
    match answer {
        TrashAnswer::Miss(miss) => wire(&*miss),
        TrashAnswer::DryRun(intent) => wire(&json!({
            "dryRun": true,
            "wouldTrash": intent.sources.iter().map(|place| json!({
                "path": place.path,
                "name": leaf_of(&place.path),
            })).collect::<Vec<_>>(),
            // A person's yes would be asked for these; with nobody to ask (direct mode), the real
            // call refuses `needsPerson`.
            "cautions": intent.cautions,
            "reversibility": ReversibilityView::from(intent.reversibility),
        })),
        TrashAnswer::Started {
            operation_id,
            sources,
            reversibility,
        } => wire(&json!({
            "started": "trash",
            "operationId": operation_id.as_str(),
            "sources": sources,
            "reversibility": ReversibilityView::from(reversibility),
        })),
    }
}

/// The tool: items to the Trash.
struct TrashItems;

impl Tool for TrashItems {
    type Request = TrashRequest;
    type Answer = TrashAnswer;
    type Refusal = TransferRefusal;

    async fn run(host: &Host, call: &CallCtx, request: TrashRequest) -> Result<TrashAnswer, Failure<TransferRefusal>> {
        start(host, call, &request).await
    }

    fn shape(answer: TrashAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// `trash`: move items to the Trash, planned and gated first, credited to the caller.
pub async fn trash_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<TrashItems>(host, ctx, params).await
}

/// Plan a trash from a call's params, for the host's ask: the intent a person is shown and agrees
/// to. `Ok(None)` is a path that couldn't be placed, which the call itself answers (a miss is an
/// answer, and nobody is asked about it).
pub async fn plan_trash(
    host: &Host,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<TrashRequest>(params)?;
    match plan(host, &request, cancel).await {
        Ok(Planned::Ready(intent)) => Ok(Some(*intent)),
        Ok(Planned::Miss(_)) => Ok(None),
        Err(failure) => Err(failure_for::<TrashRequest, _>(failure, params)),
    }
}

#[cfg(test)]
mod tests;
