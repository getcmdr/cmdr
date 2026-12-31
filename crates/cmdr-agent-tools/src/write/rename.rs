//! `rename`: items get new names in their own folders, by path, with no pane or editor.
//!
//! Over the transfer layer's rules (`start_from.rs`, `gate.rs`): a rename takes an item OUT of the
//! name its protection sat on, and puts it under another, so
//!
//! - **every source leaves its place through the gate** (`check_leaving_sources`: the item's own
//!   name, the ground under it, Cmdr's own data refused), and
//! - **every new name is judged where it LANDS** (`check_new_path` on `folder/newName`): a file
//!   renamed into `.ssh`, or into a place a program starts from, refuses like a write there would.
//!
//! The names themselves are the agent's, so each is one plain, visible name (`validate_plain_leaf`,
//! which refuses a separator, `..`, and the characters that make a name read as another), and the
//! gate only ever sees a path that really is `folder/name`. A taken name refuses before anything
//! moves; a chain (`a` to `b`, `b` to `c`) and a swap are the engine's batch executor's.
//!
//! One rename the volume does in one call runs through `rename_managed_as` (instant, answers
//! `renamed`); one that copies (an object store's folder or big file, `Volume::rename_work`) and
//! several start the engine's batch (`start_renames`, an operation `operation_status` follows),
//! with an agent's answers, so none waits for a person or merges a folder. ❌ Never `force`: a
//! forced rename over a file can't be undone (#2100). The new names ride the intent
//! (`WriteIntent::new_names`), so what a person says yes to is exactly what runs.

use std::collections::HashSet;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{RenameWork, VolumeId};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    BulkRenameRow, ClashAnswer, ConflictResolution, MutationError, Operations, PlannedWrite, RenameStartError,
    RenameTarget, Reversibility,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::gate::{cautions_under, check_agent_name, check_leaving_sources, check_new_path};
use super::intent::{ReversibilityView, plan as plan_reversibility};
use super::place::{PlacedMiss, Side, app_path, leaf_of, volume_id_of};
use super::start_from::require_undoable_or_agreed;
use super::transfer::{
    Planned, Seams, answers_for, fingerprint, held_to_the_yes, hold_sources, intent_to_run, is_folder, is_taken,
    place_the_sources, seams_over,
};
use super::transfer_refusal::{SourceState, TransferRefusal};
use crate::ctx::{CallCtx, Caution, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{Credited, Host};
use crate::json::{self, decode_request, failure_for, wire};
use crate::path_fields::WriteSourceText;
use crate::place::Location;
use crate::tool::{Failure, Tool};

/// How many renames one call may name.
pub(crate) const MAX_RENAMES: usize = 10_000;

/// One item and the name it gets.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RenameRow {
    /// The item to rename: an absolute or ~-relative path.
    pub(crate) path: WriteSourceText,
    /// Its new name: one plain name in the same folder, not a path.
    pub(crate) new_name: String,
}

/// `rename`'s request: renames of items on one volume.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RenameRequest {
    /// The renames: each an item's path and its new name. All items on one volume.
    #[schemars(length(min = 1, max = MAX_RENAMES))]
    pub(crate) renames: Vec<RenameRow>,
    /// From list_volumes or a result's location; omit for paths on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// true answers what each rename would do and what undo could reverse, and renames nothing.
    pub(crate) dry_run: Option<bool>,
}

