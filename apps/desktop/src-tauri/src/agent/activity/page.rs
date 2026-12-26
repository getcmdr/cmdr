//! The merged, paged read: one newest-first list over four stores, each queried by keyset.
//!
//! The order is `(at_ms, store, id)` descending, `store` by [`ActivityStore`]'s variant order. A
//! cursor is the last entry's key; each store turns it into its own bound ([`Bound::for_store`]),
//! returns up to `limit` entries past it, and the merge sorts and cuts. Every store's next page
//! starts exactly where the last one stopped, whatever landed in between, since no offset moves.
//!
//! Pure over what it's handed (connections and the security log's lines), so it tests without an
//! app. The command opens them (`commands/agent/activity.rs`).

use std::cmp::Reverse;

use cmdr_operation_log::types::Initiator;
use rusqlite::Connection;

use super::wire::{
    ActivityContentTool, ActivityCursor, ActivityDetail, ActivityEntry, ActivityFilter, ActivityKindFilter,
    ActivityMcpRejection, ActivityMcpSwitchedBy, ActivityPage, ActivityProtectedContent, ActivitySource,
    ActivitySourceFilter, ActivityStore, SecurityActivity,
};
use crate::agent::store::activity::{ActivityRowFilter, StoredActivity, activity_before};
use crate::agent::types::{ActivityActor, ActivityKind, ActivityTrigger};
use crate::security_log::{
    ContentTool, Initiator as SecurityInitiator, LogLine, McpRejection, ProtectedContent, SecurityEvent,
};
use cmdr_main_db::types::{ConversationOrigin, ProposalStatus, ProposalVerb};

/// The most a page asks for, whatever the caller says.
pub const MAX_PAGE: u32 = 200;

/// What a page reads from. `None` means the store couldn't be opened, which the page reports as
/// unavailable; an operation log that doesn't exist yet is `Some(None)`, an honest empty.
pub struct ActivitySources<'a> {
    pub main: Option<&'a Connection>,
    pub operations: Option<Option<&'a Connection>>,
    /// The security log's lines, oldest first (the rotated file's, then the live one's). `None` when
    /// a file was there and couldn't be read.
    pub security_lines: Option<&'a [String]>,
}

/// A store's keyset bound: entries with `(at_ms, id) < (at_ms, id)`, where `id: None` ranks below
/// every id. `None` overall means "from the newest".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound {
    pub at_ms: i64,
    pub id: Option<String>,
}

impl Bound {
    /// The bound `store` takes for the page after `cursor`. Inside one millisecond the order puts a
    /// later store first, so a store ranked before the cursor's still owes its entries AT the
    /// cursor's millisecond, and one ranked after has shown them all.
    pub fn for_store(cursor: Option<&ActivityCursor>, store: ActivityStore) -> Option<Bound> {
        let cursor = cursor?;
        Some(match store.cmp(&cursor.store) {
            std::cmp::Ordering::Less => Bound {
                at_ms: cursor.at_ms.saturating_add(1),
                id: None,
            },
            std::cmp::Ordering::Equal => Bound {
                at_ms: cursor.at_ms,
                id: Some(cursor.id.clone()),
            },
            std::cmp::Ordering::Greater => Bound {
                at_ms: cursor.at_ms,
                id: None,
            },
        })
    }

    /// The same bound in whole seconds, for a store that stamps seconds (its entries sit at
    /// `secs * 1000`). An exact id only survives when the millisecond is a whole second, which it
    /// is whenever the cursor came from that store.
    fn in_secs(&self) -> (i64, Option<&str>) {
        let ceil = self.at_ms.div_euclid(1000) + i64::from(self.at_ms.rem_euclid(1000) != 0);
        match &self.id {
            Some(id) if self.at_ms.rem_euclid(1000) == 0 => (self.at_ms / 1000, Some(id.as_str())),
            _ => (ceil, None),
        }
    }

    /// Whether `(at_ms, id)` falls before this bound.
    fn admits(&self, at_ms: i64, id: &str) -> bool {
        at_ms < self.at_ms || (at_ms == self.at_ms && self.id.as_deref().is_some_and(|bound| id < bound))
    }
}

/// An id that sorts as text in its store's order.
fn padded(id: i64) -> String {
    format!("{id:020}")
}

