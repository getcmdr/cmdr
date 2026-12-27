//! `tag_items`: set, flip, or clear macOS Finder color tags on files, by path.
//!
//! The host writes and journals the tags (the `Tags` seam), so one path serves the window's menu
//! and an agent; what landed is ONE `tag` operation credited to the call's initiator, which
//! `operations_rollback` undoes file by file. A file whose existing tags can't be read whole is
//! left alone and named, ❌ never written over: a write would drop tags nobody saw.

use cmdr_fs::volume::VolumeId;
use std::collections::BTreeMap;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operations::{ConflictResolution, PlannedWrite, Reversibility};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::intent::{ReversibilityView, plan};
use super::place::{PlacedMiss, Side, app_path, place, volume_facts, volume_id_of};
use crate::budget::fit_to_result_budget;
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{Credited, Host, TagAction, TagChange, TagColor, TagSkip, TagSkipReason, TagsWritten};
use crate::json::{self, decode_request, failure_for, wire};
use crate::path_fields::WriteSourceText;
use crate::place::{Location, LocationInput};
use crate::tool::{Failure, Tool, WireRefusal};

/// How many files a call may tag.
const MAX_PATHS: usize = 200;
/// How many skipped files an answer names before counting the rest, so a selection of unreadable
/// files can't flood the caller's context.
const MAX_SKIPS_NAMED: usize = 10;

// What `tag_items` does. (A plain comment: a doc comment on an enum would become its field's
// description on the wire.)
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionArg {
    /// make the colors exactly these (keeps colorless tags).
    Set,
    /// flip each color: on every file if any lacks it, else off every file.
    Toggle,
    /// remove every tag, colorless ones too.
    Clear,
}

// The seven Finder colors. (`grey` is accepted for `gray`.)
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ColorArg {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    #[serde(alias = "grey")]
    Gray,
}

impl ActionArg {
    fn seam(self) -> TagAction {
        match self {
            Self::Set => TagAction::Set,
            Self::Toggle => TagAction::Toggle,
            Self::Clear => TagAction::Clear,
        }
    }
}

impl ColorArg {
    fn seam(self) -> TagColor {
        match self {
            Self::Red => TagColor::Red,
            Self::Orange => TagColor::Orange,
            Self::Yellow => TagColor::Yellow,
            Self::Green => TagColor::Green,
            Self::Blue => TagColor::Blue,
            Self::Purple => TagColor::Purple,
            Self::Gray => TagColor::Gray,
        }
    }
}

fn action_token(action: TagAction) -> &'static str {
    match action {
        TagAction::Set => "set",
        TagAction::Toggle => "toggle",
        TagAction::Clear => "clear",
    }
}

fn color_token(color: TagColor) -> &'static str {
    match color {
        TagColor::Red => "red",
        TagColor::Orange => "orange",
        TagColor::Yellow => "yellow",
        TagColor::Green => "green",
        TagColor::Blue => "blue",
        TagColor::Purple => "purple",
        TagColor::Gray => "gray",
    }
}

/// `tag_items`' request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TagItemsRequest {
    /// The files to tag: absolute or ~-relative paths, all on one volume.
    #[schemars(length(min = 1, max = MAX_PATHS))]
    pub(crate) paths: Vec<WriteSourceText>,
    /// From list_volumes or a result's location; omit for paths on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// What to do to the tags.
    pub(crate) action: ActionArg,
    /// The Finder colors to set or flip (at least one). Leave out for clear.
    pub(crate) colors: Option<Vec<ColorArg>>,
    /// true answers which files it would tag and whether undo could reverse it, and changes
    /// nothing.
    pub(crate) dry_run: Option<bool>,
}

/// A file left alone, on the wire.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkippedFile {
    path: String,
    /// `unreadable` (the store refused, or nothing here stores tags) or `undecodable` (the value
    /// isn't a list of names Cmdr can write back whole).
    reason: &'static str,
}

impl From<&TagSkip> for SkippedFile {
    fn from(skip: &TagSkip) -> Self {
        Self {
            path: skip.path.clone(),
            reason: match skip.reason {
                TagSkipReason::Unreadable => "unreadable",
                TagSkipReason::Undecodable => "undecodable",
            },
        }
    }
}

/// The one volume a call's sources sit on, those sources, and their paths there. Sources on several volumes
/// refuse with `spans`, naming each volume's first few so the next call can be spelled out.
pub(super) fn sources_on_one_volume<R: WireRefusal>(
    groups: BTreeMap<VolumeId, Vec<Location>>,
    spans: impl FnOnce(Vec<SourceGroup>) -> R,
) -> Result<(VolumeId, Vec<Location>, Vec<AppPathBuf>), Failure<R>> {
    if groups.len() > 1 {
        return Err(Failure::Tool(spans(
            groups
                .into_iter()
                .map(|(volume_id, places)| SourceGroup {
                    volume_id,
                    count: places.len(),
                    first: places.into_iter().take(3).map(|place| place.path).collect(),
                })
                .collect(),
        )));
    }
    let (volume_id, sources) = groups.into_iter().next().ok_or(Failure::InvalidParam {
        field: "paths",
        takes: None,
    })?;
    let source_paths = sources
        .iter()
        .map(|place| app_path(&place.path, "paths"))
        .collect::<Result<_, _>>()?;
    Ok((volume_id, sources, source_paths))
}

