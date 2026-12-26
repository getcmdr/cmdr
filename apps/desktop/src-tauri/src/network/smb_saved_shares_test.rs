//! How a saved share's mount answers read to the servers family.

use super::*;

fn outcome(error: MountError) -> String {
    format!("{:?}", outcome_of(&error))
}

/// ❗ **A guest turned away is asked for a password, ❌ never told its password
/// was wrong**: nobody offered one. An account the share turns away reads as a
/// rejection, since the sheet's answer is another password for the same place.
#[test]
fn a_refused_mount_asks_the_right_question() {
    let (server, share) = ("nas".to_string(), "photos".to_string());
    assert_eq!(
        outcome(MountError::AuthRequired {
            server: server.clone(),
            share: share.clone()
        }),
        "NeedsCredentials"
    );
    assert_eq!(
        outcome(MountError::AuthFailed { server: server.clone() }),
        "AuthenticationRejected"
    );
    assert_eq!(
        outcome(MountError::PermissionDenied {
            server: server.clone(),
            share: share.clone(),
            username: "test_user_6".to_string()
        }),
        "AuthenticationRejected"
    );
    assert_eq!(outcome(MountError::Timeout { server: server.clone() }), "TimedOut");
    assert_eq!(outcome(MountError::Cancelled { share: share.clone() }), "Cancelled");
    // ❗ Its own outcome, ❌ never `TimedOut`: the fix is on this Mac, not the server.
    assert_eq!(
        outcome(MountError::SignInHelperStuck { server: server.clone() }),
        "SignInHelperStuck"
    );
    for about_the_share in [
        MountError::HostUnreachable { server: server.clone() },
        MountError::ShareNotFound {
            server: server.clone(),
            share: share.clone(),
        },
        MountError::MountMissing { server, share },
        MountError::GvfsMissing,
    ] {
        assert_eq!(outcome(about_the_share), "Unreachable");
    }
}

/// A row no mount went through has no address to dial, and says so without
/// dialing anything.
#[tokio::test]
async fn a_share_that_never_mounted_has_nothing_to_dial() {
    let row = KnownNetworkShare {
        server_name: "nas".to_string(),
        share_name: "photos".to_string(),
        protocol: "smb".to_string(),
        last_connected_at: String::new(),
        last_connection_mode: ConnectionMode::Guest,
        last_known_auth_options: AuthOptions::GuestOrCredentials,
        username: None,
        address: None,
        port: None,
        volume_id: None,
        mount_path: None,
        pinned: false,
        server_guid: None,
        server_guid_proof: crate::network::server_guid::GuidProof::Unauthenticated,
    };
    let answer = connect_saved_share(
        row,
        DialTicket::now(),
        "never-mounted",
        None,
        None,
        None,
        &crate::volume_host::host().runtime(),
    )
    .await;
    assert!(matches!(answer, ServerConnectOutcome::Unreachable), "got {answer:?}");
}

/// ❗ **An Add's share row republishes the lists.** The lists re-read the
/// saved stores on `volumes-changed`, and an Add that only changed a share's
/// account changed no volume: the list kept "private as otheruser" until the pane
/// left and came back (QA round 7).
#[test]
fn an_added_share_row_tells_the_lists_to_redraw() {
    let _recorder = crate::volume_broadcast::recorder_test_lock();
    let before = crate::volume_broadcast::volumes_changed_requests();
    remember_named_share("192.0.2.77", "redraw-test", Some("testuser"));
    assert!(crate::volume_broadcast::volumes_changed_requests() > before);
}

/// The share a favorite saves is a PLACE (address, port, volume id, mount path), so a pick can dial
/// it once it's unmounted, and ❗ unpinned.
#[test]
fn a_favorited_share_row_is_an_unpinned_place_the_mount_described() {
    let row = favorited_share_row(
        "192.0.2.9",
        10445,
        "testshare",
        Some("test_user_3"),
        "/Volumes/testshare",
        "smb-testshare-1",
    );
    assert!(row.is_share());
    assert!(!row.pinned);
    assert_eq!(row.address.as_deref(), Some("192.0.2.9"));
    assert_eq!(row.port, Some(10445));
    assert_eq!(row.username.as_deref(), Some("test_user_3"));
    assert_eq!(row.last_connection_mode, ConnectionMode::Credentials);
    assert_eq!(row.volume_id.as_deref(), Some("smb-testshare-1"));
    assert_eq!(row.mount_path.as_deref(), Some("/Volumes/testshare"));
    assert_eq!(
        known_shares::place_id(&row),
        cmdr_fs::testing::test_volume_id("smb-testshare-1")
    );

    let guest = favorited_share_row("testnas.local", 445, "public", None, "/Volumes/public", "smb-public-1");
    assert_eq!(guest.port, None, "445 is the default and isn't written");
    assert_eq!(guest.last_connection_mode, ConnectionMode::Guest);
    assert_eq!(
        guest.server_name, "testnas.local",
        "on 445 the server goes by its bare address"
    );
}

