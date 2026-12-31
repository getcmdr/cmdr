//! `extract_archive`: the entries of an archive (or of a folder inside one) land in a folder, by
//! path, with no pane or dialog.
//!
//! **An extract is a copy whose sources are the archive's top-level entries.** The tool lists them
//! (`ArchiveVolume::top_level`, which the window's own extract reads too), refuses what no agent
//! can do (an encrypted entry has no password path; an archive past the limits), and hands the
//! rest to the transfer layer (`transfer.rs`) as an ordinary copy: every landing runs the
//! sensitive gate, the person's scoped yes, and the engine's per-entry leave-out, exactly like
//! `copy`. Nothing here decides what's safe to land, so no archive can talk its way around
//! the gate:
//!
//! - **A hostile name never reaches the engine**: the archive reader's sanitizer drops `../`
//!   members and over-deep names, and an absolute name reads as relative, so it lands INSIDE the
//!   destination. What the reader left out is counted in the answer (`ArchiveIndex::unlisted_files`,
//!   the count the window says too).
//! - **A top-level name is gated at its landing** (`.ssh` into `~` refuses `writeProtected`); a
//!   deeper one is judged by the engine where it lands, left out and counted (`leftOut`).
//! - **A bomb is judged from its directory before a byte lands** (`shape.rs`): an extreme ratio,
//!   a nested archive made of repetition, or overlapping entries refuse `looksLikeBomb`. `force`
//!   skips that and the limits, and nothing else: the gate, the scoped yes, and the stop at the
//!   destination's free space (less the margin) all still run.
//! - **A link member is never followed**: the engine lands a link it can't keep as a link nowhere
//!   (`leftOut`, reason `link`).

mod shape;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use cmdr_archive::volume::TopLevel;
use cmdr_archive::{ArchiveIndex, ArchiveVolume};
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::volume::{RoutedKind, VolumeError};

use cmdr_operations::CarriedProtected;
use cmdr_operations::host::Grounds;

use self::shape::{Sign, Tally, human};
use super::gate::{check_new_path, check_sources};
use super::place::{PlacedMiss, Side, app_path, place, volume_facts, volume_id_of};
use super::terms::Terms;
use super::transfer::{OnConflict, Planned, TransferRequest, is_folder, plan_up_to, start_up_to};
use super::transfer_answer::{TransferAnswer, shape as shape_transfer};
use super::transfer_kind::TransferKind;
use super::transfer_refusal::{SourceState, TransferRefusal};
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::Host;
use crate::json::{decode_request, failure_for};
use crate::path_fields::{WriteSourceText, WriteTargetText};
use crate::place::LocationInput;
use crate::tool::{Failure, Tool, WireRefusal};

/// What a model hears about the files `archiveEntriesRejected` counts.
const REJECTED_NOTE: &str = "archiveEntriesRejected counts files anywhere in the archive that no folder can take: named with .. or nested too deep, or in a place another entry already has. They stay in the archive and extract nowhere, so tell the user to keep it.";

/// What one extract may hold. An agent past these asks the person to extract in Cmdr.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// Entries directly inside the place named (each is a source: gated, fingerprinted, listed
    /// in the question).
    pub(super) top_level: usize,
    /// Entries under it, folders included, the nesting a bomb hides in.
    pub(super) entries: usize,
    /// Uncompressed bytes under it, as the archive declares them.
    pub(super) bytes: u64,
    /// Room left free on the destination while it runs: the byte budget is clamped to the
    /// destination's free space minus this, so a source that declares no length can't fill the disk.
    pub(super) margin: u64,
    /// Declared bytes a bomb's ratio must reach to count (`shape::FLOOR`).
    pub(super) bomb_floor: u64,
}

impl Limits {
    /// What `force` lifts: every count and size limit. The margin stays, so the byte budget is
    /// still clamped to the destination's free space.
    fn forced(self) -> Self {
        Self {
            top_level: usize::MAX,
            entries: usize::MAX,
            bytes: u64::MAX,
            margin: self.margin,
            bomb_floor: self.bomb_floor,
        }
    }
}

/// The limits an agent's extract runs under.
pub(super) const LIMITS: Limits = Limits {
    top_level: 1_000,
    entries: 200_000,
    bytes: 100 * 1024 * 1024 * 1024,
    margin: 1024 * 1024 * 1024,
    bomb_floor: shape::FLOOR,
};

