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
use cmdr_fs::volume::VolumeId;
use cmdr_grants::Containment;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Runtime};

use super::operations;
use super::panes::{build_pane_yaml_with_options, tab_lines};
use super::volumes::{self, VolumeSummary};
use super::{ResourceContent, ResourceError, StateOptions, favorites, importance, indexing};
use crate::grants::scope::AgentScope;
use crate::tools::agent_path::scoped::ScopedDoor;
use crate::tools::policy::Refusal;
use crate::tools::read::state::pane_snapshot;
use crate::tools::read::volumes::{VolumeSnapshot, snapshot_volume_map_over};
use crate::tools::{ToolCtx, ToolError, hosted, refusal_tokens};
use crate::ui_state::dialog_state::SoftDialogTracker;
use crate::ui_state::pane_state::{PaneFileEntry, PaneState, PaneStateStore, TabInfo};

/// The dialogs that ask the person about an agent: none an agent can open, so none it's told of.
const THE_PERSONS_OWN_DIALOGS: [&str; 2] = ["agent-grant", "tool-ask"];

/// The settings a view under a grant lists, by type: the ones whose value is one of a fixed set, or a
/// number. A text, or a list of them, can hold a path. ❗ By type, ❌ never by looking at the value: which
/// ones are missing would say what's in them.
const SETTING_TYPES_THAT_HOLD_NO_PATH: [&str; 4] = ["boolean", "number", "enum", "duration"];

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

    /// Which of these operations the caller started.
    pub(crate) async fn started_among(&self, ids: impl IntoIterator<Item = String>) -> HashSet<String> {
        jobs::own_operations(&self.host, &self.call, ids).await
    }

    /// Whether the caller started this operation. One nobody had is one it didn't.
    pub(crate) async fn started(&self, operation_id: &str) -> bool {
        self.started_among([operation_id.to_string()])
            .await
            .contains(operation_id)
    }

    /// A pane, as the caller may see it.
    pub(crate) async fn pane(&self, mut pane: PaneState) -> SeenPane {
        let mut tabs = Vec::new();
        for tab in std::mem::take(&mut pane.tabs) {
            if self.holds(&tab.path).await {
                tabs.push(tab);
            }
        }
        let Some(folder) = self.door.place("", &pane.path).await.ok() else {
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
        pane.tabs = tabs.clone();
        // It names the share the person tried to open, which isn't this folder.
        pane.mount_error = None;
        SeenPane {
            tabs,
            shown: Some(pane),
            links,
        }
    }

    /// Takes out of a row in `folder` what it says of places outside: how much is below it, and, for an entry
    /// that's outside itself, everything but its name and kind.
    fn scrub(&self, folder: &str, row: &mut PaneFileEntry) {
        row.recursive_size = None;
        row.recursive_physical_size = None;
        row.recursive_size_updating = None;
        row.recursive_size_complete = None;
        row.recursive_size_stale = None;
        if !matches!(self.door.entry(folder, &row.name), Some(Containment::Inside(_))) {
            row.size = None;
            row.modified = None;
            row.created = None;
            row.added = None;
            row.tags.clear();
        }
    }
}

/// Which of a pane's rows are links, by name, from the listing the pane shows. A pane row doesn't say.
fn links_in(pane: &PaneState) -> HashMap<String, bool> {
    let listed = pane.volume_id.as_deref().and_then(|volume_id| {
        let folder = crate::app_text::parse_on_volume(&pane.path).ok()?;
        crate::listing_host::listings().cached_entries(&VolumeId::from_wire(volume_id), &folder)
    });
    listed
        .unwrap_or_default()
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

    fn json(&self) -> Result<Value, ToolError> {
        match &self.shown {
            Some(pane) => serde_json::to_value(pane_snapshot(pane)).map_err(|e| ToolError::internal(e.to_string())),
            None => Ok(json!({ "withheld": refusal_tokens::OUTSIDE_GRANT.to_string() })),
        }
    }
}

/// `app_state` under a grant.
pub(crate) async fn app_state<R: Runtime>(app: &AppHandle<R>, views: &GrantedViews<'_>) -> Result<Value, ToolError> {
    let store = app
        .try_state::<PaneStateStore>()
        .ok_or_else(|| ToolError::internal("Pane state isn't available yet"))?;
    let (left, right) = (views.pane(store.get_left()).await, views.pane(store.get_right()).await);
    let volumes: Vec<VolumeSnapshot> =
        snapshot_volume_map_over(|row| views.covers_volume(row.id.as_str(), Some(&row.path)))
            .await
            .volumes
            .into_iter()
            .filter(|volume| views.covers_volume(&volume.id, volume.root.as_deref()))
            .map(|volume| VolumeSnapshot {
                // How full the whole volume is, and which other ones are the same share.
                total_bytes: None,
                total_human: None,
                available_bytes: None,
                available_human: None,
                same_share_as: Vec::new(),
                ..volume
            })
            .collect();
    Ok(json!({
        "focusedPane": store.get_focused_pane(),
        "left": left.json()?,
        "right": right.json()?,
        "volumes": volumes,
    }))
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
                .filter(|row| views.covers_volume(row.id.as_str(), Some(&row.path)))
                .cloned()
                .collect();
            let known = volumes::snapshot_volumes_from(&inside).await.into_iter();
            let known: Vec<VolumeSummary> = known
                .filter(|volume| views.covers_volume(&volume.id, volume.mount_path.as_deref()))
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
        let ids = queue.iter().map(|row| row.snapshot.operation_id.clone());
        let own = views.started_among(ids).await;
        queue.retain(|row| own.contains(&row.snapshot.operation_id));
        yaml.push_str(&operations::build_operations_yaml(&queue, super::now_unix_ms()));
    }
    if opts.includes("recentErrors") {
        let mut inside = Vec::new();
        for error in crate::ui_state::listing_errors::snapshot() {
            if views.holds(&error.path).await {
                inside.push(error);
            }
        }
        yaml.push_str(&super::build_recent_errors_yaml(&inside));
    }
    Ok(yaml)
}

/// The dialogs and windows that are open, without one about a file outside.
async fn open_dialogs<R: Runtime>(app: &AppHandle<R>, views: &GrantedViews<'_>) -> Vec<String> {
    let mut entries = Vec::new();
    let windows = app.webview_windows();
    if windows.contains_key("settings") {
        entries.push("  - type: settings".to_string());
    }
    for path in windows
        .iter()
        .filter(|(label, _)| label.starts_with("viewer-"))
        .filter_map(|(_, window)| super::extract_viewer_path(window))
    {
        if views.holds(&path).await {
            entries.push(super::file_viewer_entry(&path));
        }
    }
    let Some(tracker) = app.try_state::<SoftDialogTracker>() else {
        return entries;
    };
    let open = tracker.get_open_types();
    for dialog in open.iter().filter(|dialog| *dialog != THE_PERSONS_OWN_DIALOGS[0]) {
        if dialog != "archive-password" {
            entries.push(format!("  - type: {dialog}"));
            continue;
        }
        let prompt = app
            .try_state::<crate::ui_state::ArchivePasswordPromptStore>()
            .and_then(|store| store.get());
        // It names the archive that's asking, so with no telling which that is, it isn't said.
        let Some(mut prompt) = prompt else { continue };
        if !views.holds(&prompt.archive_path).await {
            continue;
        }
        if let Some(id) = prompt.operation_id.take() {
            prompt.operation_id = if views.started(&id).await { Some(id) } else { None };
        }
        entries.push(super::format_archive_password_dialog(&prompt));
    }
    entries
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