/// Read one page. A store that fails is left out and named in `unavailable`.
pub fn read_page(
    sources: &ActivitySources<'_>,
    before: Option<&ActivityCursor>,
    filter: &ActivityFilter,
    limit: u32,
) -> ActivityPage {
    let limit = limit.clamp(1, MAX_PAGE);
    let mut entries = Vec::new();
    let mut unavailable = Vec::new();
    for store in ActivityStore::ALL {
        if !wants_store(filter, store) {
            continue;
        }
        let bound = Bound::for_store(before, store);
        let read = match store {
            ActivityStore::Agent => sources
                .main
                .ok_or(())
                .and_then(|conn| read_agent(conn, bound.as_ref(), filter, limit)),
            ActivityStore::Proposals => sources
                .main
                .ok_or(())
                .and_then(|conn| read_proposals(conn, bound.as_ref(), filter, limit)),
            ActivityStore::Operations => match sources.operations {
                None => Err(()),
                Some(None) => Ok(Vec::new()),
                Some(Some(conn)) => read_operations(conn, bound.as_ref(), filter, limit),
            },
            ActivityStore::Security => sources
                .security_lines
                .ok_or(())
                .map(|lines| read_security(lines, bound.as_ref(), filter, limit)),
        };
        match read {
            Ok(mut found) => entries.append(&mut found),
            Err(()) => unavailable.push(store),
        }
    }
    entries.sort_by_key(|entry| Reverse(sort_key(&entry.key)));
    entries.truncate(limit as usize);
    let next = if entries.len() == limit as usize {
        entries.last().map(|entry| entry.key.clone())
    } else {
        None
    };
    ActivityPage {
        entries,
        next,
        unavailable,
    }
}

fn sort_key(key: &ActivityCursor) -> (i64, ActivityStore, String) {
    (key.at_ms, key.store, key.id.clone())
}

// ── Filters ──

fn kinds_of(store: ActivityStore) -> &'static [ActivityKindFilter] {
    match store {
        ActivityStore::Agent => &[
            ActivityKindFilter::Reads,
            ActivityKindFilter::MemoryWrites,
            ActivityKindFilter::QuietWakes,
        ],
        ActivityStore::Proposals => &[ActivityKindFilter::Proposals],
        ActivityStore::Operations => &[ActivityKindFilter::FileChanges],
        ActivityStore::Security => &[ActivityKindFilter::Security],
    }
}

fn wants_kind(filter: &ActivityFilter, kind: ActivityKindFilter) -> bool {
    filter.kinds.is_empty() || filter.kinds.contains(&kind)
}

fn wants_store(filter: &ActivityFilter, store: ActivityStore) -> bool {
    kinds_of(store).iter().any(|kind| wants_kind(filter, *kind))
}

fn wants_source(filter: &ActivityFilter, source: &ActivitySource) -> bool {
    if filter.sources.is_empty() {
        return true;
    }
    match source {
        ActivitySource::AskCmdr { .. } => filter.sources.contains(&ActivitySourceFilter::AskCmdr),
        ActivitySource::OutsideClient { .. } => filter.sources.contains(&ActivitySourceFilter::OutsideClients),
        ActivitySource::Person | ActivitySource::Unattributed => false,
    }
}

// ── `agent_activity` ──

fn read_agent(
    conn: &Connection,
    bound: Option<&Bound>,
    filter: &ActivityFilter,
    limit: u32,
) -> Result<Vec<ActivityEntry>, ()> {
    let mut kinds = Vec::new();
    for (wanted, kind) in [
        (ActivityKindFilter::Reads, ActivityKind::FileRead),
        (ActivityKindFilter::MemoryWrites, ActivityKind::MemoryWrite),
        (ActivityKindFilter::QuietWakes, ActivityKind::QuietWake),
    ] {
        if wants_kind(filter, wanted) {
            kinds.push(kind);
        }
    }
    let actors = filter
        .sources
        .iter()
        .map(|source| match source {
            ActivitySourceFilter::AskCmdr => ActivityActor::AskCmdr,
            ActivitySourceFilter::OutsideClients => ActivityActor::OutsideClient,
        })
        .collect();
    let before = bound.map(|bound| {
        let id = bound
            .id
            .as_deref()
            .and_then(|id| id.parse::<i64>().ok())
            .unwrap_or(i64::MIN);
        (bound.at_ms, id)
    });
    let rows = activity_before(conn, before, &ActivityRowFilter { kinds, actors }, limit).map_err(|e| {
        log::warn!(target: "agent::activity", "couldn't read agent_activity: {e}");
    })?;
    Ok(rows.into_iter().map(agent_entry).collect())
}