/// An extract's request: an archive (or a folder inside one) and the folder its entries land in.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExtractRequest {
    /// The archive (zip, tar, 7z, and the like) or a folder inside one: an absolute or ~-relative
    /// path, like `~/Downloads/photos.zip` or `~/Downloads/photos.zip/2026`.
    pub(crate) path: WriteSourceText,
    /// From list_volumes or a result's location; omit for a path on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// The folder the entries land in: an absolute or ~-relative path.
    pub(crate) destination: WriteTargetText,
    /// The destination's volume, when it isn't the archive's own.
    pub(crate) destination_volume_id: Option<String>,
    /// What a name already taken in the destination gets. Default skip.
    pub(crate) on_conflict: Option<OnConflict>,
    /// true answers what would happen (where each entry lands, what undo could reverse, any
    /// protected ground a person would be asked about) and starts nothing.
    pub(crate) dry_run: Option<bool>,
    /// true skips the zip-bomb check and the size and entry limits, for an archive you know is
    /// legit. It still stops before the destination's free space runs out, and a person still
    /// confirms. Default false.
    pub(crate) force: Option<bool>,
}

/// What only an extract refuses.
#[derive(Serialize, Debug)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum ExtractOnly {
    /// The path isn't an archive Cmdr opens, or a folder inside one.
    NotAnArchive { path: String },
    /// The path is a file inside an archive. Extract its folder, or copy the file out.
    NotAFolder { path: String },
    /// An entry (or the archive's own header) is password protected, and no agent supplies a
    /// password.
    Encrypted { path: String },
    /// The archive is damaged, in a format Cmdr can't read, or too large to open.
    ArchiveUnreadable { path: String },
    /// Nothing sits there to extract: an empty archive or folder, or an archive holding only what the
    /// reader left out, `archive_entries_rejected` files of it.
    EmptyArchive {
        path: String,
        archive_entries_rejected: usize,
    },
    /// More entries than one agent extract takes. `entries` is what was found (counting stops at
    /// the limit), `most` what an extract takes.
    TooManyEntries { path: String, entries: usize, most: usize },
    /// More bytes than one agent extract takes, as the archive declares them.
    TooLarge { path: String, most_bytes: u64 },
    /// The archive's directory has the shape of a decompression bomb: `sign` says which, and the
    /// sizes are what it declares. `force: true` extracts it anyway, up to the destination's free space.
    LooksLikeBomb {
        path: String,
        sign: Sign,
        declared_bytes: u64,
        packed_bytes: u64,
    },
}

/// What an extract refuses: its own, or the transfer layer's (the gate, the held destination, the
/// engine's), whose tokens mean what they mean for a copy.
#[derive(Serialize, Debug)]
#[serde(untagged)]
pub(crate) enum ExtractRefusal {
    Extract(ExtractOnly),
    Transfer(TransferRefusal),
}

impl WireRefusal for ExtractRefusal {
    fn message(&self) -> String {
        match self {
            Self::Transfer(refusal) => refusal.message(),
            Self::Extract(ExtractOnly::NotAnArchive { path }) => format!(
                "{path} isn't an archive Cmdr can open, or a folder inside one, so nothing happened. To copy plain files, use `copy`."
            ),
            Self::Extract(ExtractOnly::NotAFolder { path }) => format!(
                "{path} is a file inside an archive, not a folder, so nothing happened. Extract its folder, or copy the file out with `copy`."
            ),
            Self::Extract(ExtractOnly::Encrypted { path }) => format!(
                "Entries in {path} are password protected, and no agent can give a password, so nothing happened. Tell the user to extract it in Cmdr."
            ),
            Self::Extract(ExtractOnly::ArchiveUnreadable { path }) => format!(
                "Cmdr couldn't read {path} as an archive (it may be damaged, in an unsupported format, or too large), so nothing happened."
            ),
            Self::Extract(ExtractOnly::EmptyArchive {
                path,
                archive_entries_rejected: 0,
            }) => {
                format!("There is nothing to extract in {path}, so nothing happened.")
            }
            Self::Extract(ExtractOnly::EmptyArchive {
                path,
                archive_entries_rejected,
            }) => format!(
                "There is nothing Cmdr can extract in {path}, so nothing happened. But the archive isn't empty: {archive_entries_rejected} of its files can't be extracted. {REJECTED_NOTE}"
            ),
            Self::Extract(ExtractOnly::TooManyEntries { path, most, .. }) => format!(
                "{path}: it holds more entries than the limit of {most} for one agent extract, so nothing happened. Extract a folder inside it, call again with force: true, or tell the user to extract it in Cmdr."
            ),
            Self::Extract(ExtractOnly::TooLarge { path, .. }) => format!(
                "{path}: it declares more bytes than one agent extract takes, so nothing happened. Extract a folder inside it, call again with force: true, or tell the user to extract it in Cmdr."
            ),
            Self::Extract(ExtractOnly::LooksLikeBomb {
                sign,
                declared_bytes,
                packed_bytes,
                ..
            }) => {
                let why = match sign {
                    Sign::Overlap => "its entries overlap each other's bytes".to_string(),
                    Sign::NestedArchive => {
                        "it holds archives made of repetition, which unpack to more archives".to_string()
                    }
                    Sign::Ratio | Sign::EntryRatio => format!(
                        "it says {} unpacks to {} from {}",
                        if *sign == Sign::Ratio { "it" } else { "one entry" },
                        human(*declared_bytes),
                        human(*packed_bytes)
                    ),
                };
                format!(
                    "This archive looks like a zip bomb ({why}), so nothing happened. If you're sure it's legit, call again with force: true; even then it stops before the destination's free space runs out."
                )
            }
        }
    }

