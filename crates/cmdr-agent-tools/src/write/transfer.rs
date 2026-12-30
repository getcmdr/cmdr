//! The transfer layer: what a write that moves existing things (copy, move, and the tools after
//! them) plans, asks about, and starts from. `copy_items` (and `move_items` after it) calls [`plan`]
//! and [`start`] below.
//!
//! **A transfer is planned once and runs from that plan.** [`plan`] places every end on a live
//! volume, holds one source volume, runs the sensitive gate over every source and every place a
//! name lands, reads the destination's physical identity, fingerprints each source, and asks the
//! engine whether undo can reverse it. All of that is one [`WriteIntent`]. The host's ask shows
//! it to a person; [`start`] runs from it:
//!
//! - **What a person agreed to is what runs** (`CallCtx::agreed`). The start never re-derives an
//!   intent for a call a person was asked about, so the sources, destination, and policy are the
//!   ones on the dialog, whatever the params say now. With nobody asked (direct mode), the start
//!   plans from the params, then holds itself to that plan the same way.
//! - **The destination is held to where it was** (`gate::hold_destination`): the plan's second
//!   read and the start both read its real path, device, and inode again, and refuse a mismatch.
//! - **The sources are held to what they were** (`ExpectedSources`, in the intent): the engine
//!   leaves out a source that changed after the plan, at admission.
//! - The gate runs AGAIN at the start for every source and landing, since a folder on a source's
//!   path may have become a link while the question was up.
//! - **The answers are the engine's, never a question** (`StartAnswers`): a clash is skipped or
//!   kept as a second copy; protected entries inside a folder are left out and counted (a move
//!   that renames refuses instead); only the ground the question named is let through
//!   (`agreed`, place by place and kind by kind, never Cmdr's data); and when the plan said undo
//!   can reverse everything, the op runs `requires_rollbackable`.
//!
//! What the start can't close is the few milliseconds between its own re-read and the engine
//! opening the destination: no check outside the engine can hold a place open.

use cmdr_fs::volume::VolumeId;
use std::collections::BTreeMap;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_operations::host::Grounds;
use cmdr_operations::{
    AgreedGround, CarriedProtected, ClashAnswer, ConflictResolution, ExpectedSources, Operations, PlannedWrite,
    Reversibility, SourceFingerprint, SourceUnread, StartAnswers, VolumeCopyConfig,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::carried::carried_cautions;
use super::gate::{cautions_under, check_landing, check_leaving_sources, check_sources, hold_destination, identity_of};
use super::intent::plan as plan_reversibility;
use super::place::{PlacedMiss, Side, app_path, leaf_of, place, volume_facts, volume_id_of};
use super::start_from::refuse_known_irreversible;
use super::tag::sources_on_one_volume;
use super::transfer_answer::{Meets, TransferAnswer, shape};
use super::transfer_kind::TransferKind;
use super::transfer_refusal::{SourceState, TransferRefusal};
use crate::ctx::{CallCtx, Caution, Consent, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{ContentGate, Credited, Host, WriteTargetRefusal};
use crate::json::{decode_request, failure_for};
use crate::path_fields::{WriteSourceText, WriteTargetText};
use crate::place::{Location, LocationInput, VolumeFacts};
use crate::tool::Failure;

/// How many items one transfer may name.
pub(crate) const MAX_SOURCES: usize = 200;

/// What a name already taken at the destination gets. Never an overwrite: the engine can't yet set
/// an overwritten file aside for undo.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum OnConflict {
    /// leave the item where it is; the one already at the destination stays (the default).
    Skip,
    /// land it under a free " (1)" name beside the one already there.
    KeepBoth,
}

impl OnConflict {
    fn policy(self) -> ConflictResolution {
        match self {
            Self::Skip => ConflictResolution::Skip,
            Self::KeepBoth => ConflictResolution::Rename,
        }
    }
}

/// A transfer's request: sources on one volume, one destination folder.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TransferRequest {
    /// The items to transfer: absolute or ~-relative paths, all on one volume.
    #[schemars(length(min = 1, max = MAX_SOURCES))]
    pub(crate) paths: Vec<WriteSourceText>,
    /// From list_volumes or a result's location; omit for paths on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// The folder the items land in: an absolute or ~-relative path.
    pub(crate) destination: WriteTargetText,
    /// The destination's volume, when it isn't the sources' own.
    pub(crate) destination_volume_id: Option<String>,
    /// What a name already taken in the destination gets. Default skip.
    pub(crate) on_conflict: Option<OnConflict>,
    /// true answers what would happen (where each item lands, what undo could reverse, any
    /// protected ground a person would be asked about) and starts nothing.
    pub(crate) dry_run: Option<bool>,
}

