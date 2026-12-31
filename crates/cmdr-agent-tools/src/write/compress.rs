//! `compress`: items become a NEW archive (`.zip` or `.7z`), by path, with no pane or dialog.
//!
//! Over the transfer layer's rules (`start_from.rs`, `gate.rs`): a compress READS its sources in
//! place and WRITES one new file, so
//!
//! - **every source passes the gate** (`check_sources`: a read by another name, links followed),
//!   and each entry INSIDE a folder is judged where it sits by the engine's leave-out
//!   (`ContentGate::sits_in`), so an archive never carries what the gate would have refused: a
//!   `.ssh` or a `.env` stays out and is counted (`operation_status` `outcome.leftOut`);
//! - **the archive's own path is gated** (`check_new_path`) and held to the place it was planned
//!   at (`hold_destination`), like a transfer's destination;
//! - **an archive that's already there refuses `destinationExists`**, at the plan and again at the
//!   start: replacing one ends undo (the old bytes are gone), and a race-born one (created between
//!   the plan and the engine's own look) refuses in the engine under `requires_rollbackable`.
//!
//! The engine's compress binds no sources of its own, so the start re-reads each (`hold_sources`):
//! one that changed after the person's yes refuses `sourceChanged`.

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::archive_format::{ArchiveFormat, format_for_name};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{ConflictResolution, PlannedWrite, Reversibility, StartAnswers, VolumeCopyConfig};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::gate::{check_agent_name, check_new_path, check_sources, hold_destination, identity_of};
use super::intent::{ReversibilityView, plan as plan_reversibility};
use super::place::{PlacedMiss, Side, app_path, leaf_of, place, volume_id_of};
use super::start_from::require_undoable_or_agreed;
use super::transfer::{
    MAX_SOURCES, Planned, Seams, fingerprint, hold_sources, intent_to_run, is_taken, place_the_sources, seams_for,
};
use super::transfer_refusal::TransferRefusal;
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{Credited, Host};
use crate::json::{self, decode_request, failure_for, wire};
use crate::path_fields::{WriteSourceText, WriteTargetText};
use crate::place::{Location, LocationInput};
use crate::tool::{Failure, Tool};

/// Which archive a compress writes.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    /// A zip archive.
    #[serde(rename = "zip")]
    Zip,
    /// A 7z archive.
    #[serde(rename = "7z")]
    SevenZ,
}

impl ArchiveKind {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::SevenZ => ".7z",
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
        }
    }
}

/// `compress`'s request: items on one volume into one new archive.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CompressRequest {
    /// The items to compress: absolute or ~-relative paths, all on one volume.
    #[schemars(length(min = 1, max = MAX_SOURCES))]
    pub(crate) paths: Vec<WriteSourceText>,
    /// From list_volumes or a result's location; omit for paths on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// The new archive's own path (ending in .zip or .7z), not a folder. Nothing may be there yet.
    pub(crate) destination: WriteTargetText,
    /// The archive's volume, when it isn't the sources' own.
    pub(crate) destination_volume_id: Option<String>,
    /// zip or 7z. Needed only when destination has no .zip or .7z ending: it adds one.
    pub(crate) format: Option<ArchiveKind>,
    /// true answers where the archive would land and what would stay out, and writes nothing.
    pub(crate) dry_run: Option<bool>,
}

