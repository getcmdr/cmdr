//! The agent's tools over a world handed in, with no app: what a synthetic home answers them from
//! (`crates/cmdr-agent/src/home_eval/`). Compiled for tests alone.
//!
//! Every call runs the tool's own parsing, placing, checking, and shaping; only where the facts, the index, the bytes,
//! and the store come from differs. A tool that needs the running app (a pane, a dialog, a phone, the photo index) has
//! no answer here, and [`execute`] says so with `None` rather than making one up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_agent_memory::MemoryStore;
use cmdr_agent_tools::place::VolumeFacts;
use cmdr_agent_tools::{CallCtx, Host};
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_suggested_ops::SelectorIndex;
use serde_json::Value;

use crate::suggestions::ProposeWorld;
use crate::{ToolError, ToolId, ToolResult};

/// What's at a path of the world.
pub enum Contents {
    Nothing,
    Folder,
    /// A file: a real copy of its bytes to open, and when it says it last changed (unix seconds).
    File {
        copy: PathBuf,
        modified: Option<u64>,
    },
}

/// Everything the tools hear of.
pub struct World<'a> {
    /// Unix seconds.
    pub now: i64,
    pub facts: &'a VolumeFacts,
    /// The one volume every file is on, and its id.
    pub volume: &'a Arc<dyn Volume>,
    pub volume_id: &'a VolumeId,
    /// What a selector resolves over.
    pub selectors: &'a (dyn SelectorIndex + Sync),
    /// The index, the search, and the calendar the path-addressed reads answer from.
    pub host: &'a Host,
    pub call: &'a CallCtx,
    pub contents: &'a (dyn Fn(&str) -> Contents + Sync),
    /// Every file of exactly this many bytes.
    pub same_size: &'a (dyn Fn(u64) -> Vec<String> + Sync),
    /// `main.db`, and the thread a proposal records.
    pub db_path: &'a Path,
    pub conversation_id: i64,
    pub memory: &'a MemoryStore,
    /// Where the folder scores would be.
    pub data_dir: &'a Path,
}

/// A one-page PDF that draws `text`, for `inspect_file`'s real reader.
pub fn authored_pdf(text: &str) -> Vec<u8> {
    use crate::read::inspect::fixture::{author_pdf, pdf_bytes, text_page};
    pdf_bytes(author_pdf(&[text_page(text)], None))
}

/// Runs `tool`, or `None` when only the running app can answer it.
///
/// ❗ It neither asks `admit` nor checks the schema: the caller's gate does, as `execute_tool`'s callers' does.
pub async fn execute(world: &World<'_>, tool: &ToolId, params: &Value) -> Option<ToolResult> {
    let read = || cmdr_main_db::open_read_connection(world.db_path).map_err(|e| ToolError::internal(e.to_string()));
    let hosted = |answer: cmdr_agent_tools::ToolAnswer| crate::hosted::tool_result(answer);
    let (host, call) = (world.host, world.call);
    Some(match tool {
        ToolId::ListDir => hosted(cmdr_agent_tools::read::list_dir(host, call, params).await),
        ToolId::FolderSizes => hosted(cmdr_agent_tools::read::folder_sizes(host, call, params).await),
        ToolId::Search => hosted(cmdr_agent_tools::read::search(host, call, params).await),
        ToolId::ListVolumes => crate::read::volumes::volumes_over(world.facts),
        ToolId::ImportantFolders => {
            crate::read::importance::important_folders_on(world.data_dir, world.facts, params, world.now.unsigned_abs())
        }
        ToolId::InspectFile => crate::read::inspect::fixture::inspect_over(params, world.volume_id, world.contents),
        ToolId::FindCopies => {
            let index = world.host.index_reads()?.volume_status(world.volume_id);
            crate::actions::find_copies::find_copies_over(params, world.facts, world.volume, index, world.same_size)
                .await
        }
        ToolId::ProposeSuggestions => {
            let over = ProposeWorld {
                now: world.now,
                facts: world.facts,
                volume: world.volume,
                index: world.selectors,
            };
            crate::suggestions::propose_over(world.db_path, world.conversation_id, params, &over).await
        }
        ToolId::ListSuggestions => read().and_then(|conn| crate::suggestions::list_over(&conn, params)),
        ToolId::GetSuggestionGroup => read().and_then(|conn| crate::suggestions::group_over(&conn, params)),
        ToolId::MemoryWrite => crate::memory::write_to(Some(world.memory), params),
        ToolId::MemoryEdit => crate::memory::edit_in(Some(world.memory), params),
        ToolId::NothingToSuggest => Ok(crate::quiet::acknowledged()),
        ToolId::ToolDetails => crate::meta::execute_tool_details(params).await,
        ToolId::UseTool => crate::meta::execute_use_tool(params).await,
        _ => return None,
    })
}
