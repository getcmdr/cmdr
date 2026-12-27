//! The `multi_rename` tool: the Multi-Rename Tool's (⌃M) settings over a pane's files, as a
//! dry-run preview or as a rename proposal the user reviews. ❌ It never renames anything.
//!
//! - **Every sheet knob is a param, and every one is optional**: the wire names are
//!   `MultiRenameSpec`'s own, so a field the sheet gains is a schema line here, not a mapping.
//!   Unset, a knob takes the sheet's blank value (`[N]` / `[E]`, nothing replaced, case as is).
//! - **The files are the pane's, resolved the way every pane tool does it**
//!   (`pane_target_paths`): `names`, else the selection, else a refusal.
//! - **The preview is the sheet's own** (`multi_rename::plan::preview_names`), against the
//!   folder's entries as the pane's listing holds them, so a row's status here is the status
//!   the sheet would show. A dry run pages it with `start` / `limit`.
//! - **Media fields (`[=exif.taken]`, `[=tag.artist]`) read through the sheet's own cache and
//!   loader** (`read_media`), inline: an open sheet's reads over the same folder are taken, the
//!   rest read before the preview, capped at `MAX_MEDIA_READS`, stopped if the call goes away.
//! - **`dryRun: false` stages the ready rows as ONE rename group** on the suggested-ops spine
//!   (`cmdr_suggested_ops::propose`), the same review surface Ask Cmdr's proposals use. The
//!   user approves or rejects it there; the bridge renames on approval, with its live drift
//!   check. Rows that aren't ready are left out and counted.

use crate::from_app::from_app;
use cmdr_fs::volume::VolumeId;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Runtime};

use super::{
    ToolError, ToolResult, fit_to_result_budget, flush_pane_state, pane_target_paths, refuse_without_selection,
    target_pane_state,
};
use crate::policy::{CallFacts, Caller, Refusal, ToolCtx, Verdict, admit, note_content_read};
use crate::read::inspect::Held;
use crate::refusal_tokens;
use crate::registry::Access;
use crate::resources::granted::GrantedViews;
use crate::sensitive::{GateStop, Protected, classify, note_refusal, path_gate_within, refuse_private_key_text};
use cmdr_agent_tools::ContentTool;
use cmdr_fs::app_path::app_text::read_on_volume;
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::validation::NameRules;
use cmdr_main_db::AgentDb;
use cmdr_main_db::proposals::{GroupIntent, NewGroup, NewRename, NewSweep, OpSnapshot};
use cmdr_media_meta::{MediaFacts, ReadError};
use cmdr_multi_rename::media::{FileJob, Loader, MediaRead, SessionMedia};
use cmdr_multi_rename::plan::{Compiled, MultiRenameSpec, NameEdits, NoMedia, PreviewRow, RowStatus, preview_names};
use cmdr_operation_log::types::Initiator;

use granted::{in_an_order_that_tells_nothing, loader_for, without_facts_outside, without_what_links_lead_to};

pub(crate) mod granted;

/// Rows a dry run returns when the caller doesn't say.
pub const DEFAULT_LIMIT: usize = 50;
/// The most rows one dry run returns, before the size cut.
pub const MAX_LIMIT: usize = 200;
/// The most renames one proposal carries. A pattern rename is reviewable by its rule and a
/// sample, unlike 10,000 hand-picked names, but past this the review list stops being one the
/// user can scroll with any sense of what's in it.
const MAX_PROPOSED_RENAMES: usize = 10_000;

/// The sheet's blank settings, the base every call's knobs are laid over.
fn blank_spec() -> Value {
    json!({
        "nameMask": "[N]",
        "extensionMask": "[E]",
        "search": "",
        "replace": "",
        "caseSensitive": false,
        "firstOnly": false,
        "includeExtension": false,
        "regex": false,
        "substitute": false,
        "case": "unchanged",
        "removeDiacritics": false,
        "greekToLatin": false,
        "normalizeUnicode": false,
    })
}