fn agent_entry(row: StoredActivity) -> ActivityEntry {
    let source = match row.actor {
        ActivityActor::AskCmdr => ActivitySource::AskCmdr { trigger: row.trigger },
        ActivityActor::OutsideClient => ActivitySource::OutsideClient {
            client_name: row.client_name,
        },
    };
    let tool = row.tool.unwrap_or_default();
    let detail = match row.kind {
        ActivityKind::FileRead => ActivityDetail::FileRead {
            tool,
            paths: row.paths,
            path_count: row.path_count,
            text_reach: row.text_reach.unwrap_or(crate::agent::types::TextReach::NoText),
        },
        ActivityKind::MemoryWrite => ActivityDetail::MemoryWrite {
            tool,
            path: row.paths.into_iter().next(),
        },
        ActivityKind::QuietWake => ActivityDetail::QuietWake {
            reason: row.reason,
            folders: row.paths,
            folder_count: row.path_count,
        },
    };
    ActivityEntry {
        key: ActivityCursor {
            at_ms: row.at_ms,
            store: ActivityStore::Agent,
            id: padded(row.id),
        },
        at_ms: row.at_ms,
        source,
        detail,
    }
}

// ── The proposal spine ──

/// Proposal groups by when they were made, with where each stands now. Who made one comes from
/// its sweep's thread: a wake's thread is the wake, any other the chat, and a group whose thread
/// is gone (or that an outside client made, which has none) says it doesn't know.
fn read_proposals(
    conn: &Connection,
    bound: Option<&Bound>,
    filter: &ActivityFilter,
    limit: u32,
) -> Result<Vec<ActivityEntry>, ()> {
    if !filter.sources.is_empty() && !filter.sources.contains(&ActivitySourceFilter::AskCmdr) {
        return Ok(Vec::new());
    }
    let (at, id, unbounded) = match bound {
        None => (i64::MAX, i64::MIN, true),
        Some(bound) => {
            let (secs, id) = bound.in_secs();
            (
                secs,
                id.and_then(|id| id.parse::<i64>().ok()).unwrap_or(i64::MIN),
                false,
            )
        }
    };
    let warn = |e: rusqlite::Error| log::warn!(target: "agent::activity", "couldn't read proposals: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT p.id, p.created_at, p.verb, p.status, p.display_name, p.rationale, p.decided_at,
                    s.conversation_id, c.origin
             FROM proposals p
             JOIN proposal_sets s ON s.id = p.set_id
             LEFT JOIN conversations c ON c.id = s.conversation_id
             WHERE ?1 OR p.created_at < ?2 OR (p.created_at = ?2 AND p.id < ?3)
             ORDER BY p.created_at DESC, p.id DESC LIMIT ?4",
        )
        .map_err(warn)?;
    let mut rows = stmt.query(rusqlite::params![unbounded, at, id, limit]).map_err(warn)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(warn)? {
        let read = || -> rusqlite::Result<Option<ActivityEntry>> {
            let group_id: i64 = row.get(0)?;
            let created: i64 = row.get(1)?;
            let verb: String = row.get(2)?;
            let status: String = row.get(3)?;
            let decided: Option<i64> = row.get(6)?;
            let conversation: Option<i64> = row.get(7)?;
            let origin: Option<String> = row.get(8)?;
            let (Some(verb), Some(status)) = (ProposalVerb::from_token(&verb), ProposalStatus::from_token(&status))
            else {
                return Ok(None);
            };
            let source = match (conversation, origin.as_deref().and_then(ConversationOrigin::from_token)) {
                (None, _) => ActivitySource::Unattributed,
                (Some(_), Some(ConversationOrigin::Notification)) => ActivitySource::AskCmdr {
                    trigger: Some(ActivityTrigger::Wake),
                },
                (Some(_), _) => ActivitySource::AskCmdr {
                    trigger: Some(ActivityTrigger::Chat),
                },
            };
            let at_ms = created.saturating_mul(1000);
            Ok(Some(ActivityEntry {
                key: ActivityCursor {
                    at_ms,
                    store: ActivityStore::Proposals,
                    id: padded(group_id),
                },
                at_ms,
                source,
                detail: ActivityDetail::Proposal {
                    group_id,
                    verb,
                    status,
                    display_name: row.get(4)?,
                    rationale: row.get(5)?,
                    decided_at_ms: decided.map(|secs| secs.saturating_mul(1000)),
                },
            }))
        };
        if let Some(entry) = read().map_err(warn)?
            && wants_source(filter, &entry.source)
        {
            out.push(entry);
        }
    }
    Ok(out)
}