/// A share Cmdr mounts on a port off 445 is filed under the manual server's discovery name
/// (`localhost:11481`), so a favorited one must be too, or the Servers list lists a second, port-less
/// "localhost" that doesn't group with it.
#[test]
fn a_favorited_share_off_445_files_under_the_same_server_name_a_cmdr_mount_uses() {
    let row = favorited_share_row("localhost", 11481, "private", None, "/Volumes/private", "smb-private-1");
    assert_eq!(
        row.server_name,
        crate::network::manual_servers::discovery_name("localhost", 11481)
    );
    assert_eq!(row.server_name, "localhost:11481");
    assert_eq!(
        row.address.as_deref(),
        Some("localhost"),
        "the address stays what the mount dialed"
    );
}

/// ❗ **A saved share's mount reads the Keychain at most once per server per session,
/// sharing the share list's memo** (`keychain::read_server_credentials_once`): a miss
/// stays spent, so a second dial (Try again, the next Enter) never raises another
/// system prompt, even once a password sits in the store behind the cache.
#[tokio::test]
async fn a_saved_share_reads_the_store_once_hit_or_miss() {
    let _secrets = crate::test_support::isolate_secrets();
    let host = "saved-share-once.local";

    assert_eq!(stored_password(host, "test_user_1").await, None, "nothing stored yet");
    let account = format!("smb://{}", crate::network::server_identity::credential_key(host));
    crate::secrets::store()
        .set(&account, b"test_user_1\x0012345678")
        .expect("stored behind the cache");

    assert_eq!(
        stored_password(host, "test_user_1").await,
        None,
        "the one read was spent on the miss"
    );
}

// -- an in-app-only dial that lands after its place moved --

/// A volume shaped like a registered in-app-only share: SMB backend, synthetic root.
fn registered_in_app_volume(volume_id: &str, root: &str) {
    use cmdr_fs::volume::{BackendKind, InMemoryVolume};

    crate::volume_registry::get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(volume_id),
        std::sync::Arc::new(
            InMemoryVolume::new("MovedShare")
                .with_root(root)
                .with_backend_kind(BackendKind::Smb),
        ),
    );
}

/// ❗ The dial to the old address set out before the move and landed after it: its
/// session is let go, ❌ not left registered as a connected share nobody asked for.
#[tokio::test]
async fn an_in_app_dial_that_lands_after_its_place_moved_lets_its_session_go() {
    let (place, volume_id) = ("in-app-moved-place", "in-app-moved-volume");
    registered_in_app_volume(volume_id, "smb-in-app://testnas.local:445/MovedShare");
    let (_cancel, attempt) = ATTEMPTS.register_dialing(
        "in-app-moved-attempt",
        vec![cmdr_fs::testing::test_volume_id(place)],
        DialTicket::now(),
    );

    let mut moving = crate::network::connect_wiring::start_move().await;
    moving.moved_away(MovablePlace::Volume(cmdr_fs::testing::test_volume_id(place)));
    drop(moving);

    assert!(
        land_in_app_only(&attempt, &cmdr_fs::testing::test_volume_id(volume_id))
            .await
            .is_none()
    );
    assert!(
        crate::volume_registry::get_volume_manager().get(volume_id).is_none(),
        "the refused landing unregisters the session it dialed"
    );
}

/// The other side of the same check: a dial whose place stayed put lands, and its
/// session stays registered.
#[tokio::test]
async fn an_in_app_dial_whose_place_stayed_put_keeps_its_session() {
    let (place, volume_id) = ("in-app-steady-place", "in-app-steady-volume");
    registered_in_app_volume(volume_id, "smb-in-app://testnas.local:445/SteadyShare");
    let (_cancel, attempt) = ATTEMPTS.register_dialing(
        "in-app-steady-attempt",
        vec![cmdr_fs::testing::test_volume_id(place)],
        DialTicket::now(),
    );

    let landing = land_in_app_only(&attempt, &cmdr_fs::testing::test_volume_id(volume_id)).await;
    let manager = crate::volume_registry::get_volume_manager();
    let still_registered = manager.get(volume_id).is_some();
    drop(landing);
    manager.unregister(volume_id);

    assert!(still_registered, "a landed dial's session is not touched");
}
