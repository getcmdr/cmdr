//! The `cmdr://` views, `app_state`, and what `await` watches, for a caller working under a grant: what's
//! outside is left out, and no view says that something was.
//!
//! - **A view says only what's listed here.** Each one is put together from the parts that were judged,
//!   ❌ never cut out of the whole view: a section somebody adds to `cmdr://state` stays out of this one
//!   until it's judged too, and a view nobody wrote an arm for refuses.
//! - **A pane is judged where it physically is**, by the door every path goes through, and its rows by
//!   their names in that folder.
//! - **What a view leaves out is decided by the grant alone**, ❌ never by what is there: a withheld pane
//!   reads the same whatever it shows, and a number that counts places outside (a folder's size, a volume's
//!   space, an index's entries, the push counter) is in no view.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_agent_tools::{CallCtx, GrantedGround, Host, jobs};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::VolumeId;
use cmdr_grants::Containment;
use cmdr_operation_log::types::OperationId;
use serde_json::json;
use tauri::{AppHandle, Manager, Runtime};

use super::operations;
use super::panes::{build_pane_yaml_with_options, tab_lines};
use super::volumes::{self, VolumeSummary};
use super::{ResourceContent, ResourceError, StateOptions, favorites, importance, indexing};
use crate::grants::scope::AgentScope;
use crate::tools::agent_path::scoped::ScopedDoor;
use crate::tools::policy::Refusal;
use crate::tools::{ToolCtx, ToolError, hosted, refusal_tokens};
use crate::ui_state::dialog_state::SoftDialogTracker;
use crate::ui_state::pane_state::{PaneFileEntry, PaneSelection, PaneState, PaneStateStore, TabInfo};

/// The dialogs that ask the person about an agent. None is an agent's to open or close, so the list of the ones
/// it can use leaves them out; an open one is said like any other ([`open_dialogs`]).
const THE_PERSONS_OWN_DIALOGS: [&str; 2] = ["agent-grant", "tool-ask"];

/// The settings a view under a grant lists, by type: the ones whose value is one of a fixed set, or a
/// number. A text, or a list of them, can hold a path. ❗ By type, ❌ never by looking at the value: which
/// ones are missing would say what's in them.
const SETTING_TYPES_THAT_HOLD_NO_PATH: [&str; 4] = ["boolean", "number", "enum", "duration"];

/// The orders a pane's rows stand in by what they're called, as the pane pushes them. Nothing pushed yet is by name.
const ORDERS_BY_NAME: [&str; 3] = ["", "name", "ext"];

/// One granted call's judge of what the app shows.
pub(crate) struct GrantedViews<'a> {
    scope: &'a AgentScope,
    door: ScopedDoor<'a>,
    host: Arc<Host>,
    call: CallCtx,
}

/// A pane as the caller may see it.
pub(crate) struct SeenPane {
    /// The tabs that are inside, whether or not the pane is.
    tabs: Vec<TabInfo>,
    /// The pane, with those tabs, or `None` when its folder is outside.
    shown: Option<PaneState>,
    /// Which of its rows are links, or may be: a row says that and nothing of what it leads to.
    links: Vec<bool>,
}

impl<'a> GrantedViews<'a> {
    /// The judge for a call working under `scope`.
    ///
    /// # Errors
    ///
    /// When the host can't vouch for any place right now.
    pub(crate) async fn open<R: Runtime>(
        app: &AppHandle<R>,
        ctx: &ToolCtx,
        scope: &'a AgentScope,
    ) -> Result<Self, ToolError> {
        let host = hosted::host(app);
        Ok(Self {
            door: ScopedDoor::open(scope, &host).await?,
            scope,
            host,
            call: hosted::call_ctx(ctx),
        })
    }

    /// Whether `path`, one the app holds, is inside: where it physically is, links followed.
    pub(crate) async fn holds(&self, path: &str) -> bool {
        self.door.holds(path).await == Some(true)
    }

    /// The place a query's `key` names, or the refusal a tool's path field gets.
    pub(super) async fn place(&self, key: &str, text: &str) -> Result<String, ToolError> {
        self.door.place(key, text).await
    }

    /// The ground this call stands on, for a view that filters rows by name.
    pub(super) fn scope(&self) -> &AgentScope {
        self.scope
    }

    /// Whether anything on the volume is inside. `path` is where the app lists it, which names a cloud
    /// drive: a row of its own on the disk home is on.
    pub(crate) fn covers_volume(&self, volume_id: &str, path: Option<&str>) -> bool {
        !self.scope.roots_on(volume_id).is_empty() || path.is_some_and(|path| self.scope.holds(path))
    }