// ── The operation log ──

fn read_operations(
    conn: &Connection,
    bound: Option<&Bound>,
    filter: &ActivityFilter,
    limit: u32,
) -> Result<Vec<ActivityEntry>, ()> {
    let mut initiators = Vec::new();
    if filter.sources.is_empty() || filter.sources.contains(&ActivitySourceFilter::AskCmdr) {
        initiators.extend([Initiator::Agent, Initiator::AgentEdited]);
    }
    if filter.sources.is_empty() || filter.sources.contains(&ActivitySourceFilter::OutsideClients) {
        initiators.push(Initiator::AiClient);
    }
    let secs = bound.map(Bound::in_secs);
    let before = secs.map(|(at, id)| (at, id.unwrap_or("")));
    let rows = cmdr_operation_log::query::operations_started_by(conn, &initiators, before, limit).map_err(|e| {
        log::warn!(target: "agent::activity", "couldn't read the operation log: {e}");
    })?;
    Ok(rows
        .into_iter()
        .map(|op| {
            let at_ms = op.started_at.saturating_mul(1000);
            let source = match op.initiator {
                Initiator::AiClient => ActivitySource::OutsideClient { client_name: None },
                Initiator::Agent | Initiator::AgentEdited => ActivitySource::AskCmdr { trigger: None },
                Initiator::User => ActivitySource::Unattributed,
            };
            ActivityEntry {
                key: ActivityCursor {
                    at_ms,
                    store: ActivityStore::Operations,
                    id: op.op_id.clone(),
                },
                at_ms,
                source,
                detail: ActivityDetail::FileChange {
                    op_id: op.op_id,
                    op_kind: op.kind,
                    archive_subkind: op.archive_subkind,
                    execution_status: op.execution_status,
                    rollback_state: op.rollback_state,
                    nothing_rolled_back: op.nothing_rolled_back,
                    item_count: op.item_count,
                    items_done: op.items_done,
                    items_skipped: op.items_skipped,
                },
            }
        })
        .collect())
}

// ── The security log ──

/// The security log's AI-related lines as entries, newest first. A line that doesn't parse (an older
/// format, a torn write) or that isn't about AI is skipped. Ids are the line's position from the
/// oldest kept line, so they hold still while lines are appended (a rotation renumbers them, which
/// at most repeats or skips a line across one page boundary).
fn read_security(lines: &[String], bound: Option<&Bound>, filter: &ActivityFilter, limit: u32) -> Vec<ActivityEntry> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate().rev() {
        if out.len() >= limit as usize {
            break;
        }
        let Ok(parsed) = serde_json::from_str::<LogLine>(line) else {
            continue;
        };
        let Some((source, event)) = security_activity(&parsed.event) else {
            continue;
        };
        let Some(at_ms) = crate::timestamps::parse_rfc3339(&parsed.at).map(|ts| ts.as_millisecond()) else {
            continue;
        };
        let id = format!("{index:010}");
        if bound.is_some_and(|bound| !bound.admits(at_ms, &id)) || !wants_source(filter, &source) {
            continue;
        }
        out.push(ActivityEntry {
            key: ActivityCursor {
                at_ms,
                store: ActivityStore::Security,
                id,
            },
            at_ms,
            source,
            detail: ActivityDetail::Security { event },
        });
    }
    // Lines are written in `record` order, but the stamp is taken at `record` time on whichever
    // thread called it, so two close lines can land a millisecond out of order.
    out.sort_by_key(|entry| Reverse(sort_key(&entry.key)));
    out
}