/// The files on one volume, when a call's paths span several.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceGroup {
    pub(super) volume_id: VolumeId,
    pub(super) count: usize,
    /// The first few, so the next call can be spelled out.
    pub(super) first: Vec<String>,
}

/// What `tag_items` refuses.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum TagRefusal {
    /// The paths are on more than one volume. One call is one operation and one undo, so send a
    /// call per volume.
    SourcesSpanVolumes { groups: Vec<SourceGroup> },
    /// Not one file could be tagged: each was left alone (`skipped`, capped; `skippedTotal`).
    NothingTagged {
        skipped: Vec<SkippedFile>,
        skipped_total: usize,
    },
}

impl WireRefusal for TagRefusal {
    fn message(&self) -> String {
        match self {
            Self::SourcesSpanVolumes { groups } => format!(
                "These paths are on {} volumes. One call tags files on one volume: send a call per group in groups.",
                groups.len()
            ),
            Self::NothingTagged { skipped_total, .. } => format!(
                "Nothing was tagged: {} left alone, since their existing tags couldn't be read whole (see skipped).",
                cmdr_fs::pluralize::pluralize(*skipped_total as u64, "file")
            ),
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![
            Self::SourcesSpanVolumes { groups: Vec::new() },
            Self::NothingTagged {
                skipped: Vec::new(),
                skipped_total: 0,
            },
        ]
    }
}

/// What a call did.
pub(crate) enum TagAnswer {
    /// The change ran (it may have stopped partway: `written.stopped_at`).
    Tagged {
        action: TagAction,
        colors: Vec<TagColor>,
        written: TagsWritten,
        /// How many of the files weren't tagged, the one it stopped at and all after it.
        not_reached: usize,
        reversibility: Reversibility,
    },
    /// `dryRun`: the plan, and nothing changed.
    DryRun {
        action: TagAction,
        colors: Vec<TagColor>,
        intent: Box<WriteIntent>,
    },
    /// A path couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// Where a call's files are and whether undo could reverse the change, before a tag is written.
enum Planned {
    Ready(Box<WriteIntent>),
    /// A path couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// Places every path (one volume per call, since one call is one operation and one undo) and plans.
/// Reads only.
async fn plan_tags(
    host: &Host,
    paths: Vec<WriteSourceText>,
    asked_volume: Option<String>,
) -> Result<Planned, Failure<TagRefusal>> {
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let facts = volume_facts(host).await?;
    let mut groups: BTreeMap<VolumeId, Vec<Location>> = BTreeMap::new();
    for path in paths {
        let input = LocationInput {
            volume_id: volume_id_of(asked_volume.clone()),
            path: path.0,
        };
        match place(&facts, &input, Side::Source) {
            Ok(placed) => groups
                .entry(placed.location.volume_id.clone())
                .or_default()
                .push(placed.location),
            Err(miss) => return Ok(Planned::Miss(miss)),
        }
    }
    let (volume_id, sources, source_paths) =
        sources_on_one_volume(groups, |groups| TagRefusal::SourcesSpanVolumes { groups })?;
    let intent = plan(
        engine,
        PlannedWrite::Tag,
        volume_id,
        sources,
        source_paths,
        None,
        ConflictResolution::Skip,
    )
    .await;
    Ok(Planned::Ready(Box::new(intent)))
}

/// Plans a `tag_items` from a call's params: see [`plan_light_write`](super::plan_light_write).
pub(super) async fn plan_tag(host: &Host, params: &Value) -> Result<Option<WriteIntent>, ToolFailure> {
    let request = decode_request::<TagItemsRequest>(params)?;
    match plan_tags(host, request.paths, request.volume_id).await {
        Ok(Planned::Ready(intent)) => Ok(Some(*intent)),
        Ok(Planned::Miss(_)) => Ok(None),
        Err(failure) => Err(failure_for::<TagItemsRequest, _>(failure, params)),
    }
}

struct TagItemsTool;

impl Tool for TagItemsTool {
    type Request = TagItemsRequest;
    type Answer = TagAnswer;
    type Refusal = TagRefusal;