    /// Whether the caller hears of a volume: one with something inside, or one that's away and its grant covers,
    /// such as a saved server it can connect. `path` as [`Self::covers_volume`] takes it.
    pub(crate) fn lists_volume(&self, volume_id: &str, path: Option<&str>) -> bool {
        self.covers_volume(volume_id, path) || self.scope.covers_away(volume_id)
    }

    /// Which of these operations the caller started.
    pub(crate) async fn started_among(&self, ids: impl IntoIterator<Item = OperationId>) -> HashSet<OperationId> {
        jobs::own_operations(&self.host, &self.call, ids).await
    }

    /// Whether the caller started this operation. One nobody had is one it didn't.
    pub(crate) async fn started(&self, operation_id: &OperationId) -> bool {
        self.started_among([operation_id.clone()]).await.contains(operation_id)
    }

    /// Where a pane's folder physically is, links followed: what its rows are judged under.
    ///
    /// # Errors
    ///
    /// A folder that isn't inside.
    pub(crate) async fn folder_of(&self, pane: &PaneState) -> Result<String, ToolError> {
        self.door.place("pane", &pane.path).await
    }

    /// A pane, as the caller may see it.
    pub(crate) async fn pane(&self, mut pane: PaneState) -> SeenPane {
        let mut tabs = Vec::new();
        for tab in std::mem::take(&mut pane.tabs) {
            if self.holds(&tab.path).await {
                tabs.push(tab);
            }
        }
        let Ok(folder) = self.folder_of(&pane).await else {
            return SeenPane {
                tabs,
                shown: None,
                links: Vec::new(),
            };
        };
        let known = links_in(&pane);
        // One that nothing says isn't a link counts as one.
        let links: Vec<bool> = pane
            .files
            .iter()
            .map(|row| known.get(&row.name) != Some(&false))
            .collect();
        for (row, is_link) in pane.files.iter_mut().zip(&links) {
            row.is_directory &= !is_link;
            self.scrub(&folder, row);
        }
        let (mut pane, mut links) = (pane, links);
        if self.order_tells(&pane, &folder) {
            links = self.put_in_an_order_of_their_own(&mut pane, &folder, links);
        }
        pane.tabs = tabs.clone();
        // It names the share the person tried to open, which isn't this folder.
        pane.mount_error = None;
        SeenPane {
            tabs,
            shown: Some(pane),
            links,
        }
    }

    /// Whether where a pane's rows stand says something of a place outside: one is a link, which stands among the
    /// folders when it leads to one, or they're in the order of a fact a row leaves out (a size, a date, tags), and
    /// one of them has such a fact. By the pane's order and by name, so the answer is the same whatever the facts
    /// are.
    pub(crate) fn order_tells(&self, pane: &PaneState, folder: &str) -> bool {
        let listed = listed(pane);
        if listed.iter().any(|entry| entry.is_symlink) {
            return true;
        }
        let by = pane.sort_fallback.as_deref().unwrap_or(&pane.sort_field);
        if ORDERS_BY_NAME.contains(&by) {
            return false;
        }
        self.scope.leaves_out_below(folder)
            || listed
                .iter()
                .map(|entry| entry.listed_name())
                .any(|name| self.leaves_out_facts_of(folder, &name))
            || pane.files.iter().any(|row| self.leaves_out_facts_of(folder, &row.name))
    }

    /// Whether a row of `folder` is shown without some of its facts: it's outside, or it holds ground outside.
    pub(crate) fn leaves_out_facts_of(&self, folder: &str, name: &str) -> bool {
        // The folder above, and a kind's own action, are no entry of the folder's.
        if name == ".." || cmdr_fs::validation::validate_plain_leaf(name).is_err() {
            return false;
        }
        !self.is_inside(folder, name)
            || self
                .scope
                .leaves_out_below(&format!("{}/{name}", folder.trim_end_matches('/')))
    }

    /// Whether the entry `name` of `folder` is inside, by name.
    pub(crate) fn is_inside(&self, folder: &str, name: &str) -> bool {
        matches!(self.door.entry(folder, name), Some(Containment::Inside(_)))
    }