    fn every_variant() -> Vec<Self> {
        let path = String::new;
        let mut all = vec![
            Self::Extract(ExtractOnly::NotAnArchive { path: path() }),
            Self::Extract(ExtractOnly::NotAFolder { path: path() }),
            Self::Extract(ExtractOnly::Encrypted { path: path() }),
            Self::Extract(ExtractOnly::ArchiveUnreadable { path: path() }),
            Self::Extract(ExtractOnly::EmptyArchive {
                path: path(),
                archive_entries_rejected: 0,
            }),
            Self::Extract(ExtractOnly::TooManyEntries {
                path: path(),
                entries: 0,
                most: 0,
            }),
            Self::Extract(ExtractOnly::TooLarge {
                path: path(),
                most_bytes: 0,
            }),
            Self::Extract(ExtractOnly::LooksLikeBomb {
                path: path(),
                sign: Sign::Ratio,
                declared_bytes: 0,
                packed_bytes: 0,
            }),
        ];
        all.extend(TransferRefusal::every_variant().into_iter().map(Self::Transfer));
        all
    }
}

/// A transfer's failure as an extract's.
fn lift(failure: Failure<TransferRefusal>) -> Failure<ExtractRefusal> {
    match failure {
        Failure::Tool(refusal) => Failure::Tool(ExtractRefusal::Transfer(refusal)),
        Failure::InvalidParam { field, takes } => Failure::InvalidParam { field, takes },
        Failure::Unavailable(seam) => Failure::Unavailable(seam),
        Failure::Internal(message) => Failure::Internal(message),
    }
}

fn refuse<T>(only: ExtractOnly) -> Result<T, Failure<ExtractRefusal>> {
    Err(Failure::Tool(ExtractRefusal::Extract(only)))
}

/// What listing an archive found: the copy that extracts it, or a place that can't be placed.
pub(super) enum Listed {
    /// The extract as a copy of the entries, the terms it runs under, how many files the archive's
    /// reader left out, and how many top-level links stayed behind.
    Ready {
        request: Box<TransferRequest>,
        terms: Terms,
        rejected: usize,
        links: usize,
    },
    /// An end couldn't be placed: an answer, not a failure.
    Miss(Box<PlacedMiss>),
}

