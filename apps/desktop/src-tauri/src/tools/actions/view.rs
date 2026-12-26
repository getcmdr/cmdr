//! View tool handlers (toggle_hidden, set_view_mode, sort).

use crate::tools::from_app::from_app;
use std::time::Duration;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use super::{AckSignal, DEFAULT_ACK_TIMEOUT, PaneStateStore, ToolError, ToolResult, snapshot_generation, wait_for_ack};
use cmdr_ui_state::pane_state::PaneListing;

/// Execute toggle_hidden command. Ack: pane generation advances when the FE re-pushes
/// state with the new visibility flag.
pub async fn execute_toggle_hidden<R: Runtime>(app: &AppHandle<R>) -> ToolResult {
    let pre_gen = snapshot_generation(app);
    let result = (from_app().window.toggle_hidden)().map_err(ToolError::internal)?;
    wait_for_ack(
        app,
        AckSignal::GenerationAdvanced { from: pre_gen },
        DEFAULT_ACK_TIMEOUT,
    )
    .await?;
    let state = if result { "visible" } else { "hidden" };
    Ok(json!(format!("OK: Hidden files now {state}")))
}

/// Execute set_view_mode command. Ack: pane generation advances.
pub async fn execute_set_view_mode<R: Runtime>(app: &AppHandle<R>, params: &Value) -> ToolResult {
    let pane = params
        .get("pane")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'pane' parameter"))?;
    let mode = params
        .get("mode")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'mode' parameter"))?;

    if !["left", "right"].contains(&pane) {
        return Err(ToolError::invalid_params("pane must be 'left' or 'right'"));
    }
    if !["brief", "full"].contains(&mode) {
        return Err(ToolError::invalid_params("mode must be 'brief' or 'full'"));
    }

    let mut already_there = false;
    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.set_focused_pane(pane.to_string());
        let state = if pane == "left" {
            store.get_left()
        } else {
            store.get_right()
        };
        already_there = state.view_mode == mode;
    }

    // Nothing changes, so the frontend pushes nothing, and waiting would call a pane already in
    // this view an unknown outcome. The event still goes out, in case this copy of the state lags.
    let pre_gen = snapshot_generation(app);
    app.emit("mcp-set-view-mode", json!({"pane": pane, "mode": mode}))?;
    if !already_there {
        wait_for_ack(
            app,
            AckSignal::GenerationAdvanced { from: pre_gen },
            DEFAULT_ACK_TIMEOUT,
        )
        .await?;
    }
    Ok(json!(format!("OK: Set {pane} pane to {mode} view")))
}

/// Execute unified sort command. Ack: pane generation advances (the FE re-orders and
/// re-pushes state). A sort by tags can be held until every row's tags are read: it waits
/// [`TAG_HOLD_BUDGET`] for that, then answers `status: "readingTags"`.
pub async fn execute_sort<R: Runtime>(app: &AppHandle<R>, params: &Value) -> ToolResult {
    let pane = params
        .get("pane")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'pane' parameter"))?;
    let by = params
        .get("by")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'by' parameter"))?;
    let order = params
        .get("order")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'order' parameter"))?;

    if !["left", "right"].contains(&pane) {
        return Err(ToolError::invalid_params("pane must be 'left' or 'right'"));
    }
    if ![
        "name",
        "ext",
        "size",
        "modified",
        "created",
        "added",
        "tags",
        "attributes",
    ]
    .contains(&by)
    {
        return Err(ToolError::invalid_params(
            "by must be 'name', 'ext', 'size', 'modified', 'created', 'added', 'tags', or 'attributes'",
        ));
    }
    if !["asc", "desc"].contains(&order) {
        return Err(ToolError::invalid_params("order must be 'asc' or 'desc'"));
    }

    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.set_focused_pane(pane.to_string());
    }

    let pre_gen = snapshot_generation(app);
    app.emit("mcp-sort", json!({"pane": pane, "by": by, "order": order}))?;
    wait_for_ack(
        app,
        AckSignal::GenerationAdvanced { from: pre_gen },
        DEFAULT_ACK_TIMEOUT,
    )
    .await?;

    let order_name = if order == "asc" { "ascending" } else { "descending" };
    if by == "tags"
        && let Some(store) = app.try_state::<PaneStateStore>()
        && wait_out_tag_hold(&store, pane, TAG_HOLD_BUDGET).await == TagHold::StillReading
    {
        return Ok(json!({
            "status": "readingTags",
            "pane": pane,
            "message": format!(
                "The {pane} pane is reading every row's tags before it sorts by tags ({order_name}); its rows keep their old order until then."
            ),
            "next": format!(
                "Read cmdr://state: the {pane} pane's listing reads 'reading tags' until the sort lands. Calling sort again replaces this one."
            ),
        }));
    }
    Ok(json!(format!("OK: Sorted {pane} pane by {by} ({order_name})")))
}