    /// The links and the rows with facts left out after all the others, by name, and every row numbered as it stands
    /// then: where one stood would say what it leads to, or how its size or date compares. In a folder the window
    /// holds only part of, the row under the cursor alone is listed, if it's no such row: which others are in that
    /// part, and how many, says the same. `list_pane_files` has them all. No `row_revision`, so nobody takes a number
    /// here for the pane's own (`tools/granted.rs` refuses one). Answers `links` in the new order.
    fn put_in_an_order_of_their_own(&self, pane: &mut PaneState, folder: &str, links: Vec<bool>) -> Vec<bool> {
        let whole = pane.loaded_start == 0 && pane.files.len() >= pane.total_files;
        let rows = std::mem::take(&mut pane.files).into_iter().zip(links);
        let (mut own, mut others): (Vec<_>, Vec<_>) = rows
            .enumerate()
            .map(|(at, (row, link))| (pane.loaded_start + at, row, link))
            .partition(|(_, row, is_link)| !is_link && !self.leaves_out_facts_of(folder, &row.name));
        if whole {
            others.sort_by(|(_, a, _), (_, b, _)| a.name.cmp(&b.name));
            own.extend(others);
        } else {
            own.retain(|(at, _, _)| *at == pane.cursor_index);
        }
        let now_at = |was: usize| own.iter().position(|(at, _, _)| *at == was);
        let selected: Vec<usize> = own
            .iter()
            .enumerate()
            .filter(|(_, (was, _, _))| pane.selection.contains(*was))
            .map(|(at, _)| at)
            .collect();
        // One that isn't listed counts, past the end, as one out of the window does.
        let unlisted = pane.selection.len().saturating_sub(selected.len());
        pane.selection = PaneSelection::rows(selected.into_iter().chain((0..unlisted).map(|n| own.len() + n)));
        pane.cursor_index = now_at(pane.cursor_index).unwrap_or(own.len() + unlisted);
        pane.row_revision = None;
        pane.loaded_start = 0;
        pane.loaded_end = own.len();
        let (files, links) = own.into_iter().map(|(_, row, link)| (row, link)).unzip();
        pane.files = files;
        links
    }

    /// Takes out of a row in `folder` what it says of places outside: how much is below it, and, for an entry
    /// that's outside itself, everything but its name and kind.
    fn scrub(&self, folder: &str, row: &mut PaneFileEntry) {
        row.recursive_size = None;
        row.recursive_physical_size = None;
        row.recursive_size_updating = None;
        row.recursive_size_complete = None;
        row.recursive_size_stale = None;
        if !self.is_inside(folder, &row.name) {
            row.size = None;
            row.modified = None;
            row.created = None;
            row.added = None;
            row.tags.clear();
        }
    }
}

/// The listing a pane shows, every entry of it. Empty when it's gone.
fn listed(pane: &PaneState) -> Vec<FileEntry> {
    let listed = pane.volume_id.as_deref().and_then(|volume_id| {
        let folder = crate::app_text::parse_on_volume(&pane.path).ok()?;
        crate::listing_host::listings().cached_entries(&VolumeId::from_wire(volume_id), &folder)
    });
    listed.unwrap_or_default()
}

/// Which of a pane's rows are links, by name, from the listing the pane shows. A pane row doesn't say.
fn links_in(pane: &PaneState) -> HashMap<String, bool> {
    listed(pane)
        .into_iter()
        .map(|entry| (entry.listed_name().into_owned(), entry.is_symlink))
        .collect()
}

impl SeenPane {
    /// The pane, when it's inside.
    pub(crate) fn shown(self) -> Option<PaneState> {
        self.shown
    }

    fn yaml(&self, opts: &StateOptions) -> String {
        match &self.shown {
            Some(pane) => {
                let mut pane = pane.clone();
                for (row, _) in pane.files.iter_mut().zip(&self.links).filter(|(_, is_link)| **is_link) {
                    // How a pane row says "link" to the line that lists it.
                    row.path.push_str(" -> ");
                }
                build_pane_yaml_with_options(&pane, "  ", opts)
            }
            None => {
                let mut lines = tab_lines(&self.tabs, "  ");
                lines.push(format!("  path: {}", refusal_tokens::OUTSIDE_GRANT));
                lines.join("\n")
            }
        }
    }
}

