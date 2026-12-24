//! What a language change does, in its order: the menus are rebuilt with the new catalog already in
//! force, then the windows hear. Both roads to it: the OS's language moving, and the person's own
//! pick. ❗ `capture_logs` hears this thread alone, which is the mock app's main thread.

use tauri::test::MockRuntime;
use tauri::{Listener, Manager};

use super::announce_for_test;
use crate::commands::menu_state::set_ui_language;
use crate::intl::native_strings::{follow_moved_os_for_tests, lock_active_locale_for_tests};
use crate::intl::{OsLocales, menu_t, set_language_preference};
use crate::menu::MenuState;
use crate::system_events::OsLocalesChanged;
use crate::test_support::{EFFECT, capture_logs, note_effect};

fn app() -> tauri::App<MockRuntime> {
    let app = tauri::test::mock_app();
    app.manage(MenuState::<MockRuntime>::default());
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![OsLocalesChanged])
        .mount_events(app.handle());
    app.listen("os-locales-changed", |_| note_effect("windows told"));
    app
}

fn effects_of(run: impl FnOnce()) -> Vec<String> {
    let ((), logs) = capture_logs(run);
    logs.into_iter()
        .filter(|line| line.target == EFFECT)
        .map(|line| line.message)
        .collect()
}

fn os_answers(language: &str) -> OsLocales {
    OsLocales {
        ui: Some(language.to_string()),
        format: Some("en-SE".to_string()),
    }
}

#[test]
fn a_moved_os_language_rebuilds_the_menus_in_it_before_the_windows_hear() {
    let _guard = lock_active_locale_for_tests();
    let app = app();
    set_language_preference(Some("hu".to_string()));
    let hungarian = menu_t("menu.app.settings");
    follow_moved_os_for_tests();

    let effects = effects_of(|| announce_for_test(app.handle(), os_answers("en")));

    assert_eq!(effects, ["menus rebuilt in en", "windows told"]);
    assert_ne!(menu_t("menu.app.settings"), hungarian);
}

/// A region change, or a language change under a pinned `appearance.language`, moves no label.
#[test]
fn an_os_change_that_moves_no_label_rebuilds_nothing() {
    let _guard = lock_active_locale_for_tests();
    let app = app();
    set_language_preference(Some("hu".to_string()));

    let effects = effects_of(|| announce_for_test(app.handle(), os_answers("de")));

    assert_eq!(effects, ["windows told"]);
}

#[test]
fn a_picked_language_rebuilds_the_menus_in_it_once() {
    let _guard = lock_active_locale_for_tests();
    let app = app();
    set_language_preference(Some("en".to_string()));
    let pick = |language: &str| {
        effects_of(|| set_ui_language(app.handle().clone(), Some(language.to_string())).expect("reaches the menus"))
    };

    assert_eq!(pick("hu"), ["menus rebuilt in hu"]);
    assert!(pick("hu").is_empty(), "the language it already speaks");
}