/// What planning found.
pub(crate) enum Planned {
    /// Every end placed and every check passed.
    Ready(Box<WriteIntent>),
    /// An end couldn't be placed: an answer, not a failure.
    Miss(Box<PlacedMiss>),
}

/// Every source is an item inside a folder: a volume's root has no name, so nothing could judge
/// where it lands, and no write takes one.
pub(super) fn items_inside_a_folder<R>(source_paths: &[AppPathBuf]) -> Result<(), Failure<R>> {
    match source_paths.iter().any(|path| path.file_name().is_none()) {
        true => Err(Failure::InvalidParam {
            field: "paths",
            takes: Some("items inside a folder, never a volume's root"),
        }),
        false => Ok(()),
    }
}

/// Place every source path on a live volume, grouped by volume. A path that can't be placed is
/// the miss the call answers (an answer, not a failure).
pub(super) fn place_source_groups<'a>(
    facts: &VolumeFacts,
    volume_id: Option<&VolumeId>,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<VolumeId, Vec<Location>>, Box<PlacedMiss>> {
    let mut groups: BTreeMap<VolumeId, Vec<Location>> = BTreeMap::new();
    for path in paths {
        let input = LocationInput {
            volume_id: volume_id.cloned(),
            path: path.to_string(),
        };
        let placed = place(facts, &input, Side::Source)?;
        groups
            .entry(placed.location.volume_id.clone())
            .or_default()
            .push(placed.location);
    }
    Ok(groups)
}

/// What a transfer-family plan reads its world through: the engine, the sensitive gate, and the
/// volumes the host knows now.
pub(super) struct Seams<'a> {
    pub(super) engine: &'a Operations,
    pub(super) gate: &'a Arc<dyn ContentGate>,
    pub(super) facts: VolumeFacts,
}
/// The seams a plan of `paths` needs, after the one check on how many paths a call may name
/// (`most`: [`MAX_SOURCES`] for a caller who names them, a tool's own [`Terms::most_sources`]
/// for one that lists them itself).
pub(super) async fn seams_for<'a>(
    host: &'a Host,
    paths: &[WriteSourceText],
    most: usize,
) -> Result<Seams<'a>, Failure<TransferRefusal>> {
    if paths.is_empty() || paths.len() > most {
        return Err(Failure::InvalidParam {
            field: "paths",
            takes: Some("1 to 200 paths"),
        });
    }
    seams_over(host).await
}

/// [`seams_for`] without the count check, for a tool that names more than 200 items (a rename's rows
/// check their own limit).
pub(super) async fn seams_over(host: &Host) -> Result<Seams<'_>, Failure<TransferRefusal>> {
    Ok(Seams {
        engine: host.engine().ok_or(Failure::Unavailable("engine"))?,
        gate: host.content_gate().ok_or(Failure::Unavailable("contentGate"))?,
        facts: volume_facts(host).await?,
    })
}

/// A call's sources: the one volume they sit on, the places, and the app paths.
pub(super) type PlacedSources = (VolumeId, Vec<Location>, Vec<AppPathBuf>);

