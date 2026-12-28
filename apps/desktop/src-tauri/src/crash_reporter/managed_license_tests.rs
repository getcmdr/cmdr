//! A crash report never carries the license key an organization manages.

use std::sync::Arc;

use super::contain_tests::with_hook_recording_to;
use super::next_launch::process_pending_crash;
use super::*;

/// One whole crash report of a Mac whose organization pushes a license key, from the panic to what the
/// next launch offers. The panic prints the managed license itself, the closest one could get to the key.
#[test]
fn a_whole_crash_report_never_holds_the_managed_license_key() {
    const KEY: &str = "CMDR-TEST-TEST-0009";
    let data = crate::test_support::isolate_secrets();
    let mut managed = plist::Dictionary::new();
    managed.insert("LicenseKey".into(), plist::Value::String(KEY.into()));
    let managed_file = data.join("managed.plist");
    plist::Value::Dictionary(managed)
        .to_file_xml(&managed_file)
        .expect("write the managed preferences");
    // SAFETY: nextest gives this test its own process, and nothing else runs in it yet.
    unsafe { std::env::set_var("CMDR_MANAGED_PREFS_FILE", &managed_file) };
    let license = crate::managed_policy::managed_license().expect("the key is read");
    cache_active_settings(tauri::test::mock_app().handle());

    let crash_file = data.join(CRASH_FILE_NAME);
    let written = Arc::new(AtomicBool::new(false));
    let (_, reported) = with_hook_recording_to(&crash_file, &written, || {
        std::panic::catch_unwind(|| panic!("the license was {license:?}")).expect_err("it panics")
    });
    assert_eq!(reported, 1);
    let on_disk = std::fs::read_to_string(&crash_file).expect("the hook wrote it");
    process_pending_crash(&crash_file, &data.join(RAW_CRASH_FILE_NAME));
    let offered = take_pending_crash_report_at(&crash_file).expect("the next launch offers it");
    let offered = serde_json::to_string(&offered).expect("JSON");

    for report in [on_disk, offered] {
        assert!(report.contains("the license was"), "the panic is in it: {report}");
        assert!(!report.contains(KEY), "{report}");
    }
}
