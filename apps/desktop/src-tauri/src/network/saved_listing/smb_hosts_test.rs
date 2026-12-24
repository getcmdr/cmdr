//! What Forget tells the panes about a server.

use super::*;
use crate::network::HostSource;

/// Forget names every place the server had and every share list it lists under, so the
/// panes drop the folders they remembered there (a re-added server opened its share deep
/// inside the last one; found by the Linux SMB E2E, 2026-12-20).
#[test]
fn forgetting_a_server_names_its_places_and_its_share_lists() {
    let twin = NetworkHost {
        id: "manual-10-0-0-4-445".to_string(),
        name: "Testnas".to_string(),
        hostname: Some("testnas.local".to_string()),
        ip_address: Some("10.0.0.4".to_string()),
        port: 445,
        source: HostSource::Discovered,
    };
    let stranger = NetworkHost {
        id: "other".to_string(),
        name: "Other NAS".to_string(),
        ..twin.clone()
    };
    let gone = vec![
        "manual-10-0-0-4-445".to_string(),
        "smb-10-0-0-4-445-public-1".to_string(),
    ];

    let forgotten = forgotten_server(gone.clone(), "manual-10-0-0-4-445", "10.0.0.4", 445, &[twin, stranger]);

    assert_eq!(forgotten.volume_ids, gone);
    assert_eq!(forgotten.share_list_paths, vec!["smb://10.0.0.4", "smb://testnas"]);
}