/// Place a call's sources, hold them to one volume (one call is one operation and one undo), and
/// refuse a volume's root. A path that can't be placed is the miss the call answers.
pub(super) fn place_the_sources<'a>(
    facts: &VolumeFacts,
    volume_id: Option<&VolumeId>,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<Result<PlacedSources, Box<PlacedMiss>>, Failure<TransferRefusal>> {
    let groups = match place_source_groups(facts, volume_id, paths) {
        Ok(groups) => groups,
        Err(miss) => return Ok(Err(miss)),
    };
    let placed = sources_on_one_volume(groups, |groups| TransferRefusal::SourcesSpanVolumes { groups })?;
    // A volume's root has no name to land under, so no landing could be judged for it.
    items_inside_a_folder(&placed.2)?;
    Ok(Ok(placed))
}

/// What a tool that names its sources itself (`extract_archive` lists an archive's entries) sets
/// beyond what a caller of `copy_items` can.
#[derive(Debug, Clone)]
pub(super) struct Terms {
    /// How many sources it may hold (a caller names at most [`MAX_SOURCES`]).
    pub(super) most_sources: usize,
    /// The most bytes the operation may read in all, counted on the streams as they are read.
    pub(super) byte_budget: Option<u64>,
    /// Each entry the tool judged at its landing where a folder meets an existing folder, so the
    /// question names exactly them and a yes covers exactly them, never the whole place. `None`
    /// for a tool that has no tree to walk: a merge is then a caution about the place.
    pub(super) landings: Option<Vec<CarriedProtected>>,
    /// The queue calls it an extract, ❌ not a copy.
    pub(super) is_extract: bool,
}

impl Terms {
    /// What `copy_items` and `move_items` run under.
    pub(super) fn copy() -> Self {
        Self {
            most_sources: MAX_SOURCES,
            byte_budget: None,
            landings: None,
            is_extract: false,
        }
    }
}

/// Plan a transfer: place, gate, hold, fingerprint, and ask the engine about undo.
pub(crate) async fn plan(
    host: &Host,
    kind: TransferKind,
    request: &TransferRequest,
    cancel: &CancellationToken,
) -> Result<Planned, Failure<TransferRefusal>> {
    plan_up_to(host, kind, request, &Terms::copy(), cancel).await
}