/// The view's word for a security event, and who it was about; `None` for events that aren't about
/// AI or outside clients (updates, SMB, policy, state files).
pub(super) fn security_activity(event: &SecurityEvent) -> Option<(ActivitySource, SecurityActivity)> {
    let outside = ActivitySource::OutsideClient { client_name: None };
    Some(match event {
        SecurityEvent::CloudAiConsentGiven => (ActivitySource::Person, SecurityActivity::CloudAiConsentGiven),
        SecurityEvent::CloudAiConsentWithdrawn => (ActivitySource::Person, SecurityActivity::CloudAiConsentWithdrawn),
        SecurityEvent::McpServerTurnedOn { by } => (
            ActivitySource::Person,
            SecurityActivity::McpServerTurnedOn { by: switched_by(*by) },
        ),
        SecurityEvent::McpServerTurnedOff { by } => (
            ActivitySource::Person,
            SecurityActivity::McpServerTurnedOff { by: switched_by(*by) },
        ),
        SecurityEvent::McpContentRead { tool } => (
            outside,
            SecurityActivity::McpContentRead {
                tool: content_tool(*tool),
            },
        ),
        SecurityEvent::McpRejectionsStarted { reason } => (
            outside,
            SecurityActivity::McpRejectionsStarted {
                reason: rejection(*reason),
            },
        ),
        SecurityEvent::McpRejectionsEnded { reason, count } => (
            outside,
            SecurityActivity::McpRejectionsEnded {
                reason: rejection(*reason),
                count: *count,
            },
        ),
        SecurityEvent::ContentRefusalsStarted { tool, reason } => (
            ActivitySource::Unattributed,
            SecurityActivity::ContentRefusalsStarted {
                tool: content_tool(*tool),
                reason: protected(*reason),
            },
        ),
        SecurityEvent::ContentRefusalsEnded { tool, reason, count } => (
            ActivitySource::Unattributed,
            SecurityActivity::ContentRefusalsEnded {
                tool: content_tool(*tool),
                reason: protected(*reason),
                count: *count,
            },
        ),
        SecurityEvent::ManagedPolicyApplied { .. }
        | SecurityEvent::UpdateInstalled { .. }
        | SecurityEvent::UpdateRefusedByPolicy { .. }
        | SecurityEvent::UpdateSignatureInvalid { .. }
        | SecurityEvent::SmbSignatureRejectionsStarted { .. }
        | SecurityEvent::SmbSignatureRejectionsEnded { .. }
        | SecurityEvent::SmbNegotiationRejectionsStarted { .. }
        | SecurityEvent::SmbNegotiationRejectionsEnded { .. }
        | SecurityEvent::RecordingTurnedOn { .. }
        | SecurityEvent::RecordingTurnedOff { .. }
        | SecurityEvent::StateFileRecovered { .. }
        | SecurityEvent::AgentGrantsSetAside { .. } => return None,
    })
}

fn switched_by(by: SecurityInitiator) -> ActivityMcpSwitchedBy {
    match by {
        SecurityInitiator::User => ActivityMcpSwitchedBy::Person,
        SecurityInitiator::Launch => ActivityMcpSwitchedBy::Launch,
    }
}

fn content_tool(tool: ContentTool) -> ActivityContentTool {
    match tool {
        ContentTool::InspectFile => ActivityContentTool::InspectFile,
        ContentTool::ImageFacts => ActivityContentTool::ImageFacts,
        ContentTool::SearchPhotos => ActivityContentTool::SearchPhotos,
        ContentTool::MultiRename => ActivityContentTool::MultiRename,
        ContentTool::CmdrLogs => ActivityContentTool::CmdrLogs,
        ContentTool::AboutItem => ActivityContentTool::AboutItem,
        ContentTool::FindCopies => ActivityContentTool::FindCopies,
        ContentTool::AboutVerdict => ActivityContentTool::AboutVerdict,
    }
}

fn rejection(reason: McpRejection) -> ActivityMcpRejection {
    match reason {
        McpRejection::MissingToken => ActivityMcpRejection::MissingToken,
        McpRejection::WrongToken => ActivityMcpRejection::WrongToken,
        McpRejection::NoTokenConfigured => ActivityMcpRejection::NoTokenConfigured,
        McpRejection::ForeignOrigin => ActivityMcpRejection::ForeignOrigin,
    }
}

fn protected(reason: ProtectedContent) -> ActivityProtectedContent {
    match reason {
        ProtectedContent::Credentials => ActivityProtectedContent::Credentials,
        ProtectedContent::BrowserData => ActivityProtectedContent::BrowserData,
        ProtectedContent::MessageStore => ActivityProtectedContent::MessageStore,
        ProtectedContent::CmdrData => ActivityProtectedContent::CmdrData,
        ProtectedContent::PrivateKey => ActivityProtectedContent::PrivateKey,
    }
}