/// What a rename call did.
pub(crate) enum RenameAnswer {
    /// One item is renamed now.
    Renamed {
        from: String,
        to: String,
        operation_id: OperationId,
        reversibility: Reversibility,
    },
    /// Several renames, or one that copies, run as one operation of the engine's, which isn't
    /// over yet.
    Started {
        renames: usize,
        operation_id: OperationId,
        swaps_left_out: usize,
        reversibility: Reversibility,
    },
    /// `dryRun`: the plan, and nothing else happened.
    DryRun { intent: Box<WriteIntent> },
    /// An item couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// A rename's wire answer.
fn shape(answer: RenameAnswer) -> Value {
    match answer {
        RenameAnswer::Miss(miss) => wire(&*miss),
        RenameAnswer::Renamed {
            from,
            to,
            operation_id,
            reversibility,
        } => wire(&json!({
            "renamed": 1,
            "from": from,
            "to": to,
            "operationId": operation_id.as_str(),
            "reversibility": ReversibilityView::from(reversibility),
        })),
        RenameAnswer::Started {
            renames,
            operation_id,
            swaps_left_out,
            reversibility,
        } => wire(&json!({
            "started": "rename",
            "renames": renames,
            "operationId": operation_id.as_str(),
            "swapsLeftOut": swaps_left_out,
            "reversibility": ReversibilityView::from(reversibility),
        })),
        RenameAnswer::DryRun { intent } => wire(&json!({
            "dryRun": true,
            "wouldRename": intent.sources.iter().zip(&intent.new_names).map(|(place, new_name)| json!({
                "path": place.path,
                "newName": new_name,
                // Only the letters' case (or Unicode form) changes: the same name on most disks.
                "caseOnly": fold_name(leaf_of(&place.path)) == fold_name(new_name),
            })).collect::<Vec<_>>(),
            // A person's yes would be asked for these; with nobody to ask (direct mode), the real
            // call refuses `needsPerson`.
            "cautions": intent.cautions,
            "reversibility": ReversibilityView::from(intent.reversibility),
        })),
    }
}

/// Where each rename lands: its new name joined into its source's own folder. Every name passes
/// [`check_agent_name`] first, so the path the gate judges really is `folder/name`. A name equal to
/// the item's own is no rename.
fn landings_of(sources: &[AppPathBuf], new_names: &[String]) -> Result<Vec<AppPathBuf>, Failure<TransferRefusal>> {
    sources
        .iter()
        .zip(new_names)
        .map(|(source, new_name)| {
            check_agent_name(new_name).map_err(Failure::Tool)?;
            let folder = source.parent().ok_or(Failure::InvalidParam {
                field: "renames",
                takes: Some("items inside a folder, never a volume's root"),
            })?;
            if source.file_name().is_some_and(|name| *name.wire() == **new_name) {
                return Err(Failure::InvalidParam {
                    field: "renames",
                    takes: Some("a new name that differs from the item's own"),
                });
            }
            BulkRenameRow::source_in(folder, new_name)
                .map_err(|reason| Failure::Tool(TransferRefusal::NameNotAllowed { reason }))
        })
        .collect()
}

/// The gates over a rename, run again at the start: every source leaves its place through the
/// gate (the cautions it carries are returned), and every new name passes the rules for a place
/// that takes a new entry, ❌ before anything says whether a name is taken (a refusal never
/// leaks what sits in a protected place).
///
/// A FOLDER takes everything in it to the new name, so its landing is also asked about the ground
/// ABOVE it (`cautions_under`): the gate's rules are anchored, and a name that completes an anchor
/// (`~/.config/fsh` to `fish`, over a `conf.d` inside) plants what's in the folder into protected or
/// autostart ground, which no name rule on the new path alone can see. That is a caution a person
/// answers; with nobody to ask it refuses `needsPerson`.
async fn gated(
    seams: &Seams<'_>,
    sources: &[Location],
    landings: &[AppPathBuf],
    cancel: &CancellationToken,
) -> Result<Vec<Caution>, Failure<TransferRefusal>> {
    let Seams { engine, gate, .. } = seams;
    let mut cautions = check_leaving_sources(&***gate, sources).await.map_err(Failure::Tool)?;
    let mut folder_landings: Vec<String> = Vec::new();
    for (source, landing) in sources.iter().zip(landings) {
        stopped(cancel)?;
        let landing = landing.wire().into_owned();
        check_new_path(&***gate, &landing).await.map_err(Failure::Tool)?;
        if is_folder(engine, &source.volume_id, &source.path).await {
            folder_landings.push(landing);
        }
    }
    let above = cautions_under(&***gate, Side::Destination, folder_landings.iter().map(String::as_str))
        .await
        .map_err(Failure::Tool)?;
    for caution in above {
        if !cautions.contains(&caution) {
            cautions.push(caution);
        }
    }
    Ok(cautions)
}

/// A call that was stopped stops planning: nothing was written.
fn stopped<R>(cancel: &CancellationToken) -> Result<(), Failure<R>> {
    match cancel.is_cancelled() {
        true => Err(Failure::internal("the call was stopped")),
        false => Ok(()),
    }
}

/// Plan the renames: place, check every name, gate, check nothing is taken, fingerprint, and ask
/// the engine about undo.
pub(crate) async fn plan(
    host: &Host,
    request: &RenameRequest,
    cancel: &CancellationToken,
) -> Result<Planned, Failure<TransferRefusal>> {
    if request.renames.is_empty() || request.renames.len() > MAX_RENAMES {
        return Err(Failure::InvalidParam {
            field: "renames",
            takes: Some("1 to 10,000 renames"),
        });
    }
    let seams = seams_over(host).await?;
    let paths = request.renames.iter().map(|row| row.path.0.as_str());
    let (volume_id, sources, source_paths) =
        match place_the_sources(&seams.facts, volume_id_of(request.volume_id.clone()).as_ref(), paths)? {
            Ok(placed) => placed,
            Err(miss) => return Ok(Planned::Miss(miss)),
        };
    // One entry per item, in the caller's order (one volume keeps it).
    let new_names: Vec<String> = request.renames.iter().map(|row| row.new_name.clone()).collect();

    let landings = landings_of(&source_paths, &new_names)?;
    let cautions = gated(&seams, &sources, &landings, cancel).await?;
    let engine = seams.engine;

    // Nothing is renamed onto a name something holds, or twice onto one name. A name another
    // rename of this call frees (a chain, a swap) is the executor's to order.
    let source_keys: HashSet<String> = source_paths
        .iter()
        .map(|path| fold_name(&path.wire()).into_owned())
        .collect();
    if source_keys.len() != source_paths.len() {
        return Err(Failure::InvalidParam {
            field: "renames",
            takes: Some("each item once"),
        });
    }
    let mut landing_keys: HashSet<String> = HashSet::with_capacity(landings.len());
    for ((source, landing), name) in source_paths.iter().zip(&landings).zip(&new_names) {
        stopped(cancel)?;
        let key = fold_name(&landing.wire()).into_owned();
        if !landing_keys.insert(key.clone()) {
            return Err(Failure::Tool(TransferRefusal::AlreadyExists { name: name.clone() }));
        }
        if !is_case_only(source, name)
            && !source_keys.contains(&key)
            && is_taken(engine, &volume_id, &landing.wire()).await
        {
            return Err(Failure::Tool(TransferRefusal::AlreadyExists { name: name.clone() }));
        }
    }

    let expected = fingerprint(engine, &volume_id, &source_paths, &sources).await?;
    let mut intent = plan_reversibility(
        engine,
        PlannedWrite::Rename { forced: false },
        volume_id,
        sources,
        source_paths,
        None,
        ConflictResolution::Skip,
    )
    .await;
    intent.expected_sources = Some(expected);
    intent.cautions = cautions;
    intent.new_names = new_names;
    Ok(Planned::Ready(Box::new(intent)))
}

/// Whether only the letters' case (or Unicode form) of `source`'s own name changes: the same name
/// on most disks, so the item itself is what holds it.
fn is_case_only(source: &AppPathBuf, new_name: &str) -> bool {
    source
        .file_name()
        .is_some_and(|own| fold_name(&own.wire()) == fold_name(new_name))
}

/// Whether renaming `source` copies on its volume, so it runs as a move with progress. A volume
/// that can't say refuses: guessed as one call, the engine could still start a move nobody
/// follows.
async fn rename_copies(
    engine: &Operations,
    volume_id: &VolumeId,
    source: &AppPathBuf,
) -> Result<bool, Failure<TransferRefusal>> {
    // Resolved by path: an entry inside a zip is the archive's own, one call to start. A volume
    // that left is the rename's own refusal.
    let Some((volume, _)) = engine.resolve_source_volume(volume_id, Some(source)).await else {
        return Ok(false);
    };
    match volume.rename_work(source).await {
        Ok(work) => Ok(work == RenameWork::CopyThenDelete),
        Err(error) => Err(refused(MutationError::Volume { error })),
    }
}

/// One rename the volume does in one call: over when it answers.
async fn rename_in_one_call(
    host: &Host,
    engine: &Operations,
    call: &CallCtx,
    intent: &WriteIntent,
    source: &AppPathBuf,
    landing: &AppPathBuf,
    new_name: &str,
) -> Result<RenameAnswer, Failure<TransferRefusal>> {
    let operation_id = cmdr_operation_log::new_operation_id();
    let _credited = Credited::to(host, call, &operation_id);
    engine
        .rename_managed_as(
            operation_id.clone(),
            source.clone(),
            RenameTarget::edited_name(new_name.to_string()),
            false,
            intent.volume_id.clone(),
            call.initiator,
        )
        .await
        .map_err(refused)?;
    Ok(RenameAnswer::Renamed {
        from: intent.sources[0].path.clone(),
        to: landing.wire().into_owned(),
        operation_id,
        reversibility: intent.reversibility,
    })
}

/// The refusal a volume's answer to one rename becomes. A rename that timed out may have landed,
/// and a task that broke is the host's: those are no refusal.
fn refused(error: MutationError) -> Failure<TransferRefusal> {
    match error {
        // Out of reach is taken all the same, and another name is the one way on for an agent.
        MutationError::AlreadyExists { name } | MutationError::NameOutOfReach { name } => {
            Failure::Tool(TransferRefusal::AlreadyExists { name })
        }
        MutationError::NameNotAllowed { reason } => Failure::Tool(TransferRefusal::NameNotAllowed { reason }),
        MutationError::NotFound { path } => Failure::Tool(TransferRefusal::SourceUnavailable {
            path,
            state: SourceState::Gone,
        }),
        error @ (MutationError::TimedOut | MutationError::Unexpected { .. }) => Failure::internal(error),
        error => Failure::Tool(TransferRefusal::MutationRefused { error: Box::new(error) }),
    }
}

/// Start the renames, from what a person agreed to, else from a fresh plan.
async fn start(host: &Host, call: &CallCtx, request: &RenameRequest) -> Result<RenameAnswer, Failure<TransferRefusal>> {
    // A dry run answers a fresh plan and starts nothing, whatever a person agreed to.
    if request.dry_run == Some(true) {
        return Ok(match plan(host, request, &call.cancel).await? {
            Planned::Ready(intent) => RenameAnswer::DryRun { intent },
            Planned::Miss(miss) => RenameAnswer::Miss(miss),
        });
    }
    let seams = seams_over(host).await?;
    let engine = seams.engine;
    let kind = PlannedWrite::Rename { forced: false };
    let intent = match intent_to_run(call, kind, plan(host, request, &call.cancel)).await? {
        Ok(intent) => intent,
        Err(miss) => return Ok(RenameAnswer::Miss(miss)),
    };
    require_undoable_or_agreed(call, &intent)?;
    let Some(expected) = intent.expected_sources.clone() else {
        return Err(Failure::internal("the rename's intent lacks its sources' fingerprints"));
    };
    if intent.new_names.len() != intent.sources.len() {
        return Err(Failure::internal("the rename's intent lacks a name for each source"));
    }

    // Held to what was planned: the names and the gate again (a folder on a source's path may
    // have become a link while the question was up), and every source as it was.
    let source_paths: Vec<AppPathBuf> = intent
        .sources
        .iter()
        .map(|place| app_path(&place.path, "renames"))
        .collect::<Result<_, _>>()?;
    let landings = landings_of(&source_paths, &intent.new_names)?;
    let cautions = gated(&seams, &intent.sources, &landings, &call.cancel).await?;
    held_to_the_yes(call, &intent, cautions).map_err(Failure::Tool)?;
    hold_sources(engine, &intent, &source_paths).await?;

    let volume_id = intent.volume_id.clone();
    if let ([source], [landing], [new_name]) = (&source_paths[..], &landings[..], &intent.new_names[..]) {
        let copies = rename_copies(engine, &volume_id, source).await?;
        // The move this one starts would only skip a name taken since the plan: refused now, as
        // the one-call rename refuses it.
        if copies && !is_case_only(source, new_name) && is_taken(engine, &volume_id, &landing.wire()).await {
            return Err(Failure::Tool(TransferRefusal::AlreadyExists { name: new_name.clone() }));
        }
        if !copies {
            return rename_in_one_call(host, engine, call, &intent, source, landing, new_name).await;
        }
    }

    let rows: Vec<BulkRenameRow> = source_paths
        .iter()
        .zip(&landings)
        .enumerate()
        .map(|(index, (source, landing))| {
            let expected_fingerprint = expected
                .fingerprint_of(source)
                .cloned()
                .ok_or_else(|| Failure::internal("a rename's source lacks its fingerprint"))?;
            Ok(BulkRenameRow {
                row_id: index.to_string(),
                source: source.clone(),
                destination: landing.clone(),
                expected_fingerprint,
            })
        })
        .collect::<Result<_, Failure<TransferRefusal>>>()?;
    let renames = rows.len();
    let sink = engine
        .host()
        .operation_sink()
        .ok_or(Failure::Unavailable("operationSink"))?;
    // Where the renames run as a move (one of them copies), nobody is there to ask: it answers
    // as an agent's move does. A taken name keeps its owner, the batch executor's rule too.
    let answers = answers_for(ClashAnswer::Skip, &intent, call.agreed().is_some());
    let started = engine
        .start_renames(sink, volume_id, rows, call.initiator, Some(answers))
        .await
        .map_err(|error| match error {
            RenameStartError::Engine { error } => {
                Failure::Tool(TransferRefusal::EngineRefused { error: Box::new(error) })
            }
            other => Failure::internal(other),
        })?;
    let operation_id = Credited::started_as(host, call, started.operation.operation_id);
    Ok(RenameAnswer::Started {
        renames,
        operation_id,
        swaps_left_out: started.swaps_left_out,
        reversibility: intent.reversibility,
    })
}

/// The tool: renames over the transfer layer's rules.
struct RenameItems;

impl Tool for RenameItems {
    type Request = RenameRequest;
    type Answer = RenameAnswer;
    type Refusal = TransferRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: RenameRequest,
    ) -> Result<RenameAnswer, Failure<TransferRefusal>> {
        start(host, call, &request).await
    }

    fn shape(answer: RenameAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// `rename`: new names for items, by path, gated and planned first, credited to the caller.
pub async fn rename_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<RenameItems>(host, ctx, params).await
}

/// Plan renames from a call's params, for the host's ask: the intent a person is shown and agrees
/// to. `Ok(None)` is an item that couldn't be placed, which the call itself answers.
pub async fn plan_rename(
    host: &Host,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<RenameRequest>(params)?;
    match plan(host, &request, cancel).await {
        Ok(Planned::Ready(intent)) => Ok(Some(*intent)),
        Ok(Planned::Miss(_)) => Ok(None),
        Err(failure) => Err(failure_for::<RenameRequest, _>(failure, params)),
    }
}

#[cfg(test)]
mod tests;