/// [`plan`] under a tool's own [`Terms`].
pub(super) async fn plan_up_to(
    host: &Host,
    kind: TransferKind,
    request: &TransferRequest,
    terms: &Terms,
    cancel: &CancellationToken,
) -> Result<Planned, Failure<TransferRefusal>> {
    let Seams { engine, gate, facts } = seams_for(host, &request.paths, terms.most_sources).await?;

    let destination = match place(
        &facts,
        &LocationInput {
            volume_id: volume_id_of(request.destination_volume_id.clone()),
            path: request.destination.0.clone(),
        },
        Side::Destination,
    ) {
        Ok(placed) => placed.location,
        Err(miss) => return Ok(Planned::Miss(miss)),
    };

    let (volume_id, sources, source_paths) = match place_the_sources(
        &facts,
        volume_id_of(request.volume_id.clone()).as_ref(),
        request.paths.iter().map(|path| path.0.as_str()),
    )? {
        Ok(placed) => placed,
        Err(miss) => return Ok(Planned::Miss(miss)),
    };

    // The sensitive gate, before anything is read or fingerprinted.
    check_sources(&**gate, &sources).await.map_err(Failure::Tool)?;
    let leaves = leaf_names(&source_paths);
    check_landing(&**gate, &destination, leaves.iter().map(String::as_str))
        .await
        .map_err(Failure::Tool)?;
    let identity = identity_of(&**gate, &destination).await.map_err(Failure::Tool)?;
    // A copy merges a folder into a same-named folder; an agent's move skips that clash except
    // between two volumes that aren't both local disks (`StartAnswers::skips_folder_merges`).
    let folders_merge = match kind {
        TransferKind::Copy => true,
        TransferKind::Move => {
            engine
                .move_merges_folders(&volume_id, &source_paths, &destination.volume_id, &destination.path)
                .await
        }
    };
    let merges_by_place = folders_merge && terms.landings.is_none();
    let mut cautions = cautions_of(engine, &**gate, kind, merges_by_place, &sources, &destination, &leaves).await?;
    // A move that renames carries every folder whole: the engine walks it, and every entry it
    // finds is a question for a person, ❌ never a silent carry. The yes then covers exactly them.
    let carried = match kind {
        TransferKind::Copy => terms.landings.clone().unwrap_or_default(),
        TransferKind::Move => engine
            .protected_a_move_carries(
                &volume_id,
                &source_paths,
                Some((&destination.volume_id, &destination.path)),
                cancel,
            )
            .await
            .map_err(|unchecked| Failure::Tool(TransferRefusal::SourceUnchecked { path: unchecked.path }))?,
    };
    for caution in carried_cautions(&**gate, &sources, Some(&destination), &carried)
        .await
        .map_err(Failure::Tool)?
    {
        if !cautions.contains(&caution) {
            cautions.push(caution);
        }
    }

    let expected = fingerprint(engine, &volume_id, &source_paths, &sources).await?;

    let policy = request.on_conflict.map_or(ConflictResolution::Skip, OnConflict::policy);
    let moving = (kind == TransferKind::Move).then(|| source_paths.clone());
    let mut intent = plan_reversibility(
        engine,
        kind.planned(),
        volume_id,
        sources,
        source_paths,
        Some(destination),
        policy,
    )
    .await;
    intent.destination_identity = Some(identity);
    intent.expected_sources = Some(expected);
    intent.cautions = cautions;
    intent.carried = carried;
    intent.folders_merge = folders_merge;
    // What a move that copies leaves whatever anyone agrees to, for the question and the answer
    // to say. Judged with the answers a yes would start it with: what the question asks to let
    // through goes, so it's ❌ never named as staying.
    if let (Some(moving), Some(destination)) = (moving, &intent.destination) {
        let answers = answers_for(clash_answer(policy)?, &intent, true);
        intent.leaves_behind = engine
            .a_move_leaves_behind(
                &intent.volume_id,
                &moving,
                (&destination.volume_id, &destination.path),
                &answers,
                cancel,
            )
            .await;
    }
    Ok(Planned::Ready(Box::new(intent)))
}

/// The ground a person agreed to, as the engine checks it: every place a caution named with its
/// kinds (a source above an anchored rule, an existing landing a folder merges into), and every
/// entry the plan's walk found, exactly (a caution about those names its item, never the whole
/// item's ground). Empty with nobody asked.
pub(super) fn agreed_ground(intent: &WriteIntent) -> AgreedGround {
    let mut agreed = AgreedGround::nothing();
    for caution in &intent.cautions {
        let (Caution::HoldsProtected {
            kinds, path, inside, ..
        }
        | Caution::LandsInProtected {
            kinds, path, inside, ..
        }) = caution;
        let (Some(place), None) = (app_path_text(path), inside) else {
            continue;
        };
        let grounds = grounds_of(kinds);
        match caution {
            Caution::HoldsProtected { .. } => agreed.carried.push((place, grounds)),
            Caution::LandsInProtected { .. } => agreed.landing.push((place, grounds)),
        }
    }
    for hit in &intent.carried {
        let Some(place) = app_path_text(hit.path()) else {
            continue;
        };
        match hit {
            CarriedProtected::Holds { grounds, .. } => agreed.carried.push((place, *grounds)),
            CarriedProtected::LandsIn { grounds, .. } => agreed.landing.push((place, *grounds)),
        }
    }
    agreed
}

fn app_path_text(text: &str) -> Option<AppPathBuf> {
    app_path::<TransferRefusal>(text, "paths").ok()
}

