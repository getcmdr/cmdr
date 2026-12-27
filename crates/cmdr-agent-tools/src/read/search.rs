//! `search`: find files and folders across one drive by name pattern, size, date, or type.
//!
//! The same run a person's search takes (`docs/specs/unindexed-search-plan.md` Decision 10): the
//! host's live search walks whatever the index can't answer for, and the only thing the transport
//! changes is that the answer arrives once instead of in batches (`LiveSearch`). There's no
//! walk-versus-don't parameter and no agent-specific policy.
//!
//! This file decodes the call and runs it. Where `search` covers (`volumeId`, and a scope under a
//! dead mount) is `placement.rs`'s, through the one place resolver. The typed JSON the tool
//! answers with, and every rule about its counts and its coverage, live in `result.rs`.
//! `ai_search` stays in the app (it calls the model) and reaches the run and the shaping through
//! [`run_search`] and [`shape_ai_search`].
//!
//! ❗ Pinned byte for byte by the app's golden cells (`apps/desktop/src-tauri/src/tool_cells/tests/search_golden_tests.rs`).

use cmdr_fs::volume::{VolumeId, root_volume_id};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::PathFlavor;
use cmdr_search::query::{parse_scope, parse_size};
use cmdr_search::run::{AnswerEnding, CoverageKind, LiveAnswer, SearchRunError};
use cmdr_search::translate::iso_date_to_timestamp;
use cmdr_search::{PatternType, SearchQuery, SearchSort};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ctx::{CallCtx, ToolAnswer, ToolFailure};
use crate::host::{GrantedGround, Host, IndexVolumeFact, LiveSearch, LiveSearchError};
use crate::json::{self, wire};
use crate::place::LocationMissResult;
use crate::read::missed::MissedChanges;
use crate::tool::{Failure, Tool, WireRefusal};

mod granted;
mod placement;
mod result;

use placement::{Offline, Placement, offline_note, place};
use result::{AiSearchResult, Calendar, Shaping, shape_answer};

/// How long a search waits for its answer when the caller names no budget.
///
/// Long enough for a cold arena on a big drive (10.9 s measured on a 13.5 M-entry NAS index) plus
/// a short walk, short enough to stay inside a typical MCP client's request timeout. Past it the
/// walk keeps going and the reply says so.
const AGENT_WAIT_DEFAULT: Duration = Duration::from_secs(20);
/// The longest a caller may ask to wait. A tool call is somebody's turn: past this the honest
/// answer is "here's what I have, ask again".
const AGENT_WAIT_MAX: Duration = Duration::from_secs(120);

/// The row cap when the caller doesn't ask for one.
const DEFAULT_LIMIT: u32 = 30;
/// The ceiling on any row cap the caller asks for: the house cap `inspect_file`, `image_facts`,
/// and `list_pane_files` all use. It bounds the ROWS; the shaper still cuts the page to what one
/// tool result may carry, because 200 rows of long paths isn't a bounded payload either.
const MAX_LIMIT: u32 = 200;

// How `pattern` reads. (Plain comments on these enums: a doc comment would become the field's
// description on the wire.)
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PatternTypeToken {
    Glob,
    Regex,
}

// `type`: files or folders.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TypeToken {
    File,
    Dir,
}

// `sortBy`: how the matches rank.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SortByToken {
    Relevance,
    Size,
    Modified,
}

