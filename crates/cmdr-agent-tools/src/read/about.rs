//! `about_item`: what one file or folder is, where it came from, what owns it, and what removing
//! it would mean. The facts "Tell me about this" shows, read through the host's card
//! ([`About`](crate::About)), then worded for a model.
//!
//! ❌ It never looks inside the item: contents stay `inspect_file`'s, behind its sensitive gate.
//! It reads xattrs, an `Info.plist`, a signature, and Spotlight with Cmdr's Full Disk Access,
//! which is why the app's table classes it `ReadContents`: an outside client off direct mode is
//! refused (`crates/cmdr-tools/DETAILS.md` § `about_item`).
//!
//! ❗ The answers are pinned byte for byte by the app's golden cells
//! (`apps/desktop/src-tauri/src/tool_cells/tests/about_item_golden_tests.rs`), key order included.

use std::collections::BTreeMap;

use cmdr_about::fact::FactKind;
use cmdr_about::model::ModelCard;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::{AboutLookup, Host};
use crate::json::{self, wire};
use crate::place::{Location, LocationInput, LocationMissResult};
use crate::tool::{Failure, NoRefusal, Tool};

/// `about_item`'s request. Its derived schema is the tool's input schema.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AboutItemRequest {
    /// Absolute or ~-relative file or folder.
    pub(crate) path: String,
    /// From list_volumes or a result's location; omit for a path on a connected volume.
    pub(crate) volume_id: Option<String>,
}

/// The `about_item` tool.
pub(crate) struct AboutItemTool;

/// What a call found: the card, or the location contract's miss (an answer, never a refusal).
pub(crate) enum AboutAnswer {
    /// The item's card.
    Card(Box<AboutLookup>),
    /// The place couldn't be described.
    Miss(Box<LocationMissResult>),
}

impl Tool for AboutItemTool {
    type Request = AboutItemRequest;
    type Answer = AboutAnswer;
    type Refusal = NoRefusal;

    async fn run(host: &Host, call: &CallCtx, request: AboutItemRequest) -> Result<AboutAnswer, Failure<NoRefusal>> {
        // `path` decodes as any string; an empty one names nothing, as a missing one doesn't.
        if request.path.is_empty() {
            return Err(Failure::InvalidParam {
                field: "path",
                takes: Some("a path to a file or folder"),
            });
        }
        let about = host.about().ok_or(Failure::Unavailable("aboutCard"))?;
        let place = LocationInput {
            // An empty `volumeId` counts as absent.
            volume_id: request.volume_id.filter(|id| !id.is_empty()),
            path: request.path,
        };
        Ok(match about.look_up(place, call.started, &call.cancel).await {
            Ok(lookup) => AboutAnswer::Card(Box::new(lookup)),
            Err(miss) => AboutAnswer::Miss(miss),
        })
    }

    fn shape(answer: AboutAnswer, _budget: usize) -> Value {
        match answer {
            AboutAnswer::Miss(miss) => wire(&miss),
            AboutAnswer::Card(lookup) => wire(&view(*lookup)),
        }
    }
}

/// What the tool answers, as a model reads it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AboutItemView {
    location: Location,
    /// Each row as `{ state, value }`: `known`, `unknown` with its reason, `notApplicable`, or
    /// `pending`.
    about: ModelCard,
    /// Where each row's answer comes from, so a model repeats an item's own claim as a claim.
    how_cmdr_knows: BTreeMap<FactKind, &'static str>,
    /// Rows that hadn't answered when Cmdr stopped waiting.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    still_gathering: Vec<FactKind>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<&'static str>,
}

const STILL_GATHERING: &str = "The rows in stillGathering hadn't answered when Cmdr stopped waiting: say Cmdr couldn't tell those yet, never that there's nothing.";
const REFUSED_IN_BACKGROUND: &str = "Cmdr started this turn itself, so it didn't ask the drive this item is on (refusedInBackground). The user can ask, and Cmdr will look then.";

fn view(lookup: AboutLookup) -> AboutItemView {
    let mut notes = Vec::new();
    if !lookup.still_out.is_empty() {
        notes.push(STILL_GATHERING);
    }
    if lookup.refused_in_background {
        notes.push(REFUSED_IN_BACKGROUND);
    }
    AboutItemView {
        location: lookup.location,
        about: lookup.card,
        how_cmdr_knows: lookup
            .rows
            .into_iter()
            .map(|kind| (kind, how_cmdr_knows(kind)))
            .collect(),
        still_gathering: lookup.still_out,
        notes,
    }
}

/// Where a row's answer comes from, in a model's words. Exhaustive, so a new row says where it
/// comes from before it can ship.
fn how_cmdr_knows(kind: FactKind) -> &'static str {
    match kind {
        FactKind::Identity => "The file system's own record.",
        FactKind::RealType => "Cmdr matched the first bytes against known formats.",
        FactKind::Bundle => "The app's Info.plist: what the app says about itself.",
        FactKind::Signature => {
            "The signature the item carries. Only checked: executableMatches means Cmdr compared the program to it; otherwise say it carries a signature from that signer."
        }
        FactKind::Download => {
            "What the downloading app wrote on the file. It travels with the file and anyone can write it: say it was recorded as downloaded from that site, never that it came from there."
        }
        FactKind::CmdrOperation => "Cmdr's own operation log, matched to this exact file on disk.",
        FactKind::LastOpened => "Spotlight's record. No record isn't never opened.",
        FactKind::DefaultApp => "The app the OS opens it with.",
        FactKind::Importance | FactKind::RecursiveSize | FactKind::FolderDigest | FactKind::AppData => {
            "Cmdr's drive index, as of its last scan."
        }
        FactKind::Owner => {
            "By type: byBundleId matched an app's id, byName only a folder name (say probably), installedBy an installer's receipt, homebrew Homebrew's folders, insideApp the app around it."
        }
        FactKind::Git => {
            "The git repository around it. notInStatus means git listed no change, not that it's committed."
        }
        FactKind::GitSnapshot => "The repository's history, as Cmdr's .git folder shows it.",
        FactKind::ImageContents => {
            "Cmdr's image index, from an on-device classifier and text recognition: taggedAs are labels, never a description of the scene, and recognizedText is whatever the picture shows."
        }
    }
}

/// `about_item`: what one file or folder is, where it came from, what owns it, what removing it
/// costs.
pub async fn about_item(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<AboutItemTool>(host, ctx, params).await
}

#[cfg(test)]
mod tests;