/// The engine's kinds for a caution's.
fn grounds_of(kinds: &[WriteTargetRefusal]) -> Grounds {
    kinds.iter().fold(Grounds::NONE, |all, kind| {
        all.with(match kind {
            WriteTargetRefusal::Autostart => Grounds {
                autostart: true,
                ..Grounds::NONE
            },
            WriteTargetRefusal::CmdrData => Grounds {
                cmdr_data: true,
                ..Grounds::NONE
            },
            WriteTargetRefusal::Unchecked => Grounds::NONE,
            WriteTargetRefusal::Credentials | WriteTargetRefusal::BrowserData | WriteTargetRefusal::MessageStore => {
                Grounds {
                    private: true,
                    ..Grounds::NONE
                }
            }
        })
    })
}

/// What a person must agree to knowingly: a source that MOVES takes the protected ground under it
/// along (its protection is where it sits), and any folder that lands where it merges into
/// protected or autostart ground (`Library` into `~` merges into `~/Library/LaunchAgents`).
/// A copy carries nothing along: the engine leaves protected entries out of it. A landing nothing
/// is at yet merges into nothing, so it's no caution: the engine still judges each entry where it
/// lands, and a start that finds one there since recomputes and refuses `needsPerson`.
async fn cautions_of(
    engine: &Operations,
    gate: &dyn ContentGate,
    kind: TransferKind,
    folders_merge: bool,
    sources: &[Location],
    destination: &Location,
    leaves: &[String],
) -> Result<Vec<Caution>, Failure<TransferRefusal>> {
    let mut cautions = Vec::new();
    if kind == TransferKind::Move {
        cautions = check_leaving_sources(gate, sources).await.map_err(Failure::Tool)?;
    }
    // A landing merges only where a source folder meets a folder already there, and only where
    // folders merge at all (an agent's move skips that clash on most routes).
    let folder = destination.path.trim_end_matches('/');
    let mut landings: Vec<String> = Vec::with_capacity(leaves.len());
    if folders_merge {
        for (source, leaf) in sources.iter().zip(leaves) {
            let landing = format!("{folder}/{leaf}");
            if is_folder(engine, &source.volume_id, &source.path).await
                && is_folder(engine, &destination.volume_id, &landing).await
            {
                landings.push(landing);
            }
        }
    }
    for caution in cautions_under(gate, Side::Destination, landings.iter().map(String::as_str))
        .await
        .map_err(Failure::Tool)?
    {
        if !cautions.contains(&caution) {
            cautions.push(caution);
        }
    }
    Ok(cautions)
}

/// Whether a folder is at `place` (app text) on `volume_id` now. A place that can't be read
/// counts as one: the stricter answer, since it can only add a question.
pub(super) async fn is_folder(engine: &Operations, volume_id: &VolumeId, place: &str) -> bool {
    let Ok(path) = app_path::<TransferRefusal>(place, "paths") else {
        return true;
    };
    match engine.resolve_source_volume(volume_id, Some(&path)).await {
        Some((volume, _)) => match volume.exists(&path).await {
            true => volume.is_directory(&path).await.unwrap_or(true),
            false => false,
        },
        None => true,
    }
}

/// Whether anything is at `place` (app text) on `volume_id` now. A place that can't be read counts
/// as taken: the stricter answer, since it can only add a skip to what the dry run says.
pub(super) async fn is_taken(engine: &Operations, volume_id: &VolumeId, place: &str) -> bool {
    let Ok(path) = app_path::<TransferRefusal>(place, "paths") else {
        return true;
    };
    match engine.resolve_source_volume(volume_id, Some(&path)).await {
        Some((volume, _)) => volume.exists(&path).await,
        None => true,
    }
}

/// Each top-level item's own name: what lands in the destination.
fn leaf_names(sources: &[AppPathBuf]) -> Vec<String> {
    sources
        .iter()
        .filter_map(|path| path.file_name().map(|name| name.wire().into_owned()))
        .collect()
}