/// Read the archive and build the copy: place the archive and the destination, open it, refuse
/// what an agent can't extract, and name every top-level entry as a source.
pub(super) async fn list(
    host: &Host,
    request: &ExtractRequest,
    limits: Limits,
) -> Result<Listed, Failure<ExtractRefusal>> {
    let forced = request.force == Some(true);
    let limits = if forced { limits.forced() } else { limits };
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let facts = volume_facts(host).await?;
    let located = match place(
        &facts,
        &LocationInput {
            volume_id: volume_id_of(request.volume_id.clone()),
            path: request.path.0.clone(),
        },
        Side::Source,
    ) {
        Ok(placed) => placed.location,
        Err(miss) => return Ok(Listed::Miss(miss)),
    };
    // The gate runs on the archive's own path and the destination BEFORE anything is opened, so no
    // answer (a missing entry, an encrypted archive, a size) says what's inside an archive in
    // protected ground, and a hostile archive isn't parsed for a place nothing may land in.
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;
    check_sources(&**gate, std::slice::from_ref(&located))
        .await
        .map_err(|refusal| Failure::Tool(ExtractRefusal::Transfer(refusal)))?;
    let destination = match place(
        &facts,
        &LocationInput {
            volume_id: volume_id_of(request.destination_volume_id.clone()),
            path: request.destination.0.clone(),
        },
        Side::Destination,
    ) {
        Ok(placed) => placed.location,
        Err(miss) => return Ok(Listed::Miss(miss)),
    };
    check_new_path(&**gate, &destination.path)
        .await
        .map_err(|refusal| Failure::Tool(ExtractRefusal::Transfer(refusal)))?;
    let shown = located.path.clone();
    let at = app_path::<ExtractRefusal>(&shown, "path")?;

    // A path inside an archive routes to its volume whether or not the entry exists, so a probe one
    // name below `at` finds the archive serving `at` (the archive's own path reads as a file to
    // the engine's lexical gate), and a plain folder named `x.zip` routes nowhere.
    let probe = app_path::<ExtractRefusal>(&format!("{}/x", shown.trim_end_matches('/')), "path")?;
    let (volume, route) = engine
        .resolve_source_volume(&located.volume_id, Some(&probe))
        .await
        .ok_or(Failure::Unavailable("sourceVolume"))?;
    if !route.is_some_and(RoutedKind::is_archive) {
        return refuse(ExtractOnly::NotAnArchive { path: shown });
    }
    let archive = volume
        .as_any()
        .downcast_ref::<ArchiveVolume>()
        .ok_or_else(|| Failure::internal("an archive route served a volume that isn't an archive"))?;
    let index = archive.index().await.map_err(|error| match error {
        VolumeError::NeedsPassword { .. } => {
            Failure::Tool(ExtractRefusal::Extract(ExtractOnly::Encrypted { path: shown.clone() }))
        }
        VolumeError::NotFound(_) => Failure::Tool(ExtractRefusal::Transfer(TransferRefusal::SourceUnavailable {
            path: shown.clone(),
            state: SourceState::Gone,
        })),
        _ => Failure::Tool(ExtractRefusal::Extract(ExtractOnly::ArchiveUnreadable {
            path: shown.clone(),
        })),
    })?;
    let inner = at
        .strip_prefix(volume.root())
        .map(|inner| inner.wire().into_owned())
        .ok_or_else(|| Failure::internal("the archive serving a path isn't on its path"))?;
    match index.is_directory(&inner) {
        None => {
            return Err(Failure::Tool(ExtractRefusal::Transfer(
                TransferRefusal::SourceUnavailable {
                    path: shown,
                    state: SourceState::Gone,
                },
            )));
        }
        Some(false) => return refuse(ExtractOnly::NotAFolder { path: shown }),
        Some(true) => {}
    }
    survey(&index, &inner, &shown, limits, forced)?;

    let TopLevel { entries, links, .. } = archive.top_level(&at).await.map_err(|_| {
        Failure::Tool(ExtractRefusal::Extract(ExtractOnly::ArchiveUnreadable {
            path: shown.clone(),
        }))
    })?;
    if entries.is_empty() {
        return refuse(ExtractOnly::EmptyArchive {
            path: shown,
            archive_entries_rejected: index.unlisted_files(),
        });
    }
    // Each entry that would land in protected ground where a folder meets an existing folder, named
    // exactly, so a person's yes covers those and never the whole place.
    let mut landings = Vec::new();
    for entry in entries.iter().filter(|entry| entry.is_directory) {
        let Some(top) = entry
            .path
            .strip_prefix(volume.root())
            .map(|top| top.wire().into_owned())
        else {
            continue;
        };
        let landing = format!("{}/{}", destination.path.trim_end_matches('/'), entry.name.wire());
        if is_folder(engine, &destination.volume_id, &landing).await {
            landings.extend(protected_landings(&**gate, &index, &top, &landing)?);
        }
    }
    // The cap on what the streams may deliver: the limit, or what the destination has room for less
    // the margin. Read now, at the plan; a destination that reports no ceiling keeps the limit.
    let mut budget = limits.bytes;
    if let Ok(dest_at) = app_path::<ExtractRefusal>(&destination.path, "destination")
        && let Some((dest_volume, _)) = engine
            .resolve_source_volume(&destination.volume_id, Some(&dest_at))
            .await
        && let Ok(cmdr_fs::volume::SpaceInfo::Bounded { available_bytes, .. }) =
            dest_volume.get_space_info_at(&dest_at).await
    {
        budget = budget.min(available_bytes.saturating_sub(limits.margin));
    }
    Ok(Listed::Ready {
        terms: Terms {
            most_sources: limits.top_level,
            byte_budget: Some(budget),
            landings: Some(landings),
            is_extract: true,
            archive_links_left_out: links.len() as u64,
        },
        links: links.len(),
        request: Box::new(TransferRequest {
            paths: entries
                .iter()
                .map(|entry| WriteSourceText(entry.path.wire().into_owned()))
                .collect(),
            volume_id: Some(located.volume_id.to_string()),
            destination: WriteTargetText(request.destination.0.clone()),
            destination_volume_id: request.destination_volume_id.clone(),
            on_conflict: request.on_conflict,
            dry_run: request.dry_run,
        }),
        rejected: index.unlisted_files(),
    })
}