    async fn run(host: &Host, call: &CallCtx, request: TagItemsRequest) -> Result<TagAnswer, Failure<TagRefusal>> {
        // The schema says 1 to 200, and serde doesn't enforce it: count here, before a path is
        // placed or a file touched.
        if request.paths.is_empty() || request.paths.len() > MAX_PATHS {
            return Err(Failure::InvalidParam {
                field: "paths",
                takes: Some("1 to 200 paths"),
            });
        }
        let action = request.action.seam();
        let colors: Vec<TagColor> = request
            .colors
            .unwrap_or_default()
            .into_iter()
            .map(ColorArg::seam)
            .collect();
        match (action, colors.is_empty()) {
            (TagAction::Clear, false) => {
                return Err(Failure::InvalidParam {
                    field: "colors",
                    takes: Some("no colors for clear"),
                });
            }
            (TagAction::Set | TagAction::Toggle, true) => {
                return Err(Failure::InvalidParam {
                    field: "colors",
                    takes: Some("at least one color, for set and toggle"),
                });
            }
            _ => {}
        }
        let tags = host.tags().ok_or(Failure::Unavailable("tags"))?;
        let dry_run = request.dry_run.unwrap_or(false);
        let intent = match plan_tags(host, request.paths, request.volume_id).await? {
            Planned::Ready(intent) => intent,
            Planned::Miss(miss) => return Ok(TagAnswer::Miss(miss)),
        };
        if dry_run {
            return Ok(TagAnswer::DryRun { action, colors, intent });
        }

        let WriteIntent {
            volume_id,
            sources,
            reversibility,
            ..
        } = *intent;
        let paths: Vec<String> = sources.into_iter().map(|place| place.path).collect();
        let sent = paths.clone();
        let written = tags
            .write(TagChange {
                volume_id,
                paths,
                action,
                colors: colors.clone(),
                initiator: call.initiator,
            })
            .await;
        // In the order sent, so the count is exact; every file but the changed ones if the host
        // spells the one it stopped at another way.
        let not_reached = written.stopped_at.as_ref().map_or(0, |stopped| {
            let before = sent.iter().position(|path| path == stopped);
            sent.len()
                .saturating_sub(before.unwrap_or_else(|| usize::try_from(written.changed).unwrap_or(usize::MAX)))
        });
        if let Some(operation_id) = &written.operation_id {
            Credited::started(host, call, operation_id);
        }
        if written.changed == 0 && written.unchanged == 0 {
            // With an operation in the history, that write is in doubt (the share left in the middle of
            // it), so the answer below names where it stopped, ❌ never "nothing changed".
            if let Some(path) = written.stopped_at.as_ref().filter(|_| written.operation_id.is_none()) {
                return Err(Failure::Internal(format!(
                    "Couldn't write the tags on {path}, so nothing changed."
                )));
            }
            if !written.skipped.is_empty() {
                return Err(Failure::Tool(TagRefusal::NothingTagged {
                    skipped_total: written.skipped.len(),
                    skipped: written
                        .skipped
                        .iter()
                        .take(MAX_SKIPS_NAMED)
                        .map(SkippedFile::from)
                        .collect(),
                }));
            }
        }
        Ok(TagAnswer::Tagged {
            action,
            colors,
            written,
            not_reached,
            reversibility,
        })
    }

    fn shape(answer: TagAnswer, budget: usize) -> Value {
        match answer {
            TagAnswer::Miss(miss) => wire(&*miss),
            TagAnswer::Tagged {
                action,
                colors,
                written,
                not_reached,
                reversibility,
            } => {
                let mut out = serde_json::Map::new();
                out.insert("tagged".into(), json!(written.changed));
                if written.unchanged > 0 {
                    out.insert("alreadyAsAsked".into(), json!(written.unchanged));
                }
                out.insert("action".into(), json!(action_token(action)));
                out.insert(
                    "colors".into(),
                    json!(colors.iter().map(|c| color_token(*c)).collect::<Vec<_>>()),
                );
                if let Some(id) = &written.operation_id {
                    out.insert("operationId".into(), json!(id.as_str()));
                    out.insert("note".into(), json!("operations_rollback undoes it."));
                }
                if !written.skipped.is_empty() {
                    let named: Vec<SkippedFile> = written
                        .skipped
                        .iter()
                        .take(MAX_SKIPS_NAMED)
                        .map(SkippedFile::from)
                        .collect();
                    out.insert("skipped".into(), wire(&named));
                    out.insert("skippedTotal".into(), json!(written.skipped.len()));
                }
                if let Some(path) = &written.stopped_at {
                    // The files before it did change, and are journaled.
                    out.insert("stoppedAt".into(), json!(path));
                    out.insert("notTagged".into(), json!(not_reached));
                    out.insert(
                        "next".into(),
                        json!(format!(
                            "Not tagged: {}, stoppedAt and all you sent after it. Check that the volume answers, then send those again.",
                            cmdr_fs::pluralize::pluralize_grouped(not_reached as u64, "file")
                        )),
                    );
                }
                out.insert("reversibility".into(), wire(&ReversibilityView::from(reversibility)));
                Value::Object(out)
            }
            TagAnswer::DryRun { action, colors, intent } => {
                let fitted = fit_to_result_budget(intent.sources, budget);
                json!({
                    "dryRun": true,
                    "wouldTag": fitted.total,
                    "sources": fitted.items,
                    "returned": fitted.items.len(),
                    "truncated": fitted.truncated,
                    "action": action_token(action),
                    "colors": colors.iter().map(|c| color_token(*c)).collect::<Vec<_>>(),
                    "reversibility": ReversibilityView::from(intent.reversibility),
                })
            }
        }
    }
}

/// `tag_items`: Finder color tags on files, by path. `operations_rollback` undoes it.
pub async fn tag_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<TagItemsTool>(host, ctx, params).await
}

#[cfg(test)]
mod tests;