/// The spec knobs, which are exactly `MultiRenameSpec`'s camelCase fields.
fn spec_keys() -> Vec<String> {
    match blank_spec() {
        Value::Object(map) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Which rows a dry run pages through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFilter {
    All,
    Problems,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub spec: MultiRenameSpec,
    names: Option<Vec<String>>,
    pub dry_run: bool,
    pub start: usize,
    pub limit: usize,
    pub filter: RowFilter,
    rationale: Option<String>,
}

pub fn parse_request(params: &Value) -> Result<Request, ToolError> {
    let mut spec = blank_spec();
    if let (Value::Object(base), Value::Object(given)) = (&mut spec, params) {
        for key in spec_keys() {
            if let Some(value) = given.get(&key).filter(|v| !v.is_null()) {
                base.insert(key, value.clone());
            }
        }
    }
    let spec: MultiRenameSpec = serde_json::from_value(spec)
        .map_err(|e| ToolError::invalid_params(format!("A rename setting has the wrong type: {e}")))?;

    let names = match params.get("names") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| ToolError::invalid_params("'names' must be an array of filenames"))?,
        ),
        Some(_) => return Err(ToolError::invalid_params("'names' must be an array of filenames")),
    };
    let dry_run = match params.get("dryRun") {
        None | Some(Value::Null) => true,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| ToolError::invalid_params("'dryRun' must be true or false"))?,
    };
    let start = optional_whole(params, "start")?.unwrap_or(0);
    let limit = optional_whole(params, "limit")?.unwrap_or(DEFAULT_LIMIT);
    if limit == 0 || limit > MAX_LIMIT {
        return Err(ToolError::invalid_params(format!(
            "'limit' must be between 1 and {MAX_LIMIT}"
        )));
    }
    let filter = match params.get("filter").and_then(Value::as_str) {
        None | Some("all") => RowFilter::All,
        Some("problems") => RowFilter::Problems,
        Some(other) => {
            return Err(ToolError::invalid_params(format!(
                "Unknown filter '{other}'. Use 'all' or 'problems'."
            )));
        }
    };
    if !dry_run && (params.get("start").is_some() || params.get("limit").is_some() || params.get("filter").is_some()) {
        return Err(ToolError::invalid_params(
            "'start', 'limit', and 'filter' page a dry run. A proposal always carries every ready row.",
        ));
    }
    let rationale = params
        .get("rationale")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(Request {
        spec,
        names,
        dry_run,
        start,
        limit,
        filter,
        rationale,
    })
}

fn optional_whole(params: &Value, key: &str) -> Result<Option<usize>, ToolError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| ToolError::invalid_params(format!("'{key}' must be a whole number of 0 or more"))),
    }
}

/// How a preview's rows add up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub ready: usize,
    unchanged: usize,
    /// Every other row: a bad or taken name, a duplicate, a file that's gone.
    pub problems: usize,
}

impl Counts {
    pub fn of(rows: &[PreviewRow]) -> Self {
        let mut counts = Self::default();
        for row in rows {
            match row.status {
                RowStatus::Ready => counts.ready += 1,
                RowStatus::Unchanged => counts.unchanged += 1,
                _ => counts.problems += 1,
            }
        }
        counts
    }
}

/// One previewed row, without the sheet's icon key.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowOut {
    /// The row's place in the rename order: what a counter numbers by.
    row: usize,
    pub old_name: String,
    pub new_name: String,
    pub status: RowStatus,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    is_directory: bool,
    /// A ready row the folder takes but won't keep portable: it renames, and
    /// Windows won't read it as typed (`PreviewRow::warning`).
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<cmdr_fs::validation::PortabilityWarning>,
}

/// A dry run's answer: the counts over every row, and the page asked for.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRun {
    dry_run: bool,
    folder: String,
    pub counts: Counts,
    /// Rows the filter keeps, across the whole batch.
    pub total: usize,
    pub start: usize,
    pub returned: usize,
    /// More rows the filter keeps sit past this page (by the limit or the size cut).
    pub truncated: bool,
    pub rows: Vec<RowOut>,
    /// Files the sensitive-content gate kept this call from reading: their rows read
    /// `unreadable`, and this is why.
    #[serde(skip_serializing_if = "is_zero")]
    protected_files: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