/// `search`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SearchRequest {
    /// Glob or regex filename pattern (for example, "*.pdf", "report*")
    pub(crate) pattern: Option<String>,
    /// Pattern type. Default: glob
    pub(crate) pattern_type: Option<PatternTypeToken>,
    /// Minimum file size, human-readable (for example, "1 MB", "500 KiB")
    pub(crate) size_min: Option<String>,
    /// Maximum file size, human-readable
    pub(crate) size_max: Option<String>,
    /// ISO date, for example "2025-01-01": files modified on or after the start of that day in the user's local time zone
    pub(crate) modified_after: Option<String>,
    /// ISO date: files modified before the start of that day in the user's local time zone
    pub(crate) modified_before: Option<String>,
    /// Filter by type. Omit for both.
    #[serde(rename = "type")]
    pub(crate) kind: Option<TypeToken>,
    /// Finder tags by name (for example "Red"): a match carries any of them. Mac drives only.
    pub(crate) tags: Option<Vec<String>>,
    /// Scope string: comma-separated paths, ! for excludes (for example, "~/projects, !node_modules"). A search covers ONE volume, so every include path must be on the same drive; omit to search the boot volume.
    pub(crate) scope: Option<String>,
    /// From list_volumes: search its whole root, or the scope's paths on it. Works when not connected, from its index.
    pub(crate) volume_id: Option<String>,
    /// Case-sensitive matching. Default: false on macOS and Windows, true on Linux
    pub(crate) case_sensitive: Option<bool>,
    /// Skip system, cache, and build folders (node_modules, .git, Caches). Default: true.
    pub(crate) exclude_system_dirs: Option<bool>,
    /// relevance (default), size (biggest first, a folder by its recursive total), or modified (newest first).
    pub(crate) sort_by: Option<SortByToken>,
    /// Answer with the counts and coverage alone, no entries. Default: false.
    pub(crate) count_only: Option<bool>,
    /// Max entries. Default 30, max 200; a page may come back shorter to fit one result.
    pub(crate) limit: Option<u64>,
    /// Seconds to wait for the walk, 1-120. Default: 20.
    pub(crate) max_wait_seconds: Option<u64>,
    /// true adds exact bytes and timestamps to rounded sizes and dates.
    #[expect(
        dead_code,
        reason = "every answer holds both; it tells the in-app model's compact rows which to keep"
    )]
    pub(crate) exact: Option<bool>,
}

