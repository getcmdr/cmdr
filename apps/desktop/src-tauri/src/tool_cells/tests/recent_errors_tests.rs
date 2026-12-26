//! `cmdr://state`'s recent errors, through the app's own redactor.

use cmdr_listing::testing::test_listing_id;
use cmdr_tools::testing::resources::build_recent_errors_yaml;
use cmdr_ui_state::listing_errors::RecentListingError;

/// A folder that refused to open says so without its name: someone opened it, at that time.
#[test]
fn a_recent_error_names_no_folder_someone_opened() {
    let errors = [RecentListingError {
        at_unix_ms: 1_789_000_000_001,
        listing_id: test_listing_id("a-listing"),
        volume_id: "root".to_string(),
        path: "/Users/test_user_8/Documents".to_string(),
        message: "Permission denied: /Users/test_user_8/Documents (os error 13)".to_string(),
        reason: None,
        category: None,
    }];

    let yaml = build_recent_errors_yaml(&errors);
    assert!(yaml.contains("path: \"<dir>\""), "{yaml}");
    assert!(yaml.contains("message: \"Permission denied: <dir>"), "{yaml}");
}

#[test]
fn recent_listing_errors_redact_remote_references_and_identities_with_bare_tokens() {
    let errors = [
        RecentListingError {
            at_unix_ms: 1_789_000_000_001,
            listing_id: test_listing_id("listing-private-server"),
            volume_id: "smb-nas-private-445-client-0123456789abcdef".to_string(),
            path: "sftp://test_user_1:secret@files.example.test:2222/home/test_user_1/report.pdf?token=secret#customer".to_string(),
            message: r#"host="Client Nimbus" share="Private Vault" source=https://10.24.8.3/acme?owner=test_user_1@example.test#customer"#.to_string(),
            reason: None,
            category: None,
        },
        RecentListingError {
            at_unix_ms: 1_789_000_000_002,
            listing_id: test_listing_id("listing-webdav"),
            volume_id: "manual-192-168-40-9-1445".to_string(),
            path: "webdav://testnas.local/dav/test_user_1/report.json?owner=test_user_1@example.test#customer".to_string(),
            message: r"Could not list \\testnas.local\Finance\Downloads\report.pdf".to_string(),
            reason: None,
            category: None,
        },
    ];

    assert_eq!(
        build_recent_errors_yaml(&errors),
        concat!(
            "recentErrors:\n",
            "  - atUnixMs: 1789000000001\n",
            "    listingId: listing-private-server\n",
            "    volumeId: smb-nas-private-445-client-0123456789abcdef\n",
            "    path: \"sftp://<user>:<credential>@<host>:2222/<dir>/<dir>/<file>.pdf?<query>=<query>#<fragment>\"\n",
            "    message: \"host=\\\"<host>\\\" share=\\\"<share>\\\" source=https://<ipv4-private>/<dir>?<query>=<query>#<fragment>\"\n",
            "  - atUnixMs: 1789000000002\n",
            "    listingId: listing-webdav\n",
            "    volumeId: manual-192-168-40-9-1445\n",
            "    path: \"webdav://<host>.local/<dir>/<dir>/<file>.json?<query>=<query>#<fragment>\"\n",
            "    message: \"Could not list \\\\\\\\<host>.local\\\\<share>\\\\<dir>\\\\<file>.pdf\"\n",
        )
    );
}