pub fn dry_run_page(folder: &AppPath, rows: &[PreviewRow], start: usize, limit: usize, filter: RowFilter) -> DryRun {
    let kept: Vec<&PreviewRow> = rows
        .iter()
        .filter(|row| filter == RowFilter::All || row.status.is_problem())
        .collect();
    let total = kept.len();
    let page: Vec<RowOut> = kept
        .into_iter()
        .skip(start)
        .take(limit)
        .map(|row| RowOut {
            row: row.row,
            old_name: row.old_name.clone(),
            new_name: row.new_name.clone(),
            status: row.status.clone(),
            is_directory: row.is_directory,
            warning: row.warning.clone(),
        })
        .collect();
    let fitted = fit_to_result_budget(page);
    let returned = fitted.items.len();
    DryRun {
        dry_run: true,
        folder: folder.shown().into_owned(),
        counts: Counts::of(rows),
        total,
        start,
        returned,
        truncated: start.saturating_add(returned) < total,
        rows: fitted.items,
        protected_files: 0,
    }
}

/// Why the ready rows can't become a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalRefusal {
    NothingReady,
    TooMany {
        ready: usize,
    },
    /// A ready row's listed name that `folder` can't hold as one name (a `\` under a drive
    /// folder: a name from another OS's listing). Refused whole, ❌ never dropped from the batch.
    NameNotJoinable {
        name: String,
    },
}

/// The rename group for the batch's ready rows: names under `folder`, each with what its file
/// looked like in the listing, for the bridge's drift check at approval. Each source is the
/// app path's own join, so a drive folder's row reads `C:/x/a.jpg` on Windows too.
pub fn rename_group(
    volume_id: &VolumeId,
    folder: &AppPath,
    rows: &[PreviewRow],
    siblings: &[FileEntry],
    rationale: Option<String>,
    proposer: Initiator,
) -> Result<NewGroup, ProposalRefusal> {
    let by_name: HashMap<std::borrow::Cow<'_, str>, &FileEntry> = siblings.iter().map(|e| (e.name.wire(), e)).collect();
    let renames: Vec<NewRename> = rows
        .iter()
        .filter(|row| row.status.is_ready())
        .map(|row| {
            let source = joined(folder, &row.old_name).ok_or_else(|| ProposalRefusal::NameNotJoinable {
                name: row.old_name.clone(),
            })?;
            Ok(NewRename {
                source_path: source.wire().into_owned(),
                new_name: row.new_name.clone(),
                snapshot: by_name.get(row.old_name.as_str()).map(|entry| OpSnapshot {
                    size: entry.size,
                    mtime: entry.modified_at.and_then(|t| i64::try_from(t).ok()),
                    inode: entry.inode,
                }),
            })
        })
        .collect::<Result<_, _>>()?;
    match renames.len() {
        0 => return Err(ProposalRefusal::NothingReady),
        ready if ready > MAX_PROPOSED_RENAMES => return Err(ProposalRefusal::TooMany { ready }),
        _ => {}
    }
    let parent = folder.wire().into_owned();
    let display_name = crate::propose::rename::rename_display_name(&parent, renames.len());
    Ok(NewGroup {
        proposer,
        intent: GroupIntent::Rename { parent, renames },
        source_volume_id: volume_id.clone(),
        display_name,
        rationale,
        selector: None,
    })
}

/// The listed `name` inside `folder`, by the app path's join. `None` for a name the folder
/// can't hold as one name.
fn joined(folder: &AppPath, name: &str) -> Option<AppPathBuf> {
    folder.join(&AppName::from_listed_text(name).ok()?).ok()
}