/// What `search` refuses.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum SearchRefusal {
    /// A size param isn't a size like `1 MB` or `500 KiB`.
    BadSize { field: &'static str, got: String },
    /// A date param isn't an ISO date on or after 1970-01-01; `detail` is why, in the parser's words.
    BadDate {
        field: &'static str,
        got: String,
        #[serde(skip)]
        detail: String,
    },
    /// The scope names paths on more than one volume.
    ScopeSpansVolumes { volume_ids: Vec<VolumeId> },
    /// Under a grant: the place the call names is outside it, or the volume is, or nobody has one of that id.
    OutsideGrant { field: &'static str, path: String },
    /// The engine refuses the query (an invalid pattern, or one that narrows nothing while ground
    /// still needs walking); `detail` is its sentence.
    QueryRefused {
        #[serde(skip)]
        detail: String,
    },
}

impl WireRefusal for SearchRefusal {
    fn message(&self) -> String {
        match self {
            Self::BadSize { got, .. } => format!(
                "Couldn't parse size: \"{}\". Use a format like \"1 MB\" (1,000,000 bytes) or \"500 KiB\" (512,000 bytes).",
                got.trim()
            ),
            Self::BadDate { detail, .. } | Self::QueryRefused { detail } => detail.clone(),
            Self::ScopeSpansVolumes { .. } => {
                "A search covers one volume at a time. Narrow the scope to a single volume, or search them one by one."
                    .to_string()
            }
            // The path door's own sentence.
            Self::OutsideGrant { field, path } => {
                format!("At {field}, '{path}' is outside the places you've been given, so Cmdr didn't look there.")
            }
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![
            Self::BadSize {
                field: "sizeMin",
                got: "lots".to_string(),
            },
            Self::BadDate {
                field: "modifiedAfter",
                got: "yesterday".to_string(),
                detail: "Invalid date 'yesterday'".to_string(),
            },
            Self::ScopeSpansVolumes {
                volume_ids: vec![root_volume_id(), VolumeId::from_wire("test-volume")],
            },
            Self::OutsideGrant {
                field: "/volumeId",
                path: "test-volume".to_string(),
            },
            Self::QueryRefused {
                detail: "Invalid pattern".to_string(),
            },
        ]
    }
}

/// What a `search` call found.
pub(crate) enum SearchAnswer {
    /// The place can't be searched: a typed miss, an answer (never a failure).
    Missed(Box<LocationMissResult>),
    /// The run's answer and everything it's spoken with.
    Found(Box<Found>),
}

/// A run's answer, with the facts it's shaped from.
pub(crate) struct Found {
    live: LiveAnswer,
    /// The query's effective setting, which only the notes need: with the default tier already
    /// off, advising the caller to turn it off is noise.
    system_dirs_excluded: bool,
    /// Set when the named volume isn't connected, so the answer leads with where it came from.
    offline: Option<Offline>,
    shaping: Shaping,
}

/// The `search` tool.
pub(crate) struct SearchTool;

impl Tool for SearchTool {
    type Request = SearchRequest;
    type Answer = SearchAnswer;
    type Refusal = SearchRefusal;

    async fn run(host: &Host, call: &CallCtx, request: SearchRequest) -> Result<SearchAnswer, Failure<SearchRefusal>> {
        let seam = Arc::clone(host.live_search().ok_or(Failure::Unavailable("liveSearch"))?);
        let calendar = Calendar(host.days_arc());

        let min_size = size_param(request.size_min.as_deref(), "sizeMin")?;
        let max_size = size_param(request.size_max.as_deref(), "sizeMax")?;
        let modified_after = date_param(request.modified_after.as_deref(), "modifiedAfter", &calendar)?;
        let modified_before = date_param(request.modified_before.as_deref(), "modifiedBefore", &calendar)?;

        // Parse scope if provided (routing to the owning volume happens in the host's run).
        let (include_paths, exclude_dir_names) = match request.scope.as_deref() {
            Some(scope) => {
                let parsed = parse_scope(scope, seam.home_dir().as_deref(), PathFlavor::HOST);
                (
                    (!parsed.include_paths.is_empty()).then_some(parsed.include_paths),
                    (!parsed.exclude_patterns.is_empty()).then_some(parsed.exclude_patterns),
                )
            }
            None => (None, None),
        };

        // Placed only when the call names a place: the unscoped boot-disk search reads no volume
        // facts.
        let volume_id = request.volume_id.as_deref().filter(|id| !id.is_empty());
        let placement = if let Some(ground) = &call.scope {
            granted::place_inside(
                host,
                ground.as_ref(),
                volume_id.map(VolumeId::from_wire).as_ref(),
                include_paths,
            )
            .await?
        } else if volume_id.is_some() || include_paths.is_some() {
            let facts = host.volume_facts().await.ok_or(Failure::Unavailable("volumeFacts"))?;
            match place(&facts, volume_id.map(VolumeId::from_wire).as_ref(), include_paths) {
                Ok(placement) => placement,
                Err(miss) => return Ok(SearchAnswer::Missed(miss)),
            }
        } else {
            Placement {
                include_paths,
                on_index: None,
                offline: None,
            }
        };

        let query = SearchQuery {
            name_pattern: request.pattern,
            pattern_type: match request.pattern_type {
                Some(PatternTypeToken::Regex) => PatternType::Regex,
                Some(PatternTypeToken::Glob) | None => PatternType::Glob,
            },
            min_size,
            max_size,
            modified_after,
            modified_before,
            is_directory: request.kind.map(|kind| matches!(kind, TypeToken::Dir)),
            include_paths: placement.include_paths,
            exclude_dir_names,
            include_path_ids: None,
            tags: request.tags.unwrap_or_default(),
            count_only: request.count_only.unwrap_or(false),
            skip_index: false,
            limit: row_limit(request.limit),
            case_sensitive: request.case_sensitive,
            exclude_system_dirs: request.exclude_system_dirs,
            sort_by: match request.sort_by {
                None | Some(SortByToken::Relevance) => None,
                Some(SortByToken::Size) => Some(SearchSort::Size),
                Some(SortByToken::Modified) => Some(SearchSort::Modified),
            },
        };

        let Searched {
            answer: live,
            missed,
            not_indexed,
        } = run_live(
            host,
            &seam,
            query,
            placement.on_index,
            wait_budget(request.max_wait_seconds),
            call.scope.clone(),
        )
        .await?;
        // An offline index's own note says the whole of it predates whatever changed since.
        let missed = missed.filter(|_| placement.offline.is_none());
        let shaping = Shaping {
            not_indexed,
            ..shaping_of(host, &live, missed)
        };
        Ok(SearchAnswer::Found(Box::new(Found {
            live,
            system_dirs_excluded: request.exclude_system_dirs != Some(false),
            offline: placement.offline,
            shaping,
        })))
    }

    fn shape(answer: SearchAnswer, budget: usize) -> Value {
        match answer {
            SearchAnswer::Missed(miss) => wire(&miss),
            SearchAnswer::Found(found) => {
                let Found {
                    live,
                    system_dirs_excluded,
                    offline,
                    shaping,
                } = *found;
                // Count-only needs no branch: the run returns no rows, so `entries` is empty and
                // `matchCount` carries the answer. The coverage still rides along, so the count
                // is never misread as complete.
                let mut result = shape_answer(live, system_dirs_excluded, &shaping, budget);
                // It leads: every other note is about ground this one says nothing walked.
                if let Some(offline) = &offline {
                    result.notes.insert(0, offline_note(offline, &shaping.calendar));
                }
                wire(&result)
            }
        }
    }
}

/// The `search` tool's handler.
pub async fn search(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<SearchTool>(host, ctx, params).await
}

/// How many rows the caller asked for, clamped to the house cap (30 when it didn't say).
///
/// Clamped rather than refused: a caller asking for 5,000 wants "as many as you can", and 200 IS
/// as many as one tool result can carry. `returned` and `truncated` in the reply say what they
/// actually got.
pub fn row_limit(requested: Option<u64>) -> u32 {
    requested.map_or(DEFAULT_LIMIT, |n| n.clamp(1, u64::from(MAX_LIMIT)) as u32)
}

/// How long a search call may wait for its answer, from the caller's `maxWaitSeconds` (20 s when
/// it didn't say, 1–120 s otherwise).
///
/// ❌ Not a walk-versus-don't switch: the walk happens either way, and it keeps going after the
/// wait runs out. This only says how much of it to wait for.
pub fn wait_budget(requested_seconds: Option<u64>) -> Duration {
    requested_seconds
        .map(Duration::from_secs)
        .unwrap_or(AGENT_WAIT_DEFAULT)
        .clamp(Duration::from_secs(1), AGENT_WAIT_MAX)
}

/// A search's answer, with why the index may have missed changes on the ground it covered.
pub struct Searched {
    /// What the run found.
    pub answer: LiveAnswer,
    missed: Option<MissedChanges>,
    /// Under a grant, the folders inside it that no index covers; `None` for any other caller.
    not_indexed: Option<Vec<String>>,
}

/// One search run over its one target volume, waiting up to `budget` for the answer, as
/// `ai_search` takes it: the SAME run `search` makes, routed by the query's scope.
pub async fn run_search(host: &Host, query: SearchQuery, budget: Duration) -> Result<Searched, ToolFailure> {
    let seam = host
        .live_search()
        .ok_or_else(|| ToolFailure::unavailable("liveSearch"))?;
    run_live(host, seam, query, None, budget, None)
        .await
        .map_err(json::tool_failure)
}

/// An `ai_search` answer: the run shaped like `search`'s, led by what the translator made of the
/// caller's prose (`interpreted_query`, so a model that got a query it didn't mean sees that
/// before it reads the rows) and its caveat, which leads the notes.
pub fn shape_ai_search(
    host: &Host,
    searched: Searched,
    system_dirs_excluded: bool,
    caveat: Option<&str>,
    interpreted_query: String,
) -> ToolAnswer {
    // The answer is already in hand, but a host with no live search answers "unavailable" like `search`.
    host.live_search()
        .ok_or_else(|| ToolFailure::unavailable("liveSearch"))?;
    let Searched { answer, missed, .. } = searched;
    let shaping = shaping_of(host, &answer, missed);
    let mut search = shape_answer(answer, system_dirs_excluded, &shaping, host.max_result_tokens());
    // It says the query may not be the one the caller meant, which every other note is
    // downstream of.
    if let Some(caveat) = caveat {
        search.notes.insert(0, format!("Note: {caveat}"));
    }
    Ok(wire(&AiSearchResult {
        interpreted_query,
        search,
    }))
}

/// A size param (`"1 MB"`), or a refusal naming the field and what it got.
fn size_param(text: Option<&str>, field: &'static str) -> Result<Option<u64>, Failure<SearchRefusal>> {
    let Some(text) = text else { return Ok(None) };
    parse_size(text).map(Some).ok_or_else(|| {
        Failure::Tool(SearchRefusal::BadSize {
            field,
            got: text.to_string(),
        })
    })
}

/// An ISO date param, as the instant its day starts on the host's calendar, or a refusal naming
/// the field and what it got.
fn date_param(
    text: Option<&str>,
    field: &'static str,
    calendar: &Calendar,
) -> Result<Option<u64>, Failure<SearchRefusal>> {
    let Some(text) = text else { return Ok(None) };
    iso_date_to_timestamp(text, calendar).map(Some).map_err(|detail| {
        Failure::Tool(SearchRefusal::BadDate {
            field,
            got: text.to_string(),
            detail,
        })
    })
}

/// Run a search over its one target volume and wait for the answer, on the runtime's blocking
/// pool. `on_index` is the index a placement already chose; `None` routes by the scope. With `ground`, the places
/// a grant opens, the answer keeps to those.
///
/// A run that couldn't run at all is the caller's problem to fix, so it comes back as a refusal
/// rather than as an empty list with a note. Branch on the typed cause: a query the walk refuses
/// is the caller's to narrow, an index that won't open is not.
async fn run_live(
    host: &Host,
    seam: &Arc<dyn LiveSearch>,
    query: SearchQuery,
    on_index: Option<VolumeId>,
    budget: Duration,
    ground: Option<Arc<dyn GrantedGround>>,
) -> Result<Searched, Failure<SearchRefusal>> {
    let seam = Arc::clone(seam);
    let index = host.index_reads().cloned();
    let (answer, missed, not_indexed) = host
        .runtime()
        .spawn_blocking(move || {
            // What the index may have missed is judged on the ground asked about, `None` for the
            // whole volume.
            let asked = query.include_paths.clone().filter(|paths| !paths.is_empty());
            let standing = |volume_id: &VolumeId| -> Option<IndexVolumeFact> {
                let standing = index.as_ref()?.volume_status(volume_id);
                Some(match &ground {
                    Some(ground) => granted::standing_inside(ground.as_ref(), standing),
                    None => standing,
                })
            };
            let missed_on = |volume_id: &VolumeId| standing(volume_id)?.missed_on(asked.as_deref());
            // Before the run too: a rescan that ends during it doesn't vouch for the rows it had read.
            let before = seam
                .volume_of(&query, on_index.as_ref())
                .and_then(|volume_id| missed_on(&volume_id));
            let (answer, not_indexed) = match ground.clone() {
                Some(ground) => {
                    let (answer, folders) = seam.run_within(query, on_index.as_ref(), budget, ground)?;
                    (answer, Some(folders))
                }
                None => (seam.run(query, on_index.as_ref(), budget)?, None),
            };
            let missed = if walked_whole(&answer) {
                None
            } else {
                before.or_else(|| missed_on(&answer.target_volume_id))
            };
            Ok((answer, missed, not_indexed))
        })
        .await
        .map_err(|e| Failure::internal(format!("Search couldn't run: {e}")))?
        .map_err(|error| match error {
            LiveSearchError::ScopeSpansVolumes { volume_ids } => {
                Failure::Tool(SearchRefusal::ScopeSpansVolumes { volume_ids })
            }
            LiveSearchError::CouldntStart(message) => Failure::Internal(message),
        })?;

    if let AnswerEnding::Failed { error, message } = &answer.ending {
        return Err(match error {
            SearchRunError::Query => Failure::Tool(SearchRefusal::QueryRefused {
                detail: message.clone(),
            }),
            SearchRunError::IndexUnreadable => Failure::Internal(message.clone()),
        });
    }
    Ok(Searched {
        answer,
        missed,
        not_indexed,
    })
}

/// Whether the answer was walked off the drive whole. It rests on no index then, so nothing was
/// missed however the index stands.
fn walked_whole(answer: &LiveAnswer) -> bool {
    matches!(&answer.ending, AnswerEnding::Settled(coverage) if coverage.kind == CoverageKind::Live)
}

/// The host facts an answer is spoken with. Full Disk Access is asked only when a refusal needs
/// the advice, and a host that supplies no such fact can't promise a grant would help, so it
/// offers none.
fn shaping_of(host: &Host, live: &LiveAnswer, missed: Option<MissedChanges>) -> Shaping {
    let refused_by_privacy =
        matches!(&live.ending, AnswerEnding::Settled(coverage) if !coverage.permission_denied.is_empty());
    Shaping {
        calendar: Calendar(host.days_arc()),
        offer_full_disk_access: refused_by_privacy
            && host
                .disk_access()
                .is_some_and(|access| !access.holds_full_disk_access()),
        missed,
        not_indexed: None,
    }
}

#[cfg(test)]
mod tests;
