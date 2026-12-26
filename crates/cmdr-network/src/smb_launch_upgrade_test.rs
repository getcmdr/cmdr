//! Tests for `smb_launch_upgrade.rs`: one pass at a time, and which mounts it picks up, once each.

use super::*;

/// What the OS records about an ordinary mount of `share`, at the share root.
fn mount_of(server: &str, share: &str, port: u16) -> SmbMountInfo {
    SmbMountInfo {
        server: server.to_string(),
        share: share.to_string(),
        subpath: None,
        username: None,
        port,
    }
}

/// `note_network_action` runs on every user networking action,
/// and each upgrade pass waits up to 15 s for mDNS before acting. Two clicks
/// nine seconds apart stacked two passes, both firing blind. Only one pass
/// may be in flight.
#[test]
fn a_second_upgrade_pass_is_dropped_while_one_is_pending() {
    let first = UpgradePass::begin().expect("the first pass runs");
    assert!(
        UpgradePass::begin().is_none(),
        "a second pass while one is still pending must be dropped, not stacked"
    );
    drop(first);
    assert!(
        UpgradePass::begin().is_some(),
        "once the pass finishes, the next networking action starts a new one"
    );
}

// ── Which mounts an adopter pass picks up ─────────────────────────────────────

/// The launch race (issue #123): the registry fills on a background thread that
/// `statfs`es every mount, so the adopter pass used to ask it before the smbfs rows
/// landed and read "no SMB mounts" with four of them up. The pass reads the kernel's
/// table now, so a share the registry hasn't heard of yet is still picked up.
#[test]
fn a_share_the_registry_has_not_caught_up_with_is_still_adopted() {
    let kernel = vec![
        (
            "/Volumes/testshare".to_string(),
            mount_of("192.168.50.10", "testshare", 445),
        ),
        (
            "/Volumes/Multimedia".to_string(),
            mount_of("192.168.50.10", "Multimedia", 445),
        ),
    ];
    // An empty registry: nothing is served by an `SmbVolume`, nothing is registered at all.
    let picked = shares_to_adopt(kernel, |_| false);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/testshare", "/Volumes/Multimedia"]);
}

/// A share an `SmbVolume` already serves is left alone, whatever its state: a
/// `Disconnected` one owns its own recovery through `attempt_reconnect`.
#[test]
fn a_share_with_a_session_is_not_adopted_again() {
    use cmdr_fs::volume::smb_volume_id;
    let kernel = vec![
        (
            "/Volumes/testshare".to_string(),
            mount_of("192.168.50.10", "testshare", 445),
        ),
        (
            "/Volumes/testshare2".to_string(),
            mount_of("192.168.50.30", "testshare2", 445),
        ),
    ];
    let direct = smb_volume_id("192.168.50.10", 445, "testshare").into_unswept();
    let picked = shares_to_adopt(kernel, |id| id == direct);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/testshare2"]);
}

/// Two mounts of one share (macOS follows a DFS referral with a second mount inside
/// the namespace root) are one volume, so one attempt, from the share-root mount.
/// Two would dial twice when the first fails.
#[test]
fn two_mounts_of_one_share_are_adopted_once_from_the_share_root() {
    let mut inner = mount_of("dc.example.com", "SYSVOL", 445);
    inner.subpath = Some("example.com".to_string());
    let kernel = vec![
        ("/Volumes/SYSVOL/example.com".to_string(), inner),
        ("/Volumes/SYSVOL".to_string(), mount_of("dc.example.com", "SYSVOL", 445)),
    ];
    let picked = shares_to_adopt(kernel, |_| false);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/SYSVOL"]);
}

/// The adopter pass runs on every Servers visit. A share whose upgrade failed used to
/// be re-dialed (and its Keychain entry re-read) on each one: 24 rounds, 123 guest
/// refusals, and 276 Keychain lookups in one QA session. Each share gets ONE try from
/// the pass per run; retries belong to the person opening it, a remount, "Connect
/// directly", or the per-share switch.
#[test]
fn the_adopter_pass_tries_each_share_once_per_run() {
    let mounts = || {
        vec![
            (
                "/Volumes/testshare".to_string(),
                mount_of("192.168.50.10", "testshare", 445),
            ),
            (
                "/Volumes/testshare2".to_string(),
                mount_of("192.168.50.30", "testshare2", 445),
            ),
        ]
    };
    let paths = |picked: &[(String, SmbMountInfo)]| picked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    let mut tries = AdopterTries::default();

    // Asking without claiming (the pass's cheap pre-gate) spends nothing.
    assert_eq!(
        paths(&tries.untried(mounts())),
        ["/Volumes/testshare", "/Volumes/testshare2"]
    );
    assert_eq!(
        paths(&tries.claim(mounts())),
        ["/Volumes/testshare", "/Volumes/testshare2"]
    );

    // The next visit finds both still on the OS mount, and leaves them alone.
    assert!(tries.untried(mounts()).is_empty());
    assert!(tries.claim(mounts()).is_empty());

    // A share mounted since then is new to the pass, and gets its one try.
    let mut later = mounts();
    later.push((
        "/Volumes/testshare3".to_string(),
        mount_of("192.168.50.40", "testshare3", 445),
    ));
    assert_eq!(paths(&tries.claim(later)), ["/Volumes/testshare3"]);
}