fn spec_error(error: cmdr_multi_rename::plan::SpecError) -> ToolError {
    let data = serde_json::to_value(&error).unwrap_or(Value::Null);
    ToolError::refused(
        refusal_tokens::INVALID_SPEC,
        "The rename settings don't run: see data.specError.",
    )
    .fact("specError", data)
}

/// Why the tool refuses a spec the sheet would take, in `data.specError` beside the
/// sheet's own `SpecError`s.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ToolSpecRefusal {
    /// A mask uses `[=source.field]` and more than `max` of the files would have to be
    /// read for it: too slow for one call on a slow volume (S3, MTP), and the sheet
    /// reads in the background with progress.
    TooManyMediaFiles { files: usize, max: usize },
}

pub fn compile(spec: &MultiRenameSpec) -> Result<Compiled, ToolError> {
    Compiled::new(spec).map_err(spec_error)
}

/// The most media files one call reads for a mask with media fields: at a few per
/// second on a slow volume, still an answer in minutes. Files an open sheet over the
/// same folder already read don't count.
pub const MAX_MEDIA_READS: usize = 2_000;

/// Stops the read when the call goes away (the client hung up and the request's
/// future is dropped): no new read starts, and one in flight stops at its next fetch.
struct CancelOnDrop(Arc<SessionMedia>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// How long one file's gate may wait on its path resolving: a hung mount, past which the file
/// reads as timed out, which counts toward the loader giving up on the volume.
const GATE_BUDGET: Duration = Duration::from_secs(5);

/// The reasons the gate refused a call's media reads, for the answer and the security log.
#[derive(Clone, Default)]
pub struct RefusedReads(Arc<Mutex<Vec<Protected>>>);

impl RefusedReads {
    pub fn take(&self) -> Vec<Protected> {
        std::mem::take(&mut *self.0.lock_ignore_poison())
    }
}

/// A media field reads file contents into the preview, so it answers what `Access::ReadContents`
/// does: without this, a non-direct outside client would have a side door past `admit`.
pub fn media_fields_admitted(caller: Caller) -> Result<(), ToolError> {
    match admit(caller, &CallFacts::access_only(Access::ReadContents)) {
        Verdict::Refuse(refusal) => Err(refusal.into_error("multi_rename")),
        Verdict::Allow | Verdict::Ask => Ok(()),
        // A write's verdicts: a read never gets one, and if it ever did, nothing here may run on it.
        Verdict::PlanFirst | Verdict::Queue(_) => Err(Refusal::NeedsGrant.into_error("multi_rename")),
    }
}

/// `loader` with the sensitive-content gate in front of every read, since a media field is
/// file-derived text (`tag.comment`, `tag.title`, EXIF) and `Propose` runs on wakes too.
/// It runs here, on the read's own blocking thread, never on the dispatch task. A refusal is
/// `NotSupported` so that a folder of refused files isn't read as a dying volume.
///
/// A caller that doesn't read through links (`ToolCtx::reads_through_links`) gets nothing off one, asked at
/// the read itself: the listing may still show the file a link has replaced since.
pub fn gated(loader: Loader, refused: &RefusedReads, reads_through_links: bool) -> Loader {
    let inner = loader.reader;
    let refused = refused.clone();
    Loader {
        reader: Arc::new(move |job: &FileJob| {
            if !reads_through_links && is_a_link(&job.path) {
                return Err(ReadError::NotSupported);
            }
            // The file's app path, joined typed under the session folder by the media engine.
            match path_gate_within(&job.path.to_text(), GATE_BUDGET) {
                Ok(()) => match inner(job) {
                    Ok(facts) if holds_a_private_key(&facts) => {
                        refused.0.lock_ignore_poison().push(Protected::PrivateKey);
                        Err(ReadError::NotSupported)
                    }
                    read => read,
                },
                Err(GateStop::Protected(reason)) => {
                    refused.0.lock_ignore_poison().push(reason);
                    Err(ReadError::NotSupported)
                }
                Err(GateStop::TimedOut) => Err(ReadError::TimedOut),
                Err(GateStop::Unresolved) => Err(ReadError::NotSupported),
            }
        }),
        ..loader
    }
}

/// Whether `path` is a link on this computer's disks. A server's links are its own.
fn is_a_link(path: &AppPath) -> bool {
    cmdr_fs::app_path::app_text::native(&path.to_text())
        .is_some_and(|native| cmdr_fs::disk::symlink_metadata(native).is_ok_and(|meta| meta.file_type().is_symlink()))
}

/// Whether any text a file's media facts carry holds a private key's armor. Every text field: a
/// mask can name any of them, and the text reaches the model in a preview.
fn holds_a_private_key(facts: &MediaFacts) -> bool {
    [
        &facts.make,
        &facts.model,
        &facts.lens,
        &facts.title,
        &facts.artist,
        &facts.album_artist,
        &facts.album,
        &facts.genre,
        &facts.comment,
    ]
    .into_iter()
    .flatten()
    .any(|text| refuse_private_key_text(text).is_err())
}

/// Whether the folder itself passes the gate, off the dispatch task. Anything but a clear yes
/// is a no: this only decides whether another session's answers may be taken.
async fn folder_passes_gate(folder: &AppPath) -> bool {
    let folder = folder.wire().into_owned();
    matches!(
        tokio::task::spawn_blocking(move || path_gate_within(&folder, GATE_BUDGET)).await,
        Ok(Ok(()))
    )
}

/// The EXIF and tags behind a media mask's preview, through the sheet's own cache and
/// loader (`multi_rename::media`), so every value, `NoValue`, `Unreadable`, and
/// `|modified` fallback is the sheet's. Seeded from the same `siblings` the preview
/// runs on, it takes what the `open` sheets over this folder already read, refuses past
/// `max_reads` files left to read, and reads the rest before returning.
pub async fn read_media(
    folder: &AppPath,
    names: &[String],
    siblings: &[FileEntry],
    open: &[Arc<SessionMedia>],
    loader: Loader,
    max_reads: usize,
) -> Result<Arc<SessionMedia>, ToolError> {
    let media = Arc::new(SessionMedia::seed(
        "mcp-multi-rename",
        folder.to_owned(),
        names,
        siblings,
    ));
    // A sheet read for a person, past the gate. So an answer is taken only where nothing needs
    // resolving, and whatever isn't taken reads through the gated loader, which refuses it.
    if !open.is_empty() && folder_passes_gate(folder).await {
        let links: HashSet<std::borrow::Cow<'_, str>> = siblings
            .iter()
            .filter(|entry| entry.is_symlink)
            .map(|entry| entry.name.wire())
            .collect();
        let may_take = |name: &str, answer: &MediaRead| {
            !links.contains(name)
                && joined(folder, name).is_some_and(|path| classify(&path.wire()).is_none())
                && !matches!(answer, MediaRead::Read(facts) if holds_a_private_key(facts))
        };
        for sheet in open {
            media.adopt_where(sheet, may_take);
        }
    }
    let progress = media.progress();
    let to_read = progress.total - progress.read;
    if to_read > max_reads {
        let refusal = ToolSpecRefusal::TooManyMediaFiles {
            files: to_read,
            max: max_reads,
        };
        let data = serde_json::to_value(refusal).unwrap_or(Value::Null);
        return Err(ToolError::refused(
            refusal_tokens::INVALID_SPEC,
            format!(
                "The mask's media fields need {} read for their EXIF and tags, and one call reads at most {}. Select \
                 fewer files, or ask the user to open the Multi-rename sheet (⌃M), which reads them in the background. \
                 See data.specError.",
                cmdr_fs::pluralize::pluralize(to_read as u64, "file"),
                cmdr_fs::pluralize::pluralize(max_reads as u64, "file"),
            ),
        )
        .fact("specError", data));
    }
    // Dropped at the end too, which is harmless: nothing reads after `read_all`.
    let _stop = CancelOnDrop(Arc::clone(&media));
    // On the call's own runtime, the pool it has always read on.
    media.read_all(loader, &tokio::runtime::Handle::current()).await;
    Ok(media)
}

/// The sheet's preview of `names`, with the files' media facts when the mask has
/// media fields (`media`), else none.
pub fn preview(
    compiled: &Compiled,
    folder: &AppPath,
    rules: NameRules,
    names: &[String],
    siblings: &[FileEntry],
    media: Option<&Arc<SessionMedia>>,
) -> Vec<PreviewRow> {
    let edits = NameEdits::default();
    match media {
        // No `Lookup::finish`: the media was read for exactly these `siblings`, so no row
        // found its file changed, and no loader waits for a re-queue.
        Some(media) => preview_names(compiled, folder, rules, names, siblings, &edits, &media.lookup()),
        None => preview_names(compiled, folder, rules, names, siblings, &edits, &NoMedia),
    }
}

pub async fn execute_multi_rename<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let request = parse_request(params)?;
    // Freshly pushed, and refused when the pane can't pair its selection with its rows: a proposal
    // built on an older push would rename files nobody selected.
    let (pane, _) = target_pane_state(app, params)?;
    flush_pane_state(app, &pane).await?;
    let (_, state) = target_pane_state(app, &json!({ "pane": pane }))?;
    if request.names.is_none() {
        refuse_without_selection(&state, &pane, "rename")?;
    }
    let volume_id = state
        .volume_id
        .clone()
        .ok_or_else(|| ToolError::internal("The pane's volume isn't available yet"))?;
    ctx.refuse_if_the_pane_moved(&state.path, &[])?;
    let paths = pane_target_paths(app, &pane, &state, request.names.as_deref()).await?;
    let folder = read_on_volume(&state.path)
        .map_err(|why| ToolError::internal(format!("The pane's folder isn't a place Cmdr can name: {why}")))?;
    let mut names: Vec<String> = paths
        .iter()
        .map(|p| {
            read_on_volume(p)
                .ok()
                .and_then(|path| path.file_name().map(|name| name.wire().into_owned()))
                .ok_or_else(|| ToolError::internal(format!("'{p}' has no filename")))
        })
        .collect::<Result<_, _>>()?;
    let siblings = (from_app().engines.listings)()
        .cached_entries(&volume_id, &folder)
        .ok_or_else(|| ToolError::internal("The pane's listing isn't available yet"))?;
    let siblings = match ctx.reads_through_links() {
        true => siblings,
        false => without_what_links_lead_to(siblings),
    };
    let granted = match ctx.scope() {
        Some(scope) => {
            let views = GrantedViews::open(app, ctx, scope).await?;
            let place = views.folder_of(&state).await?;
            if request.names.is_none() && views.order_tells(&state, &place) {
                names =
                    in_an_order_that_tells_nothing(names, &siblings, |name| views.leaves_out_facts_of(&place, name));
            }
            Some((
                Held::of(scope),
                without_facts_outside(&siblings, |name| views.is_inside(&place, name)),
            ))
        }
        None => None,
    };
    let shown = granted.as_ref().map_or(&siblings, |(_, shown)| shown);
    let compiled = compile(&request.spec)?;
    let refused = RefusedReads::default();
    let media = if compiled.uses_media() {
        media_fields_admitted(ctx.caller())?;
        // What a person's open sheet read went through links.
        let open = match ctx.reads_through_links() {
            true => (from_app().renames.media_over)(&volume_id, &folder),
            false => Vec::new(),
        };
        // No one watches this read's progress: the call's answer is its end.
        let runtime = tokio::runtime::Handle::current();
        let held = granted.as_ref().map(|(held, _)| held);
        let loader = gated(
            loader_for(held, &folder, volume_id.clone(), &runtime),
            &refused,
            ctx.reads_through_links(),
        );
        let media = read_media(&folder, &names, shown, &open, loader, MAX_MEDIA_READS).await?;
        note_content_read(ctx.caller(), "multi_rename", Access::ReadContents);
        Some(media)
    } else {
        None
    };
    let refused = refused.take();
    for reason in &refused {
        note_refusal(ContentTool::MultiRename, *reason);
    }

    // The folder's filesystem judges each new name, as in the sheet's session.
    let rules = match (from_app().engines.operations)() {
        Some(engine) => {
            let (engine, volume_id, folder) = (engine.clone(), volume_id.clone(), folder.clone());
            tokio::task::spawn_blocking(move || engine.naming_in_folder(&volume_id, Some(&folder)).0)
                .await
                .unwrap_or(NameRules::POSIX)
        }
        None => NameRules::POSIX,
    };
    // A mask and a regex per row: off the async worker for a big folder.
    let (rows, siblings) = tokio::task::spawn_blocking({
        let (folder, shown) = (folder.clone(), granted.map(|(_, shown)| shown));
        move || {
            let shown = shown.as_ref().unwrap_or(&siblings);
            let rows = preview(&compiled, &folder, rules, &names, shown, media.as_ref());
            (rows, siblings)
        }
    })
    .await
    .map_err(|e| ToolError::internal(e.to_string()))?;

    if request.dry_run {
        let page = DryRun {
            protected_files: refused.len(),
            ..dry_run_page(&folder, &rows, request.start, request.limit, request.filter)
        };
        return serde_json::to_value(page).map_err(|e| ToolError::internal(e.to_string()));
    }

    let counts = Counts::of(&rows);
    let group = match rename_group(
        &volume_id,
        &folder,
        &rows,
        &siblings,
        request.rationale.clone(),
        ctx.caller().initiator(),
    ) {
        Ok(group) => group,
        Err(ProposalRefusal::NothingReady) => {
            return Err(ToolError::refused(
                refusal_tokens::NOTHING_READY,
                "No row is ready to rename, so there's nothing to propose. Run a dry run to see why.",
            )
            .fact("counts", counts));
        }
        Err(ProposalRefusal::TooMany { ready }) => {
            return Err(ToolError::refused(
                refusal_tokens::TOO_MANY,
                format!(
                    "Too many renames for one proposal: this batch has {}, and the cap is {MAX_PROPOSED_RENAMES}. Select fewer files.",
                    cmdr_fs::pluralize::pluralize(ready as u64, "ready row")
                ),
            )
            .fact("ready", ready)
            .fact("max", MAX_PROPOSED_RENAMES));
        }
        Err(ProposalRefusal::NameNotJoinable { name }) => {
            return Err(ToolError::refused(
                refusal_tokens::NAME_NOT_JOINABLE,
                format!(
                    "'{name}' can't be named inside this folder, so the batch can't be proposed. Leave it out of the names."
                ),
            )
            .fact("name", name));
        }
    };
    let op_count = group.intent.op_count();
    let db_path = app
        .try_state::<AgentDb>()
        .ok_or_else(|| ToolError::internal("Cmdr's suggestion store isn't open yet."))?
        .db_path()
        .to_path_buf();
    let sweep = NewSweep {
        conversation_id: None,
        created_by_model: None,
        rationale: request.rationale,
    };
    let proposed = tokio::task::spawn_blocking(move || {
        let conn = cmdr_main_db::open_write_connection(&db_path)?;
        cmdr_suggested_ops::propose(&conn, &sweep, std::slice::from_ref(&group), now_secs())
    })
    .await
    .map_err(|e| ToolError::internal(e.to_string()))?
    .map_err(|e| ToolError::internal(e.to_string()))?;

    Ok(json!({
        "dryRun": false,
        "proposed": true,
        "sweepId": proposed.set_id,
        "groupId": proposed.group_ids.first(),
        "renames": op_count,
        "counts": counts,
        "protectedFiles": refused.len(),
        "note": "Nothing was renamed. The user reviews the proposal in Cmdr and approves or rejects it.",
    }))
}

fn now_secs() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Unused outside the schema's own test: the knob names, for the schema to stay in step.
#[cfg(all(feature = "testing", not(test)))]
pub fn spec_knob_names() -> Vec<String> {
    spec_keys()
}