/// What each source is right now, as the engine's binding reads it. A source that can't be read
/// refuses, ❌ never silently dropped: a transfer of nothing must not answer "started".
pub(super) async fn fingerprint(
    engine: &Operations,
    volume_id: &VolumeId,
    paths: &[AppPathBuf],
    places: &[Location],
) -> Result<ExpectedSources, Failure<TransferRefusal>> {
    let (volume, _route) = engine
        .resolve_source_volume(volume_id, paths.first().map(|path| &**path))
        .await
        .ok_or(Failure::Unavailable("sourceVolume"))?;
    let mut entries = Vec::with_capacity(paths.len());
    for (path, place) in paths.iter().zip(places) {
        match SourceFingerprint::read_on(volume.as_ref(), path).await {
            Ok(fingerprint) => entries.push((path.clone(), fingerprint)),
            Err(why) => {
                return Err(Failure::Tool(TransferRefusal::SourceUnavailable {
                    path: place.path.clone(),
                    state: match why {
                        SourceUnread::Gone => SourceState::Gone,
                        SourceUnread::Unreadable => SourceState::Unreadable,
                    },
                }));
            }
        }
    }
    Ok(ExpectedSources::new(entries))
}

/// Every source is still what the plan read (and what a person said yes to), for a start whose
/// engine call binds no sources of its own. A source gone or unreadable refuses
/// `sourceUnavailable`, one that changed refuses `sourceChanged`. The first changed one, in the
/// intent's order, is named.
pub(super) async fn hold_sources(
    engine: &Operations,
    intent: &WriteIntent,
    paths: &[AppPathBuf],
) -> Result<(), Failure<TransferRefusal>> {
    let Some(expected) = &intent.expected_sources else {
        return Err(Failure::internal("the write's intent lacks its sources' fingerprints"));
    };
    let now = fingerprint(engine, &intent.volume_id, paths, &intent.sources).await?;
    if now == *expected {
        return Ok(());
    }
    let changed = intent
        .sources
        .iter()
        .zip(paths)
        .find(|(_, path)| now.fingerprint_of(path) != expected.fingerprint_of(path))
        .map_or_else(|| intent.sources[0].path.clone(), |(place, _)| place.path.clone());
    Err(Failure::Tool(TransferRefusal::SourceChanged { path: changed }))
}

/// The clash answer an intent's policy runs as. A policy no agent start may use is the host's
/// break, never a quiet downgrade.
pub(super) fn clash_answer<R>(policy: ConflictResolution) -> Result<ClashAnswer, Failure<R>> {
    match policy {
        ConflictResolution::Skip => Ok(ClashAnswer::Skip),
        ConflictResolution::Rename => Ok(ClashAnswer::KeepBoth),
        other => Err(Failure::internal(format!(
            "an agent's transfer can't run with the {other:?} policy"
        ))),
    }
}

/// What the engine answers by itself: the clash answer; when the plan said undo can reverse ALL
/// of it, the promise to do nothing beyond undo (`requires_rollbackable`); and the ground a
/// person said yes to knowingly (`agreed`: each place and kind the question named, and each entry
/// the walk found; the engine lets nothing else through). With nobody asked, nothing. A transfer a
/// person agreed to with a
/// "not rollbackable" or "unknown" verdict showing runs without the promise.
pub(super) fn answers_for(on_clash: ClashAnswer, intent: &WriteIntent, agreed: bool) -> StartAnswers {
    StartAnswers {
        on_clash,
        requires_rollbackable: matches!(intent.reversibility, Reversibility::FullyRollbackable),
        agreed: match agreed {
            true => agreed_ground(intent),
            false => AgreedGround::nothing(),
        },
        // An agent's move skips a folder meeting a folder, as the plan's verdict assumed
        // (`intent::plan` asks `plan_reversibility` with the same bit).
        skips_folder_merges: true,
        byte_budget: None,
    }
}