/// A view under a grant. The caller asked `admit` first.
///
/// # Errors
///
/// A view that can't keep to a grant, a place in the query that's outside, or [`ResourceError`]'s own.
pub(super) async fn read<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    scope: &AgentScope,
    uri: &str,
) -> Result<ResourceContent, ToolError> {
    let (base, query) = super::split_uri(uri);
    let unavailable = |detail| ResourceError::Unavailable(detail).into_tool_error();
    let now = indexing::now_unix_seconds();
    let (text, mime_type) = match base {
        "cmdr://state" => {
            let views = GrantedViews::open(app, ctx, scope).await?;
            let yaml = state_yaml(app, &views, &super::parse_state_options(query)).await;
            (yaml.map_err(unavailable)?, "text/yaml")
        }
        "cmdr://dialogs/available" => (dialogs_yaml(app), "text/yaml"),
        "cmdr://indexing" => {
            let views = GrantedViews::open(app, ctx, scope).await?;
            let text = match super::parse_query(query).get("volume") {
                Some(volume_id) => Some(volume_id)
                    .filter(|volume_id| views.covers_volume(volume_id, None))
                    .and_then(|volume_id| indexing::snapshot_volume_indexing(volume_id))
                    .map_or_else(
                        || indexing::no_index_text(volume_id),
                        |found| indexing::build_outline_text(&[found], now),
                    ),
                None => {
                    let mut known = indexing::snapshot_indexing();
                    known.retain(|volume| views.covers_volume(&volume.volume_id, None));
                    indexing::build_outline_text(&known, now)
                }
            };
            (text, "text/plain")
        }
        "cmdr://importance" => {
            let views = GrantedViews::open(app, ctx, scope).await?;
            let data_dir = crate::config::resolved_app_data_dir(app).map_err(unavailable)?;
            let facts = crate::location::facts::now().await;
            let text = importance::granted::build(&data_dir, &facts, &views, super::parse_query(query), now).await?;
            (text, "text/plain")
        }
        "cmdr://settings" => {
            let all = super::resource_round_trip(app, "mcp-get-all-settings", json!({}))
                .await
                .map_err(|_| ResourceError::WindowSilent.into_tool_error())?;
            (settings_without_text(&all), "text/yaml")
        }
        // What went on anywhere, the refusals that kept quiet about it included.
        "cmdr://logs" => return Err(Refusal::UnscopedTool.into_error(base)),
        _ => return Err(ResourceError::UnknownUri(uri.to_string()).into_tool_error()),
    };
    Ok(ResourceContent {
        uri: uri.to_string(),
        mime_type: mime_type.to_string(),
        text,
    })
}

/// `cmdr://state` under a grant. No `generation:`: it counts what the panes pushed, wherever they stood.
async fn state_yaml<R: Runtime>(
    app: &AppHandle<R>,
    views: &GrantedViews<'_>,
    opts: &StateOptions,
) -> Result<String, String> {
    let store = app.try_state::<PaneStateStore>().ok_or("Pane state not available")?;
    let (left, right) = (store.get_left(), store.get_right());
    let mut yaml = String::from("# Only what you've been given access to.\n");
    yaml.push_str(&format!("focused: {}\n", store.get_focused_pane()));
    yaml.push_str(&format!("showHidden: {}\n", left.show_hidden));
    yaml.push_str(&super::background_yaml(crate::background::status()));

    if opts.includes("panes") {
        for (side, pane) in [("left", left), ("right", right)] {
            yaml.push_str(&format!("{side}:\n{}\n", views.pane(pane).await.yaml(opts)));
        }
    }
    if opts.includes("volumes") || opts.includes("favorites") {
        let (rows, timed_out) = volumes::current_listing().await;
        if opts.includes("volumes") {
            // Before anything asks a volume how it stands: one outside that doesn't answer is a wait.
            let inside: Vec<_> = rows
                .iter()
                .filter(|row| views.lists_volume(row.id.as_str(), Some(&row.path)))
                .cloned()
                .collect();
            let known = volumes::snapshot_volumes_from(&inside).await.into_iter();
            let known: Vec<VolumeSummary> = known
                .filter(|volume| views.lists_volume(&volume.id, volume.mount_path.as_deref()))
                .map(|volume| VolumeSummary { space: None, ..volume })
                .collect();
            yaml.push_str(&volumes::build_volumes_yaml(&known));
        }
        if opts.includes("favorites") {
            let mut inside = Vec::new();
            for favorite in favorites::of_listing(&rows, timed_out) {
                if views.holds(&favorite.path).await {
                    inside.push(favorite);
                }
            }
            yaml.push_str(&favorites::build_favorites_yaml(&inside));
        }
    }
    if opts.includes("dialogs") {
        yaml.push_str(&super::dialogs_section(&open_dialogs(app, views).await));
    }
    if opts.includes("listings") {
        let mut inside = Vec::new();
        for listing in crate::listing_host::listings().summaries() {
            if views.holds(&listing.path.wire()).await {
                inside.push(listing);
            }
        }
        yaml.push_str(&super::build_listings_yaml(&inside));
    }
    if opts.includes("operations") {
        let queue = views.host.engine().map(operations::snapshot_operations_of);
        let mut queue = queue.unwrap_or_default();
        let ids = queue
            .iter()
            .map(|row| OperationId::from_wire(row.snapshot.operation_id.as_str()));
        let own = views.started_among(ids).await;
        queue.retain(|row| own.contains(row.snapshot.operation_id.as_str()));
        yaml.push_str(&operations::build_operations_yaml(&queue, super::now_unix_ms()));
    }
    // No `recentErrors`: the app keeps the last few of everybody's, so which ones are still there says how many
    // folders outside didn't list.
    Ok(yaml)
}