/// Every entry under the archive's folder `top` that would land in protected or autostart ground
/// under `landing` (the host's rules by name, as the engine judges each entry where it lands). A
/// place nobody can look at refuses the call: no question could say what it is.
fn protected_landings(
    gate: &dyn crate::host::ContentGate,
    index: &ArchiveIndex,
    top: &str,
    landing: &str,
) -> Result<Vec<CarriedProtected>, Failure<ExtractRefusal>> {
    let mut found = Vec::new();
    let mut folders = vec![top.to_string()];
    while let Some(folder) = folders.pop() {
        for node in index.list(&folder).unwrap_or_default() {
            let rel = node
                .path
                .strip_prefix(top)
                .unwrap_or(&node.path)
                .trim_start_matches('/');
            let text = format!("{landing}/{rel}");
            if let Ok(at) = app_path::<ExtractRefusal>(&text, "path") {
                let grounds = gate.lands_in(&at, node.is_dir);
                if grounds.is_unchecked() {
                    return Err(Failure::Tool(ExtractRefusal::Transfer(
                        TransferRefusal::WriteTargetUnchecked {
                            path: landing.to_string(),
                        },
                    )));
                }
                if grounds != Grounds::NONE {
                    found.push(CarriedProtected::LandsIn { path: text, grounds });
                }
            }
            if node.is_dir {
                folders.push(node.path);
            }
        }
    }
    Ok(found)
}

/// Walk what an extract would take: refuse an encrypted entry, a bomb's shape (unless `forced`), and
/// more entries or bytes than the limits. Reads the cached index the listing reads, so the two
/// never disagree.
fn survey(
    index: &ArchiveIndex,
    inner: &str,
    shown: &str,
    limits: Limits,
    forced: bool,
) -> Result<(), Failure<ExtractRefusal>> {
    let top = index.list(inner).map_or(0, |nodes| nodes.len());
    if top > limits.top_level {
        return refuse(ExtractOnly::TooManyEntries {
            path: shown.to_string(),
            entries: top,
            most: limits.top_level,
        });
    }
    let (mut entries, mut tally) = (0usize, Tally::default());
    let mut folders = vec![inner.to_string()];
    while let Some(folder) = folders.pop() {
        for node in index.list(&folder).unwrap_or_default() {
            if node.encrypted {
                return refuse(ExtractOnly::Encrypted {
                    path: shown.to_string(),
                });
            }
            entries += 1;
            if entries > limits.entries {
                return refuse(ExtractOnly::TooManyEntries {
                    path: shown.to_string(),
                    entries,
                    most: limits.entries,
                });
            }
            if node.is_dir {
                folders.push(node.path);
            } else {
                tally.add(
                    &node.name,
                    node.size.unwrap_or(0),
                    node.compressed_size.unwrap_or(0),
                    limits.bomb_floor,
                );
            }
        }
    }
    // A bomb's shape outranks the size limit: "100 GiB declared from 100 KB" is the useful answer.
    if !forced && let Some(verdict) = tally.judge(index, limits.bomb_floor) {
        return refuse(ExtractOnly::LooksLikeBomb {
            path: shown.to_string(),
            sign: verdict.sign,
            declared_bytes: verdict.unpacked,
            packed_bytes: verdict.packed,
        });
    }
    if tally.unpacked() > limits.bytes {
        return refuse(ExtractOnly::TooLarge {
            path: shown.to_string(),
            most_bytes: limits.bytes,
        });
    }
    Ok(())
}