/// The intent a start runs: what a person agreed to when they were asked (❌ never re-derived from
/// the params), else a fresh plan, or the miss the call answers. `planned` is the plan a start
/// without a yes would run, and a yes about another kind of write never runs as this one.
pub(super) async fn intent_to_run(
    call: &CallCtx,
    kind: PlannedWrite,
    planned: impl Future<Output = Result<Planned, Failure<TransferRefusal>>>,
) -> Result<Result<WriteIntent, Box<PlacedMiss>>, Failure<TransferRefusal>> {
    match &call.consent {
        Consent::Agreed(agreed) if agreed.kind == kind => Ok(Ok((**agreed).clone())),
        Consent::Agreed(_) | Consent::AgreedRollback { .. } => Err(Failure::internal(
            "the question the person answered was about another kind of write",
        )),
        Consent::NobodyToAsk | Consent::NotAsked => match planned.await? {
            // The ask found nothing to ask about (an end it couldn't place), and now every end
            // places: a person was never shown this, so it doesn't run.
            Planned::Ready(_) if matches!(call.consent, Consent::NotAsked) => {
                Err(Failure::Tool(TransferRefusal::ChangedWhileAsking))
            }
            Planned::Ready(intent) => Ok(Ok(*intent)),
            Planned::Miss(miss) => Ok(Err(miss)),
        },
    }
}

/// The yes holds: no caution the start finds now (`fresh`) is missing from what the question
/// showed, and an intent with cautions only runs with a person's yes behind it.
pub(super) fn held_to_the_yes(
    call: &CallCtx,
    intent: &WriteIntent,
    fresh: Vec<Caution>,
) -> Result<(), TransferRefusal> {
    let new_ground = fresh.iter().any(|caution| !intent.cautions.contains(caution));
    if new_ground || (!intent.cautions.is_empty() && call.agreed().is_none()) {
        let mut cautions = fresh;
        for caution in &intent.cautions {
            if !cautions.contains(caution) {
                cautions.push(caution.clone());
            }
        }
        return Err(TransferRefusal::NeedsPerson { cautions });
    }
    Ok(())
}

/// Start the transfer, from what a person agreed to when they were asked, else from a fresh plan.
pub(super) async fn start(
    host: &Host,
    call: &CallCtx,
    kind: TransferKind,
    request: &TransferRequest,
) -> Result<TransferAnswer, Failure<TransferRefusal>> {
    start_up_to(host, call, kind, request, &Terms::copy()).await
}