/// How long `sort` by tags waits for a held re-sort to land before it answers that the pane is
/// still reading tags. A big local folder settles in a few seconds; a big share can take minutes,
/// which no tool call should block on.
const TAG_HOLD_BUDGET: Duration = Duration::from_secs(10);

/// Where a re-sort by tags stands once its wait ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagHold {
    /// The pane isn't (or is no longer) holding a re-sort for tags.
    Landed,
    /// The pane still shows "Reading tags…" at the end of the budget.
    StillReading,
}

/// Waits up to `budget` for `pane` to stop holding a re-sort for its tags.
///
/// The frontend keeps a Tags sort of an unsettled listing in a hold (`sort-hold.svelte.ts`) and
/// pushes it as [`PaneListing::ReadingTags`], so the generation ack fires on the hold itself, not
/// on the sort landing.
async fn wait_out_tag_hold(store: &PaneStateStore, pane: &str, budget: Duration) -> TagHold {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let state = if pane == "left" {
            store.get_left()
        } else {
            store.get_right()
        };
        if state.listing != PaneListing::ReadingTags {
            return TagHold::Landed;
        }
        if tokio::time::Instant::now() >= deadline {
            return TagHold::StillReading;
        }
        tokio::time::sleep(TAG_HOLD_POLL).await;
    }
}

/// The cadence  re-reads the pane at, the  tool's.
const TAG_HOLD_POLL: Duration = Duration::from_millis(250);

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_ui_state::pane_state::PaneState;

    /// Found in a live run: a pane in `full` view asked for `full` waited out the ack and came
    /// back an unknown outcome, because the frontend had nothing to push.
    #[tokio::test]
    async fn a_view_the_pane_already_has_is_an_ok_with_nothing_to_wait_for() {
        let app = tauri::test::mock_app();
        let store = PaneStateStore::new();
        store.set_right(PaneState {
            view_mode: "full".to_string(),
            ..Default::default()
        });
        app.manage(store);

        let answer = execute_set_view_mode(app.handle(), &json!({ "pane": "right", "mode": "full" })).await;

        assert_eq!(
            answer.map_err(|error| error.message),
            Ok(json!("OK: Set right pane to full view"))
        );
    }

    /// Plays the frontend: on `mcp-sort`, the right pane goes into the tag hold and, after
    /// `settles_after` (if any), lands. Time is paused, so the waits cost nothing.
    fn frontend_that_holds_for_tags(settles_after: Option<Duration>) -> tauri::App<tauri::test::MockRuntime> {
        use tauri::Listener;
        let app = tauri::test::mock_app();
        app.manage(PaneStateStore::new());
        let handle = app.handle().clone();
        app.listen("mcp-sort", move |_| {
            let store = handle.state::<PaneStateStore>();
            store.set_right(PaneState {
                listing: PaneListing::ReadingTags,
                ..Default::default()
            });
            if let Some(delay) = settles_after {
                let handle = handle.clone();
                tokio::spawn(async move {
                    // allowed-test-sleep: the frontend's tag-read time is the subject, on paused (virtual) time.
                    tokio::time::sleep(delay).await;
                    handle.state::<PaneStateStore>().set_right(PaneState::default());
                });
            }
        });
        app
    }

    /// Found in a live run: a sort by tags on an unsettled 200k folder answered "not
    /// acknowledged within 1514 ms" while the sort went on to finish. The hold now acks, and a
    /// hold that outlasts the wait says the pane is reading tags.
    #[tokio::test(start_paused = true)]
    async fn a_sort_by_tags_that_outlasts_the_wait_says_the_pane_is_reading_tags() {
        let app = frontend_that_holds_for_tags(None);

        let answer = execute_sort(app.handle(), &json!({ "pane": "right", "by": "tags", "order": "asc" }))
            .await
            .map_err(|error| error.message);

        let answer = answer.expect("a held sort is an answer, not an error");
        assert_eq!(answer["status"], json!("readingTags"));
        assert_eq!(answer["pane"], json!("right"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_sort_by_tags_that_lands_within_the_wait_is_an_ok() {
        let app = frontend_that_holds_for_tags(Some(Duration::from_secs(3)));

        let answer = execute_sort(app.handle(), &json!({ "pane": "right", "by": "tags", "order": "asc" })).await;

        assert_eq!(
            answer.map_err(|error| error.message),
            Ok(json!("OK: Sorted right pane by tags (ascending)"))
        );
    }
}
