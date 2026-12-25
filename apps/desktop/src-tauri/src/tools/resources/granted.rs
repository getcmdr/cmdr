//! What the app shows, for a caller working under a grant: what's outside is left out, and nothing says that
//! something was.
//!
//! - **A pane is judged where it physically is**, by the door every path goes through.
//! - **What's left out is decided by the grant alone**, ❌ never by what is there: a pane outside reads the
//!   same whatever it shows.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_agent_tools::{CallCtx, GrantedGround, Host, jobs};
use cmdr_fs::volume::VolumeId;
use tauri::{AppHandle, Runtime};

use crate::grants::scope::AgentScope;
use crate::tools::agent_path::scoped::ScopedDoor;
use crate::tools::{ToolCtx, ToolError, hosted};
use crate::ui_state::pane_state::PaneState;

/// One granted call's judge of what the app shows.
pub(crate) struct GrantedViews<'a> {
    scope: &'a AgentScope,
    door: ScopedDoor<'a>,
    host: Arc<Host>,
    call: CallCtx,
}

/// A pane as the caller may see it.
pub(crate) struct SeenPane {
    /// The pane, or `None` when its folder is outside.
    shown: Option<PaneState>,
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
        if self.door.place("", &pane.path).await.is_err() {
            return SeenPane { shown: None };
        }
        let known = links_in(&pane);
        for row in &mut pane.files {
            // One that nothing says isn't a link counts as one.
            row.is_directory &= known.get(&row.name) == Some(&false);
        }
        SeenPane { shown: Some(pane) }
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
}