/// The dialogs and windows that are open, each by its kind, whoever opened it: an agent has to know what the
/// app is showing (David, 2026-12-25). ❗ What one is about (the file, the archive that's asking, whose operation it
/// holds) is said only where that's the caller's.
async fn open_dialogs<R: Runtime>(app: &AppHandle<R>, views: &GrantedViews<'_>) -> Vec<String> {
    let mut entries = Vec::new();
    let windows = app.webview_windows();
    if windows.contains_key("settings") {
        entries.push(by_kind("settings"));
    }
    let (mut viewed, mut unnamed) = (Vec::new(), Vec::new());
    for path in windows
        .iter()
        .filter(|(label, _)| label.starts_with("viewer-"))
        .filter_map(|(_, window)| super::extract_viewer_path(window))
    {
        match views.holds(&path).await {
            true => viewed.push(super::file_viewer_entry(&path)),
            false => unnamed.push(by_kind("file-viewer")),
        }
    }
    // The ones with no name last: one between two others would say where its path sorts.
    viewed.sort_unstable();
    entries.append(&mut viewed);
    entries.append(&mut unnamed);
    let Some(tracker) = app.try_state::<SoftDialogTracker>() else {
        return entries;
    };
    for dialog in tracker.get_open_types() {
        let prompt = app
            .try_state::<crate::ui_state::ArchivePasswordPromptStore>()
            .and_then(|store| store.get())
            .filter(|_| dialog == "archive-password");
        let Some(mut prompt) = prompt else {
            entries.push(by_kind(&dialog));
            continue;
        };
        if !views.holds(&prompt.archive_path).await {
            entries.push(by_kind(&dialog));
            continue;
        }
        if let Some(id) = prompt.operation_id.take() {
            let started = views.started(&OperationId::from_wire(id.as_str())).await;
            prompt.operation_id = started.then_some(id);
        }
        entries.push(super::format_archive_password_dialog(&prompt));
    }
    entries
}

/// An open dialog, and nothing of what it's about.
fn by_kind(dialog: &str) -> String {
    format!("  - type: {dialog}")
}

fn dialogs_yaml<R: Runtime>(app: &AppHandle<R>) -> String {
    let mut known = app
        .try_state::<SoftDialogTracker>()
        .map(|tracker| tracker.get_known_dialogs())
        .unwrap_or_default();
    known.retain(|dialog| !THE_PERSONS_OWN_DIALOGS.contains(&dialog.id.as_str()));
    super::format_available_dialogs_yaml(&known)
}

/// The settings view the window builds, without every setting that can hold a text
/// ([`SETTING_TYPES_THAT_HOLD_NO_PATH`]). Each value sits on one line, as JSON, so a setting is its `- id:`
/// line and the deeper ones under it. The shortcuts, which come after, hold keys alone.
fn settings_without_text(all: &str) -> String {
    let (settings, shortcuts) = all.split_once("\nshortcuts:").unwrap_or((all, ""));
    let holds_no_path = |setting: &[&str]| {
        let mut kinds = setting.iter().filter_map(|line| line.strip_prefix("    type: "));
        kinds
            .next()
            .is_some_and(|kind| SETTING_TYPES_THAT_HOLD_NO_PATH.contains(&kind))
    };
    let mut kept: Vec<&str> = Vec::new();
    let mut lines = settings.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.starts_with("  - id: ") {
            kept.push(line);
            continue;
        }
        let mut setting = vec![line];
        while let Some(more) = lines.next_if(|line| line.starts_with("    ")) {
            setting.push(more);
        }
        if holds_no_path(&setting) {
            kept.extend(setting);
        }
    }
    let mut text = kept.join("\n");
    if !shortcuts.is_empty() {
        text.push_str("\n\nshortcuts:");
        text.push_str(shortcuts);
    }
    text
}
