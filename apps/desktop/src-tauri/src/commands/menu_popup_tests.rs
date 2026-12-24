//! The popup commands never hold the IPC dispatch (`ipc_dispatch.rs`): each is `async` and shows its
//! menu through `on_main_thread`, so the tracking loop runs after the dispatch has returned. And what a
//! pane's facts say about the listing the menu goes up over.

use super::menu::{PaneContextMenuFacts, on_main_thread};
use cmdr_listing::testing::test_listing_id;

/// ❗ A native popup runs a tracking loop until dismissed. A sync `show_*` command would run it
/// inside the IPC dispatch (the main thread) and trip the slow-command warning, so every
/// `show_*` command is `async`. The dispatch itself can't be driven without a real menu, so this
/// guards the declaration.
#[test]
fn every_popup_command_is_async() {
    let source = include_str!("menu.rs");
    let mut seen = 0;
    for line in source.lines() {
        let line = line.trim_start();
        assert!(
            !line.starts_with("pub fn show_"),
            "`{line}` is a sync command: make it `async` and show the popup through `on_main_thread`"
        );
        if line.starts_with("pub async fn show_") {
            seen += 1;
        }
    }
    assert!(seen >= 8, "expected every popup command to be found, saw {seen}");
}

/// The helper resolves with the body's own result, whichever way it went.
#[tokio::test]
async fn on_main_thread_returns_the_bodys_result() {
    let app = tauri::test::mock_app();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap()
        .as_ref()
        .window();
    assert_eq!(on_main_thread(&window, || Ok(())).await, Ok(()));
    assert_eq!(
        on_main_thread(&window, || Err("closed early".to_string())).await,
        Err("closed early".to_string())
    );
}

/// The frontend sends `""` for a pane with no listing (a search result). It must not become a
/// listing's id: the tag circles, "Open with", and "Send to" all read "no listing" off the `None`.
#[test]
fn a_menu_over_no_listing_names_none() {
    let facts = |listing_id: &str| PaneContextMenuFacts {
        listing_id: listing_id.to_string(),
        ..Default::default()
    };
    assert_eq!(facts("").listing(), None);
    assert_eq!(facts("pane-listing").listing(), Some(test_listing_id("pane-listing")));
}