/// [`start`] under a tool's own [`Terms`] ([`plan_up_to`]).
pub(super) async fn start_up_to(
    host: &Host,
    call: &CallCtx,
    kind: TransferKind,
    request: &TransferRequest,
    terms: &Terms,
) -> Result<TransferAnswer, Failure<TransferRefusal>> {
    // A dry run answers a fresh plan and starts nothing, whatever a person agreed to.
    if request.dry_run == Some(true) {
        return Ok(match plan_up_to(host, kind, request, terms, &call.cancel).await? {
            Planned::Ready(intent) => {
                let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
                let destination = intent
                    .destination
                    .as_ref()
                    .ok_or_else(|| Failure::internal("the transfer's intent lacks its destination"))?;
                let folder = destination.path.trim_end_matches('/');
                let mut meets = Vec::with_capacity(intent.sources.len());
                for source in &intent.sources {
                    let landing = format!("{folder}/{}", leaf_of(&source.path));
                    meets.push(match is_taken(engine, &destination.volume_id, &landing).await {
                        false => Meets::Nothing,
                        true if intent.folders_merge
                            && is_folder(engine, &source.volume_id, &source.path).await
                            && is_folder(engine, &destination.volume_id, &landing).await =>
                        {
                            Meets::Folder
                        }
                        true => Meets::Taken,
                    });
                }
                TransferAnswer::DryRun { kind, intent, meets }
            }
            Planned::Miss(miss) => TransferAnswer::Miss(miss),
        });
    }
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;

    let intent = match intent_to_run(
        call,
        kind.planned(),
        plan_up_to(host, kind, request, terms, &call.cancel),
    )
    .await?
    {
        Ok(intent) => intent,
        Err(miss) => return Ok(TransferAnswer::Miss(miss)),
    };
    refuse_known_irreversible(call, &intent)?;
    let (Some(destination), Some(planned_identity), Some(expected)) = (
        intent.destination.clone(),
        intent.destination_identity.clone(),
        intent.expected_sources.clone(),
    ) else {
        return Err(Failure::internal(
            "the transfer's intent lacks its destination or sources",
        ));
    };

    // Held to what was planned: the gate over every end again (a folder on a source's path may
    // have become a link meanwhile), and the destination where it was.
    let source_paths: Vec<AppPathBuf> = intent
        .sources
        .iter()
        .map(|place| app_path(&place.path, "paths"))
        .collect::<Result<_, _>>()?;
    check_sources(&**gate, &intent.sources).await.map_err(Failure::Tool)?;
    let leaves = leaf_names(&source_paths);
    check_landing(&**gate, &destination, leaves.iter().map(String::as_str))
        .await
        .map_err(Failure::Tool)?;
    hold_destination(&**gate, &destination, &planned_identity)
        .await
        .map_err(Failure::Tool)?;
    // The yes covers the cautions the question showed, no more: ground that appeared since (a
    // link swapped in above a profile) is a new question, and with nobody asked there is no yes.
    // What a rename would carry isn't walked again here: the engine walks after admission and
    // refuses anything the yes didn't cover (`StartAnswers::agreed`).
    let cautions = cautions_of(
        engine,
        &**gate,
        kind,
        intent.folders_merge && terms.landings.is_none(),
        &intent.sources,
        &destination,
        &leaves,
    )
    .await?;
    held_to_the_yes(call, &intent, cautions).map_err(Failure::Tool)?;

    let sink = engine
        .host()
        .operation_sink()
        .ok_or(Failure::Unavailable("operationSink"))?;
    let mut answers = answers_for(clash_answer(intent.policy)?, &intent, call.agreed().is_some());
    answers.byte_budget = terms.byte_budget;
    let config = VolumeCopyConfig {
        answers: Some(answers),
        is_extract: terms.is_extract,
        ..VolumeCopyConfig::default()
    };
    let sources = source_paths.len();
    let started = match kind {
        TransferKind::Copy => {
            engine
                .start_volume_copy(
                    sink,
                    intent.volume_id.clone(),
                    source_paths,
                    destination.volume_id.clone(),
                    destination.path.clone(),
                    config,
                    call.initiator,
                    Some(expected),
                )
                .await
        }
        TransferKind::Move => {
            engine
                .start_volume_move(
                    sink,
                    intent.volume_id.clone(),
                    source_paths,
                    destination.volume_id.clone(),
                    destination.path.clone(),
                    config,
                    call.initiator,
                    Some(expected),
                )
                .await
        }
    }
    .map_err(|error| Failure::Tool(TransferRefusal::EngineRefused { error: Box::new(error) }))?;
    let operation_id = Credited::started_as(host, call, started.operation_id);
    Ok(TransferAnswer::Started {
        kind,
        operation_id,
        sources,
        reversibility: intent.reversibility,
        leaves_behind: intent.leaves_behind,
    })
}

/// Plan a transfer from a call's params, for the host's ask: the intent a person is shown and
/// agrees to. `Ok(None)` is an end that couldn't be placed, which the call itself answers (a miss
/// is an answer, and nobody is asked about it).
pub async fn plan_transfer(
    host: &Host,
    kind: TransferKind,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<TransferRequest>(params)?;
    match plan(host, kind, &request, cancel).await {
        Ok(Planned::Ready(intent)) => Ok(Some(*intent)),
        Ok(Planned::Miss(_)) => Ok(None),
        Err(failure) => Err(failure_for::<TransferRequest, _>(failure, params)),
    }
}

/// Start a transfer from a call's params and what a person agreed to (`CallCtx::agreed`).
pub async fn start_transfer(host: &Host, call: &CallCtx, kind: TransferKind, params: &Value) -> ToolAnswer {
    let request = decode_request::<TransferRequest>(params)?;
    match start(host, call, kind, &request).await {
        Ok(answer) => Ok(shape(answer)),
        Err(failure) => Err(failure_for::<TransferRequest, _>(failure, params)),
    }
}

#[cfg(test)]
pub(super) mod tests;
