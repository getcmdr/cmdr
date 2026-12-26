//! The activity view's IPC shapes: one entry type over every store the view merges, the keyset
//! cursor that pages them, and the filter.

use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, OpKind, RollbackState};
use serde::{Deserialize, Serialize};

use crate::agent::types::{ActivityTrigger, TextReach};
use cmdr_main_db::types::{ProposalStatus, ProposalVerb};

/// Which store an entry came from. The ORDER is the tie-break rank inside one millisecond, so
/// reordering the variants changes how a page splits ties (`page.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityStore {
    /// `main.db`'s `agent_activity`: reads, memory writes, quiet wakes.
    Agent,
    /// `main.db`'s proposal spine: what the agent offered, and what the user answered.
    Proposals,
    /// `operation-log.db`: file changes an agent or an outside client started.
    Operations,
    /// `security-events.jsonl`: consent, the MCP server, refused clients, content reads and refusals.
    Security,
}

impl ActivityStore {
    pub const ALL: [ActivityStore; 4] = [
        ActivityStore::Agent,
        ActivityStore::Proposals,
        ActivityStore::Operations,
        ActivityStore::Security,
    ];
}

/// Where a page starts: the key of the last entry the previous page returned. Opaque to the
/// frontend, which only hands it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityCursor {
    pub at_ms: i64,
    pub store: ActivityStore,
    /// The entry's id inside its store, padded so ids of one store sort as text.
    pub id: String,
}

/// Who did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ActivitySource {
    /// Ask Cmdr. `trigger` is `None` where the store doesn't say which kind of turn (a file change).
    AskCmdr { trigger: Option<ActivityTrigger> },
    /// An outside MCP client, by its own name once it can give one (#1213).
    OutsideClient { client_name: Option<String> },
    /// The person, in Settings (consent, the MCP server switch).
    Person,
    /// The store doesn't say who: a proposal whose thread is gone, or a content refusal (the
    /// security log keys those by tool only).
    Unattributed,
}

/// The content-reading tools the security log names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityContentTool {
    InspectFile,
    ImageFacts,
    SearchPhotos,
    MultiRename,
    CmdrLogs,
    AboutItem,
    FindCopies,
    AboutVerdict,
}

/// Why a read of protected contents was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityProtectedContent {
    Credentials,
    BrowserData,
    MessageStore,
    CmdrData,
    PrivateKey,
}

/// Why the MCP server turned a request away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityMcpRejection {
    MissingToken,
    WrongToken,
    NoTokenConfigured,
    ForeignOrigin,
}

/// Who switched the MCP server: the person in Settings, or Cmdr at launch from the saved setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityMcpSwitchedBy {
    Person,
    Launch,
}

/// The security log events the activity view shows: the ones about AI and outside clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "event", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SecurityActivity {
    CloudAiConsentGiven,
    CloudAiConsentWithdrawn,
    McpServerTurnedOn {
        by: ActivityMcpSwitchedBy,
    },
    McpServerTurnedOff {
        by: ActivityMcpSwitchedBy,
    },
    /// An outside client read file contents (direct mode only). The log never names the path.
    McpContentRead {
        tool: ActivityContentTool,
    },
    McpRejectionsStarted {
        reason: ActivityMcpRejection,
    },
    McpRejectionsEnded {
        reason: ActivityMcpRejection,
        count: u64,
    },
    ContentRefusalsStarted {
        tool: ActivityContentTool,
        reason: ActivityProtectedContent,
    },
    ContentRefusalsEnded {
        tool: ActivityContentTool,
        reason: ActivityProtectedContent,
        count: u64,
    },
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ActivityDetail {
    /// A tool read file contents. ❌ Never the contents: the paths (up to 50), how many there were,
    /// and where the text went.
    FileRead {
        tool: String,
        paths: Vec<String>,
        path_count: u64,
        text_reach: TextReach,
    },
    /// The agent wrote or edited a note in its memory folder. ❌ Never what it wrote.
    MemoryWrite {
        tool: String,
        path: Option<String>,
    },
    /// A wake looked and chose to say nothing. `reason` is the model's own short sentence.
    QuietWake {
        reason: Option<String>,
        folders: Vec<String>,
        folder_count: u64,
    },
    /// A proposal group, with where it stands now.
    Proposal {
        group_id: i64,
        verb: ProposalVerb,
        status: ProposalStatus,
        display_name: String,
        rationale: Option<String>,
        decided_at_ms: Option<i64>,
    },
    /// A file change in the operation log. Carries what the operation log's own one-line summary
    /// is made of (`archive_subkind`, `items_done`, `items_skipped`), so the view words it the way that dialog does.
    FileChange {
        op_id: String,
        op_kind: OpKind,
        archive_subkind: Option<ArchiveSubkind>,
        execution_status: ExecutionStatus,
        rollback_state: RollbackState,
        nothing_rolled_back: bool,
        item_count: u64,
        items_done: u64,
        items_skipped: Option<u64>,
    },
    Security {
        event: SecurityActivity,
    },
}

/// One row of the activity view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    /// This entry's place in the order; hand the last one back as `before` for the next page.
    pub key: ActivityCursor,
    pub at_ms: i64,
    pub source: ActivitySource,
    pub detail: ActivityDetail,
}

/// The view's filter chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKindFilter {
    Reads,
    MemoryWrites,
    QuietWakes,
    Proposals,
    FileChanges,
    Security,
}

/// Who to show. Person and unattributed entries show only when this is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivitySourceFilter {
    AskCmdr,
    OutsideClients,
}

/// Empty lists mean everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityFilter {
    pub kinds: Vec<ActivityKindFilter>,
    pub sources: Vec<ActivitySourceFilter>,
}

/// One page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPage {
    pub entries: Vec<ActivityEntry>,
    /// Where the next page starts, `None` when this one reached the end.
    pub next: Option<ActivityCursor>,
    /// Stores this page couldn't read, so the view can say what it's missing instead of showing a
    /// shorter history as the whole one.
    pub unavailable: Vec<ActivityStore>,
}

/// The activity history moved in `store`. Carries no path or content: it crosses to every window.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "activity-changed")]
pub struct ActivityChanged {
    pub store: ActivityStore,
}
