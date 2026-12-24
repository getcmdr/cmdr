//! The menu bar item's first row and tooltip name the license, so it redraws on every license
//! change. Seen at the worker's end of the hub: one wake-up per redraw asked for.

use std::sync::mpsc::Receiver;

use tauri::AppHandle;
use tauri::test::MockRuntime;

use super::connect;
use crate::licensing::{self, LicenseType};
use crate::test_support::isolate_secrets;

/// One way the license changes.
type Change = fn(&AppHandle<MockRuntime>);

fn wake_ups(woken: &Receiver<()>) -> usize {
    woken.try_iter().count()
}

#[test]
fn the_item_redraws_on_every_license_change() {
    let _data = isolate_secrets();
    let app = tauri::test::mock_app();
    app.handle()
        .plugin(tauri_plugin_store::Builder::default().build())
        .expect("the store plugin registers on a mock app");
    let woken = connect(app.handle());
    assert_eq!(wake_ups(&woken), 0, "nothing changed yet");

    let changes: [(&str, Change); 5] = [
        ("an activation", |app| {
            licensing::write_cached_status_without_validation(
                app,
                "active",
                Some(LicenseType::CommercialPerpetual),
                None,
                None,
            );
        }),
        ("a renewal the server signed", |app| {
            licensing::update_cached_status(app, "active", Some(LicenseType::CommercialSubscription), None, None);
        }),
        ("an expiry the server signed", |app| {
            licensing::update_cached_status(app, "expired", None, None, None);
        }),
        ("a reset", licensing::reset_license),
        ("a rebuilt window's title", licensing::refresh_window_title),
    ];
    for (change, make) in changes {
        make(app.handle());
        assert_eq!(wake_ups(&woken), 1, "{change} redraws the item once");
    }
}