/// What a compress call did.
pub(crate) enum CompressAnswer {
    /// The engine accepted it: follow `operation_id`.
    Started {
        archive: Location,
        format: ArchiveKind,
        operation_id: OperationId,
        sources: usize,
        reversibility: Reversibility,
    },
    /// `dryRun`: the plan, and nothing else happened.
    DryRun {
        intent: Box<WriteIntent>,
        format: ArchiveKind,
    },
    /// An end couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// A compress's wire answer.
fn shape(answer: CompressAnswer) -> Value {
    match answer {
        CompressAnswer::Miss(miss) => wire(&*miss),
        CompressAnswer::Started {
            archive,
            format,
            operation_id,
            sources,
            reversibility,
        } => wire(&json!({
            "started": "compress",
            "archive": archive,
            "format": format.token(),
            "operationId": operation_id.as_str(),
            "sources": sources,
            "reversibility": ReversibilityView::from(reversibility),
        })),
        CompressAnswer::DryRun { intent, format } => wire(&json!({
            "dryRun": true,
            "wouldCompress": intent.sources.iter().map(|place| json!({
                "path": place.path,
                "name": leaf_of(&place.path),
            })).collect::<Vec<_>>(),
            "archive": intent.destination,
            "format": format.token(),
            "reversibility": ReversibilityView::from(intent.reversibility),
        })),
    }
}

/// The archive's path as written, and which kind it is. A name ending in `.zip` or `.7z` is that
/// kind (a `format` that disagrees is the caller's mistake); a name with neither takes the
/// `format`'s ending. Any other archive or document ending (a `.tar.gz`, a `.docx`) isn't one this
/// writes.
fn archive_path(path: &str, format: Option<ArchiveKind>) -> Result<(String, ArchiveKind), Failure<TransferRefusal>> {
    let named = match format_for_name(leaf_of(path)) {
        Some(ArchiveFormat::Zip) => Some(ArchiveKind::Zip),
        Some(ArchiveFormat::SevenZ) => Some(ArchiveKind::SevenZ),
        Some(_) => {
            return Err(Failure::InvalidParam {
                field: "destination",
                takes: Some("a path ending in .zip or .7z"),
            });
        }
        None => None,
    };
    match (named, format) {
        (Some(kind), Some(asked)) if kind != asked => Err(Failure::InvalidParam {
            field: "format",
            takes: Some("the kind the destination's ending names, or none"),
        }),
        (Some(kind), _) => Ok((path.to_string(), kind)),
        (None, Some(kind)) => Ok((format!("{path}{}", kind.extension()), kind)),
        (None, None) => Err(Failure::InvalidParam {
            field: "destination",
            takes: Some("a path ending in .zip or .7z, or a format"),
        }),
    }
}

/// Plan the compress: place both ends, gate every source and the archive's own path, check nothing
/// is there, fingerprint the sources, and ask the engine about undo.
pub(crate) async fn plan(
    host: &Host,
    request: &CompressRequest,
    cancel: &CancellationToken,
) -> Result<(Planned, ArchiveKind), Failure<TransferRefusal>> {
    let Seams { engine, gate, facts } = seams_for(host, &request.paths, MAX_SOURCES).await?;
    if cancel.is_cancelled() {
        return Err(Failure::internal("the call was stopped"));
    }
    let (_, kind) = archive_path(&request.destination.0, request.format)?;
    let miss = |miss| Ok((Planned::Miss(miss), kind));

    let placed = place(
        &facts,
        &LocationInput {
            volume_id: volume_id_of(request.destination_volume_id.clone()),
            path: request.destination.0.clone(),
        },
        Side::Destination,
    );
    let mut destination = match placed {
        Ok(placed) => placed.location,
        Err(placed_miss) => return miss(placed_miss),
    };
    // The placed path may be spelled another way than the text; the ending is added to it.
    let (path, kind) = archive_path(&destination.path, request.format)?;
    destination.path = path;
    let paths = request.paths.iter().map(|path| path.0.as_str());
    let (volume_id, sources, source_paths) =
        match place_the_sources(&facts, volume_id_of(request.volume_id.clone()).as_ref(), paths)? {
            Ok(placed) => placed,
            Err(placed_miss) => return miss(placed_miss),
        };

    // The archive's own name is chosen by the agent, so it's one plain name; it can't sit inside
    // what it compresses (it would try to hold itself).
    let archive = app_path::<TransferRefusal>(&destination.path, "destination")?;
    check_agent_name(leaf_of(&destination.path)).map_err(Failure::Tool)?;
    if source_paths.iter().any(|source| archive.starts_with(source)) {
        return Err(Failure::InvalidParam {
            field: "destination",
            takes: Some("a path outside the items it compresses"),
        });
    }

    // The sensitive gate, before anything is read or fingerprinted: every source (a read by
    // another name), then the place the archive is written (❌ before saying whether it exists).
    check_sources(&**gate, &sources).await.map_err(Failure::Tool)?;
    check_new_path(&**gate, &destination.path)
        .await
        .map_err(Failure::Tool)?;
    let identity = identity_of(&**gate, &destination).await.map_err(Failure::Tool)?;
    if is_taken(engine, &destination.volume_id, &destination.path).await {
        return Err(Failure::Tool(TransferRefusal::DestinationExists {
            path: destination.path.clone(),
        }));
    }

    let expected = fingerprint(engine, &volume_id, &source_paths, &sources).await?;
    let mut intent = plan_reversibility(
        engine,
        PlannedWrite::Compress,
        volume_id,
        sources,
        source_paths,
        Some(destination),
        ConflictResolution::Skip,
    )
    .await;
    intent.destination_identity = Some(identity);
    intent.expected_sources = Some(expected);
    Ok((Planned::Ready(Box::new(intent)), kind))
}

/// Start the compress, from what a person agreed to, else from a fresh plan.
async fn start(
    host: &Host,
    call: &CallCtx,
    request: &CompressRequest,
) -> Result<CompressAnswer, Failure<TransferRefusal>> {
    // A dry run answers a fresh plan and starts nothing, whatever a person agreed to.
    if request.dry_run == Some(true) {
        return Ok(match plan(host, request, &call.cancel).await? {
            (Planned::Ready(intent), format) => CompressAnswer::DryRun { intent, format },
            (Planned::Miss(miss), _) => CompressAnswer::Miss(miss),
        });
    }
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;
    let replan = async { plan(host, request, &call.cancel).await.map(|(planned, _)| planned) };
    let intent = match intent_to_run(call, PlannedWrite::Compress, replan).await? {
        Ok(intent) => intent,
        Err(miss) => return Ok(CompressAnswer::Miss(miss)),
    };
    require_undoable_or_agreed(call, &intent)?;
    let (Some(archive), Some(planned_identity)) = (intent.destination.clone(), intent.destination_identity.clone())
    else {
        return Err(Failure::internal("the compress's intent lacks its archive or sources"));
    };
    let (_, format) = archive_path(&archive.path, None)?;

    // Held to what was planned: the gate over every end again (a folder on a source's path may
    // have become a link meanwhile), the archive's place where it was, nothing there now, and
    // every source as it was.
    let source_paths: Vec<AppPathBuf> = intent
        .sources
        .iter()
        .map(|place| app_path(&place.path, "paths"))
        .collect::<Result<_, _>>()?;
    check_sources(&**gate, &intent.sources).await.map_err(Failure::Tool)?;
    check_new_path(&**gate, &archive.path).await.map_err(Failure::Tool)?;
    // An archive born since reads as taken first (the place's node changed too, but this says why).
    if is_taken(engine, &archive.volume_id, &archive.path).await {
        return Err(Failure::Tool(TransferRefusal::DestinationExists { path: archive.path }));
    }
    hold_destination(&**gate, &archive, &planned_identity)
        .await
        .map_err(Failure::Tool)?;
    hold_sources(engine, &intent, &source_paths).await?;

    let sink = engine
        .host()
        .operation_sink()
        .ok_or(Failure::Unavailable("operationSink"))?;
    // The engine skips a clash and leaves protected entries out; and when the plan said undo can
    // reverse ALL of it, it refuses (before writing a byte) an archive that appeared since.
    let config = VolumeCopyConfig {
        answers: Some(StartAnswers {
            requires_rollbackable: matches!(intent.reversibility, Reversibility::FullyRollbackable),
            ..StartAnswers::skipping_clashes()
        }),
        ..VolumeCopyConfig::default()
    };
    let sources = source_paths.len();
    let started = engine
        .start_volume_compress(
            sink,
            intent.volume_id.clone(),
            source_paths,
            archive.volume_id.clone(),
            archive.path.clone(),
            config,
            None,
            call.initiator,
        )
        .await
        .map_err(|error| Failure::Tool(TransferRefusal::EngineRefused { error: Box::new(error) }))?;
    let operation_id = Credited::started_as(host, call, started.operation_id);
    Ok(CompressAnswer::Started {
        archive,
        format,
        operation_id,
        sources,
        reversibility: intent.reversibility,
    })
}

/// The tool: a compress over the transfer layer's rules.
struct CompressItems;

impl Tool for CompressItems {
    type Request = CompressRequest;
    type Answer = CompressAnswer;
    type Refusal = TransferRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: CompressRequest,
    ) -> Result<CompressAnswer, Failure<TransferRefusal>> {
        start(host, call, &request).await
    }

    fn shape(answer: CompressAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// `compress`: a new archive of items, by path, gated and planned first, credited to the caller.
pub async fn compress_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<CompressItems>(host, ctx, params).await
}

/// Plan a compress from a call's params, for the host's ask: the intent a person is shown and agrees
/// to. `Ok(None)` is an end that couldn't be placed, which the call itself answers.
pub async fn plan_compress(
    host: &Host,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<CompressRequest>(params)?;
    match plan(host, &request, cancel).await {
        Ok((Planned::Ready(intent), _)) => Ok(Some(*intent)),
        Ok((Planned::Miss(_), _)) => Ok(None),
        Err(failure) => Err(failure_for::<CompressRequest, _>(failure, params)),
    }
}

#[cfg(test)]
mod tests;