/// What an extract answers: the copy's answer, and how many files the archive's reader left out.
pub(super) struct ExtractAnswer {
    answer: TransferAnswer,
    rejected: usize,
    links: usize,
}

/// The extract under `limits` (the cells run it under small ones).
pub(super) async fn extract_under(
    host: &Host,
    call: &CallCtx,
    request: &ExtractRequest,
    limits: Limits,
) -> Result<ExtractAnswer, Failure<ExtractRefusal>> {
    let (copy, terms, rejected, links) = match list(host, request, limits).await? {
        Listed::Ready {
            request,
            terms,
            rejected,
            links,
        } => (request, terms, rejected, links),
        Listed::Miss(miss) => {
            return Ok(ExtractAnswer {
                answer: TransferAnswer::Miss(miss),
                rejected: 0,
                links: 0,
            });
        }
    };
    let answer = start_up_to(host, call, TransferKind::Copy, &copy, &terms)
        .await
        .map_err(lift)?;
    Ok(ExtractAnswer {
        answer,
        rejected,
        links,
    })
}

/// The tool: a copy of an archive's entries over the transfer layer.
struct ExtractArchive;

impl Tool for ExtractArchive {
    type Request = ExtractRequest;
    type Answer = ExtractAnswer;
    type Refusal = ExtractRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: ExtractRequest,
    ) -> Result<ExtractAnswer, Failure<ExtractRefusal>> {
        extract_under(host, call, &request, LIMITS).await
    }

    fn shape(answer: ExtractAnswer, budget: usize) -> Value {
        let mut shaped = shape_transfer(answer.answer);
        if let Value::Object(map) = &mut shaped {
            // The archive picks how many names the plan lists and how long each is: fit them to
            // the budget (with the count past it) and cut a name that no filesystem would hold.
            if let Some(Value::Array(items)) = map.remove("wouldCopy") {
                let total = items.len();
                let items: Vec<Value> = items.into_iter().map(clip_names).collect();
                let fitted = crate::budget::fit_to_result_budget(items, budget / 2);
                map.insert("wouldExtract".into(), Value::Array(fitted.items));
                map.insert("wouldExtractTotal".into(), total.into());
                map.insert("wouldExtractTruncated".into(), fitted.truncated.into());
            }
            // An extract is a copy to the engine and the journal; to a model it's an extract.
            if map.contains_key("started") {
                map.insert("started".into(), "extract".into());
            }
            if answer.links > 0 && (map.contains_key("started") || map.contains_key("wouldExtract")) {
                map.insert("archiveLinksLeftOut".into(), answer.links.into());
            }
            if answer.rejected > 0 && (map.contains_key("started") || map.contains_key("wouldExtract")) {
                map.insert("archiveEntriesRejected".into(), answer.rejected.into());
                map.insert("archiveEntriesRejectedNote".into(), REJECTED_NOTE.into());
            }
        }
        shaped
    }
}

/// A name or path of an entry cut to what a model should read of text an archive chose.
fn clip_names(mut item: Value) -> Value {
    const MOST: usize = 200;
    if let Value::Object(map) = &mut item {
        for key in ["name", "path"] {
            if let Some(Value::String(text)) = map.get_mut(key)
                && text.chars().count() > MOST
            {
                *text = text.chars().take(MOST).collect::<String>() + "…";
            }
        }
    }
    item
}

/// `extract_archive`: extract an archive's entries into a folder, planned and gated first,
/// credited to the caller.
pub async fn extract_archive(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    crate::json::run::<ExtractArchive>(host, ctx, params).await
}

/// Plan an extract from a call's params, for the host's ask: the intent a person is shown and
/// agrees to. `Ok(None)` is an end that couldn't be placed, which the call itself answers.
pub async fn plan_extract(
    host: &Host,
    params: &Value,
    cancel: &CancellationToken,
) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<ExtractRequest>(params)?;
    let planned = async {
        match list(host, &request, LIMITS).await? {
            Listed::Miss(_) => Ok(None),
            Listed::Ready {
                request: copy, terms, ..
            } => {
                match plan_up_to(host, TransferKind::Copy, &copy, &terms, cancel)
                    .await
                    .map_err(lift)?
                {
                    Planned::Ready(intent) => Ok(Some(*intent)),
                    Planned::Miss(_) => Ok(None),
                }
            }
        }
    };
    planned
        .await
        .map_err(|failure: Failure<ExtractRefusal>| failure_for::<ExtractRequest, _>(failure, params))
}

#[cfg(test)]
mod tests;
