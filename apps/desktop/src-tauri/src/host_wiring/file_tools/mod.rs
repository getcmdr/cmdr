//! This app, answering what the file tools ask of it (`from_app.rs`, which declares the questions).
//!
//! Every answer is looked up per call, so [`connect`] needs no running app and `lib.rs` can call it
//! as `run()` starts.

mod platform;

use crate::file_system::from_app::{self, FromApp, Icons, SentPaths, TagsToggled};

/// Hands the answers over. A test that reaches a file tool through the app calls it too.
pub(crate) fn connect() {
    from_app::connect(answers());
}

/// The app's answers, each from the part that keeps the thing asked for.
pub(crate) fn answers() -> FromApp {
    FromApp {
        volumes: crate::volume_registry::get_volume_manager,
        listings: crate::listing_host::listings,
        operation_log: crate::operation_log_host::operation_log,
        runtime: || tauri::async_runtime::handle().inner().clone(),
        data_dir: crate::config::standalone_app_data_dir,
        offers_open_rules: || crate::platform::capabilities().open_with_rules,
        is_fda_pending: crate::fda_gate::is_fda_pending_runtime,
        locale: crate::intl::active_locale,
        sent_paths: SentPaths {
            native: |text| crate::wire_path::native(text).ok(),
            app_path: |text| crate::wire_path::app_path(text).ok().flatten(),
        },
        icons: Icons {
            data_url: crate::icons::rgba_to_data_url,
            of_programs: platform::of_programs,
            at_location: platform::at_location,
        },
        tags_toggled: count_tag_toggle,
        tags_may_have_changed: super::panes::tags_may_have_changed,
    }
}

/// Reports one tag toggle, PII-free. The color is one of Finder's seven names, never a tag's own
/// text, which is user-authored content and stays inside the process. `action` distinguishes the two
/// halves of a toggle; without it, an undo-happy user and an enthusiastic tagger produce the same
/// number.
fn count_tag_toggle(toggle: TagsToggled) {
    crate::analytics::events::capture(
        "tag_toggled",
        serde_json::json!({
            "action": if toggle.applied { "applied" } else { "removed" },
            "color": toggle.color.to_ascii_lowercase(),
            "item_count": crate::analytics::item_count_bucket(toggle.item_count),
            "succeeded": toggle.succeeded,
        }),
    );
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// A file tool used before the app connected them ends the app, so `lib.rs` connects them
    /// before anything can open a file or register a volume.
    #[test]
    fn the_app_connects_the_file_tools_before_anything_can_use_one() {
        let connected = place_in_lib_rs("host_wiring::file_tools::connect()");
        assert!(place_in_lib_rs("crash_reporter::install_panic_hook()") < connected);
        assert!(connected < place_in_lib_rs("cmdr_fs::open_file_limit::raise()"));
        assert!(connected < place_in_lib_rs("tauri_builder::configure("));
    }
}
