//! A kind's trailing action row (the Servers list's "Add server…", `views/trailing-row.ts`) in
//! the MCP pane state: no file tool ever takes it as a source or target, by cursor or by name.

use super::*;
use cmdr_ui_state::pane_state::PaneFileEntry;

/// One server, then the "Add server…" row, with the cursor at `cursor_index`.
fn servers_with_action_row(cursor_index: usize) -> PaneState {
    PaneState {
        path: "smb://".to_string(),
        files: vec![
            PaneFileEntry {
                name: "Testnas".to_string(),
                path: "smb://testnas".to_string(),
                is_directory: true,
                ..Default::default()
            },
            PaneFileEntry {
                name: "+ Add server…".to_string(),
                action: Some("servers.connect".to_string()),
                ..Default::default()
            },
        ],
        cursor_index,
        total_files: 1,
        ..Default::default()
    }
}

#[test]
fn target_paths_never_take_the_action_row() {
    // Nothing selected is nothing to act on, whichever row the cursor is on.
    for cursor in [0, 1] {
        let err = resolve_pane_target_paths(&servers_with_action_row(cursor), None).expect_err("no selection");
        assert_eq!(err.data, Some(json!({ "refusal": "noSelection" })));
    }
    let names = vec!["+ Add server…".to_string()];
    assert!(resolve_pane_target_paths(&servers_with_action_row(0), Some(&names)).is_err());
    let real = vec!["Testnas".to_string()];
    assert_eq!(
        resolve_pane_target_paths(&servers_with_action_row(0), Some(&real)).expect("the real row"),
        vec!["smb://testnas".to_string()]
    );
}
