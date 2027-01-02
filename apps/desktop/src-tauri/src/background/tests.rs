//! Background mode's decisions that don't need a running app.

use super::*;

#[test]
fn background_mode_is_off_unless_the_file_says_true() {
    assert_eq!(parse_settings("{}"), BackgroundSettings::default());
    assert_eq!(parse_settings("not json"), BackgroundSettings::default());
    assert_eq!(
        parse_settings(r#"{"behavior.keepRunningInBackground": "true"}"#),
        BackgroundSettings::default(),
        "a hand-edited string isn't a yes"
    );
}

#[test]
fn both_settings_read_from_their_flat_keys() {
    assert_eq!(
        parse_settings(r#"{"behavior.keepRunningInBackground": true, "behavior.backgroundCloseSheetShown": true}"#),
        BackgroundSettings {
            enabled: true,
            close_sheet_shown: true,
            ..BackgroundSettings::default()
        }
    );
}

/// Agents on keep Cmdr running with the window closed, the mode on or not (`agents.enabled`): the
/// close path keeps the process and spends the first-close notice for a person who never turned
/// the mode on.
#[test]
fn closing_the_window_keeps_cmdr_when_the_mode_or_agents_are_on() {
    assert!(!closes_to_background(false, false, || true));
    assert!(closes_to_background(true, false, || true));
    assert!(closes_to_background(false, true, || true), "agents on, mode off");
    assert!(closes_to_background(true, true, || true));
}

/// With no menu bar item to show, a close quits whatever the settings say, or Cmdr would run with no
/// way back in or out (Linux with no tray library).
#[test]
fn closing_the_window_quits_where_the_menu_bar_item_cant_show() {
    assert!(!closes_to_background(true, true, || false));
    assert!(!closes_to_background(true, false, || false));
    assert!(!closes_to_background(false, true, || false));
}

/// A close that keeps Cmdr running with no window leaves the menu bar item up, the mode on or not:
/// agents stored on with the mode off is the case that once left an invisible process.
#[test]
fn a_close_with_agents_on_and_the_mode_off_leaves_the_menu_bar_item_up() {
    assert!(closes_to_background(false, true, || true));
    assert!(item_after_close(false), "agents on, mode off: the item must show");
    assert!(item_after_close(true));
}

/// `agents.enabled` as stored decides; the older HTTP switch carries over while it's absent; with
/// neither the build's default applies (the same rule the socket's own start follows).
#[test]
fn agents_read_from_their_key_with_the_old_switch_carrying_over() {
    let on = |json: &str| parse_settings(json).agents_on();
    assert!(on(r#"{"agents.enabled": true}"#));
    assert!(!on(r#"{"agents.enabled": false, "developer.mcpEnabled": true}"#));
    assert!(
        on(r#"{"developer.mcpEnabled": true}"#),
        "a user who had agents on keeps them"
    );
    assert_eq!(on("{}"), cfg!(debug_assertions), "default: on in debug, off in release");
    assert_eq!(
        on(r#"{"agents.enabled": "yes"}"#),
        cfg!(debug_assertions),
        "not a real true or false"
    );
}

/// The close path counts only what the person stored: a debug default with nothing stored quits on
/// close, and so does the environment's say (`CMDR_MCP_ENABLED`, never read here); a stored `true`
/// keeps the process.
#[test]
fn only_a_stored_yes_keeps_cmdr_running_on_close() {
    // The close path asks the policy in force; no organization restricts anything here.
    let _no_policy = crate::managed_policy::testing::override_for_test(Default::default());
    let stored = |json: &str| parse_settings(json).agents_stored_on();
    assert!(
        !stored("{}"),
        "nothing stored: the default is no choice, even in a debug build"
    );
    assert!(stored(r#"{"agents.enabled": true}"#));
    assert!(
        stored(r#"{"developer.mcpEnabled": true}"#),
        "a user migration 12 hasn't reached yet"
    );
    assert!(stored(r#"{"_schemaVersion": 11, "developer.mcpEnabled": true}"#));
    // After migration 12 the old key is the HTTP door's: `pnpm dev`'s door, mirrored into it by the
    // settings window, must not keep a dev window alive, and nor may an agent's write.
    assert!(!stored(r#"{"_schemaVersion": 12, "developer.mcpEnabled": true}"#));
    assert!(!stored(r#"{"agents.enabled": false}"#));
    assert!(!stored(r#"{"agents.enabled": "yes"}"#));
}

/// The last window going away is the one exit with no code, and the only one background mode
/// refuses. Exercised on the statics, so one test owns them start to finish.
#[test]
fn only_the_last_window_going_away_is_refused_and_only_while_windowless() {
    set_windowless(false);
    assert!(!keeps_process(None), "with a window, a codeless exit is the old quit");

    set_windowless(true);
    assert!(
        keeps_process(None),
        "with no window, the last window going is not a quit"
    );
    assert!(!keeps_process(Some(0)), "⌘Q and the menu bar item's Quit carry a code");
    assert!(!keeps_process(Some(tauri::RESTART_EXIT_CODE)));

    set_windowless(false);
}

/// A windowless Cmdr always has its menu bar item, the mode on or not: an agent's wake with the
/// mode off still needs a way back in, and a way out.
#[test]
fn the_menu_bar_item_shows_with_the_mode_on_or_no_window() {
    assert!(!shows_item(false, false));
    assert!(shows_item(true, false));
    assert!(shows_item(false, true));
    assert!(shows_item(true, true));
}

/// A quit that waits for a window is taken once: by the window that came up, or by the time limit. So a
/// window that never comes can't swallow it, and one that did come isn't asked a second time.
#[test]
fn a_quit_waiting_for_a_window_is_taken_once() {
    assert!(!take_parked_quit(), "nothing waits");
    park(WhenReady::Command("queue.show"));
    park(WhenReady::Quit);
    park(WhenReady::Quit);
    assert!(take_parked_quit());
    assert!(!take_parked_quit(), "asked once, however often ⌘Q was pressed");
    assert_eq!(
        *PENDING.lock_ignore_poison(),
        [WhenReady::Command("queue.show")],
        "the rest still waits for the window"
    );
}

/// Every Quit background mode offers runs the gated quit it was handed, and nothing else.
#[test]
fn a_quit_runs_the_road_it_was_handed() {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let app = tauri::test::mock_app();

    quit_through_gate(app.handle());
    assert_eq!(
        ASKED.load(Ordering::SeqCst),
        0,
        "nothing handed over yet: Cmdr keeps running"
    );

    app.manage(QuitRoad(|_: &AppHandle<tauri::test::MockRuntime>| {
        ASKED.fetch_add(1, Ordering::SeqCst);
        QuitOutcome::Proceed
    }));
    quit_through_gate(app.handle());
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
}
