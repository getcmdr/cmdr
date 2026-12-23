//! Where the window's panes are at the moment a granted call is judged, and one such call at a time.
//!
//! The mirror (`PaneStateStore`) trails the window by a debounce, a pane that lists nothing to agents
//! doesn't mirror at all, and `set_focused_pane` can run ahead of the window. An agent could work in
//! those gaps, so a granted pane call is judged by what the window says when it's asked.

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Runtime};
use tokio::sync::{Mutex, MutexGuard};

use crate::tools::ToolError;
use crate::tools::actions::{ROUND_TRIP_TIMEOUT_SECS, mcp_round_trip_parsed};
use crate::tools::policy::{CallFacts, Refusal, ToolCtx};
use crate::tools::registry::{Access, Reach};
use crate::ui_state::PaneStateStore;
use crate::ui_state::pane_state::PaneState;

/// Both panes as the window has them, and which one it acts on when a tool names none.
pub(super) struct Panes {
    focused: &'static str,
    left: PaneState,
    right: PaneState,
}

/// What the window answers: the folder each pane is in, and the focused one.
#[derive(Deserialize)]
struct Told {
    focused: String,
    left: String,
    right: String,
}

impl Panes {
    /// Asks the window to push both panes and their tabs, and to say where they are. A pane its mirror
    /// contradicts reads as one that never said where it stands. `None` with no window, or one that
    /// doesn't answer.
    pub(super) async fn now<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
        let told = mcp_round_trip_parsed(app, "mcp-panes-now", json!({}), ROUND_TRIP_TIMEOUT_SECS, parse)
            .await
            .ok()?;
        let store = app.try_state::<PaneStateStore>()?;
        let as_told = |mut mirrored: PaneState, path: &str| {
            if mirrored.path != path {
                mirrored.path.clear();
            }
            mirrored
        };
        Some(Self {
            focused: match told.focused.as_str() {
                "left" => "left",
                "right" => "right",
                _ => return None,
            },
            left: as_told(store.get_left(), &told.left),
            right: as_told(store.get_right(), &told.right),
        })
    }

    /// The pane a tool names, else the focused one, and its id. `None` for one that hasn't said where it
    /// stands.
    pub(super) fn target(&self, pane: Option<&str>) -> Option<(&'static str, &PaneState)> {
        let (id, state) = match pane.unwrap_or(self.focused) {
            "left" => ("left", &self.left),
            "right" => ("right", &self.right),
            _ => return None,
        };
        (!state.path.is_empty()).then_some((id, state))
    }
}

fn parse(payload: &str, expected_id: &str) -> Option<Result<Told, ToolError>> {
    let answer = serde_json::from_str::<Value>(payload).ok()?;
    if answer.get("requestId").and_then(Value::as_str) != Some(expected_id) {
        return None;
    }
    let told = answer
        .get("ok")
        .and_then(Value::as_bool)
        .filter(|ok| *ok)
        .and_then(|_| serde_json::from_value(answer).ok());
    Some(told.ok_or_else(|| ToolError::internal("Cmdr's window couldn't say where its panes are")))
}

/// Holds the panes still between a granted call's judgement and its end, as far as other agents go: each
/// of two calls at once can be fine, and both together (two steps back) land outside.
static PANE_TURN: Mutex<()> = Mutex::const_new(());

/// The turn of a call that acts on the panes, `None` for one that doesn't, or has no grant. ❗ Not a
/// `Sensitive` one: a person can take minutes to answer, and its handler checks what it was judged by
/// (`ToolCtx::refuse_if_the_pane_moved`).
///
/// # Errors
///
/// `paneUnknown` when the client goes away while another call has the turn.
pub(in crate::tools) async fn pane_turn(
    ctx: &ToolCtx,
    facts: &CallFacts,
    name: &str,
) -> Result<Option<MutexGuard<'static, ()>>, ToolError> {
    let moves_panes = facts.reach == Reach::Pane || facts.access == Access::AppState;
    if ctx.scope().is_none() || !moves_panes || facts.access == Access::Sensitive {
        return Ok(None);
    }
    tokio::select! {
        turn = PANE_TURN.lock() => Ok(Some(turn)),
        () = ctx.cancel.cancelled() => Err(Refusal::PaneUnknown.into_error(name)),
    }
}
