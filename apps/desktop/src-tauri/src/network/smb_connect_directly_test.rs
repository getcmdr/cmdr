//! Tests for `smb_connect_directly.rs`: what "Connect directly" answers when
//! there's no OS-mounted SMB share behind the volume anymore.

use super::*;
use crate::network::from_app::FromApp;
use crate::network::testing::OwnNetwork;
use crate::test_support::TestDir;
use cmdr_local::LocalVolume;
use std::sync::Arc;

/// An id no test ever registers a volume under.
const NEVER_REGISTERED: &str = "test-connect-directly-never-registered";

/// A volume registered in the test's own registry.
struct Registered(String);

impl Registered {
    fn at(own: &FromApp, label: &str, root: &std::path::Path) -> Self {
        let id = format!("test-connect-directly-{label}");
        own.live.registry.register(
            &cmdr_fs::testing::test_volume_id(&id),
            Arc::new(LocalVolume::local_folder(label, root, own.host.clone())),
        );
        Self(id)
    }
}

/// The ERR-SHUSC shape: the notice outlived its volume, and every press of its
/// button ran into an id nothing is registered under.
#[tokio::test]
async fn an_id_nothing_is_registered_under_answers_volume_gone() {
    let own = OwnNetwork::new();
    let answer = connect_directly(&own, NEVER_REGISTERED).await;

    assert!(matches!(answer, UpgradeResult::VolumeGone), "got {answer:?}");
}

/// The volume is still registered, but its mount point went away before the
/// mount watcher caught up.
#[tokio::test]
async fn a_volume_whose_mount_point_is_gone_answers_volume_gone() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("connect_directly_unmounted");
    let volume = Registered::at(&own, "unmounted", &dir.join("unmounted"));

    let answer = connect_directly(&own, &volume.0).await;

    assert!(matches!(answer, UpgradeResult::VolumeGone), "got {answer:?}");
}

/// Something is mounted there, just not an SMB share.
#[tokio::test]
async fn a_volume_on_another_filesystem_answers_not_smb_mount() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("connect_directly_local");
    let volume = Registered::at(&own, "local", &dir);

    let answer = connect_directly(&own, &volume.0).await;

    assert!(matches!(answer, UpgradeResult::NotSmbMount), "got {answer:?}");
}

/// A mount whose server went quiet blocks `statfs` for as long as it stays quiet,
/// and "Connecting directly…" spun for all of it. The read is bounded, and the
/// answer says the mount isn't responding rather than dialing anything.
#[tokio::test]
async fn a_mount_that_doesnt_answer_in_time_answers_mount_not_responding() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("connect_directly_hung");
    let volume = Registered::at(&own, "hung", &dir);
    // Stands in for a `statfs` on a hung mount: it returns only once the test lets it.
    let (release, hung) = std::sync::mpsc::channel::<()>();

    let answer = tokio::time::timeout(
        Duration::from_secs(3),
        find_mounted_share_within(own.live.registry, &volume.0, Duration::from_millis(200), move |_| {
            let _ = hung.recv();
            MountRead::Gone
        }),
    )
    .await;
    // Frees the blocking thread whichever way it went.
    let _ = release.send(());

    match answer {
        Ok(Err(UpgradeResult::MountNotResponding)) => {}
        Ok(other) => panic!("a mount that doesn't answer must be MountNotResponding, got {other:?}"),
        Err(_) => panic!("the mount read isn't bounded: still waiting after 3 s"),
    }
}

/// The sign-in sheet's door looks first too, so a share that went away while the
/// user typed comes back as gone rather than as a breakdown.
#[tokio::test]
async fn the_sign_in_door_answers_volume_gone_too() {
    let own = OwnNetwork::new();
    let answer = connect_directly_with_credentials(
        &own,
        NEVER_REGISTERED,
        Some("test_user_3".to_string()),
        Some("hunter2".to_string()),
        false,
    )
    .await;

    assert!(matches!(answer, UpgradeResult::VolumeGone), "got {answer:?}");
}

/// What the sign-in sheet opens saying, for each refusal.
///
/// A guest turned away anywhere offered nothing, so it's asked for a sign-in. An
/// account the SHARE turned away signed in fine: answering "wrong password" kept the
/// sheet asking for a password that worked, round after round (ERR-SHUSC).
#[test]
fn each_refusal_tells_the_sheet_what_to_ask_for() {
    use crate::network::smb_connect_failure::{Refusal, RefusedAt, SignInIdentity};

    let table = [
        (
            SignInIdentity::Guest,
            RefusedAt::SignIn,
            CredentialsNeededReason::NoCredential,
        ),
        (
            SignInIdentity::Guest,
            RefusedAt::Share,
            CredentialsNeededReason::NoCredential,
        ),
        (
            SignInIdentity::Account,
            RefusedAt::SignIn,
            CredentialsNeededReason::CredentialRejected,
        ),
        (
            SignInIdentity::Account,
            RefusedAt::Share,
            CredentialsNeededReason::AccountNotPermitted,
        ),
    ];
    for (identity, at, expected) in table {
        assert_eq!(
            CredentialsNeededReason::from(Refusal { identity, at }),
            expected,
            "{identity:?} refused at {at:?}"
        );
    }
}

/// What the kernel-mount notice learns from an auto upgrade's failed dial: a refusal
/// says the share needs an account (and whether a saved one was turned away), while a
/// server that wasn't reached says nothing about accounts at all. Before, a guest
/// refused at sign-in reached the notice as a bare `Unexpected`, worded "try again".
#[test]
fn a_refused_dial_says_which_sign_in_the_share_needs() {
    use smb2::types::Command;
    use smb2::types::status::NtStatus;

    let logon_failure = || smb2::Error::Protocol {
        status: NtStatus::LOGON_FAILURE,
        command: Command::SessionSetup,
    };
    let denied_at_share = || smb2::Error::Protocol {
        status: NtStatus::ACCESS_DENIED,
        command: Command::TreeConnect,
    };
    let unreachable = || smb2::Error::Io(std::io::Error::from(std::io::ErrorKind::HostUnreachable));

    let table: [(smb2::Error, Option<&str>, Option<CredentialsNeededReason>); 6] = [
        (logon_failure(), None, Some(CredentialsNeededReason::NoCredential)),
        (denied_at_share(), None, Some(CredentialsNeededReason::NoCredential)),
        (
            logon_failure(),
            Some("test_user_1"),
            Some(CredentialsNeededReason::CredentialRejected),
        ),
        (
            denied_at_share(),
            Some("test_user_1"),
            Some(CredentialsNeededReason::AccountNotPermitted),
        ),
        (unreachable(), None, None),
        (unreachable(), Some("test_user_1"), None),
    ];
    for (error, username, expected) in table {
        assert_eq!(
            CredentialsNeededReason::of_refused_dial(&error, username),
            expected,
            "{error:?} as {username:?}"
        );
    }
}

/// The wire shape the frontend switches on: a camelCase tag, and no English
/// sentence beside it.
#[test]
fn the_reason_crosses_ipc_as_a_tag() {
    let answer = UpgradeResult::CredentialsNeeded {
        server: "observermch".to_string(),
        share: "data".to_string(),
        port: 445,
        display_name: "observermch".to_string(),
        username_hint: Some("test_user_1".to_string()),
        reason: CredentialsNeededReason::AccountNotPermitted,
    };
    let json = serde_json::to_value(&answer).expect("an UpgradeResult serializes");

    assert_eq!(json["status"], "credentialsNeeded");
    assert_eq!(json["reason"], "accountNotPermitted");
    assert_eq!(json.get("message"), None);
}

/// The saved-password door looks before it could raise the Keychain consent
/// dialog, so a gone share never costs the user a system prompt.
#[tokio::test]
async fn the_saved_password_door_answers_volume_gone_too() {
    let own = OwnNetwork::new();
    let asked = crate::network::system_saved_password::PersonAsked::in_a_test();
    let answer = connect_directly_with_system_saved_password(&own, NEVER_REGISTERED, &asked).await;

    assert!(matches!(answer, UpgradeResult::VolumeGone), "got {answer:?}");
}

/// Asking for a direct session is consent to one, so it turns the share's "Use
/// Cmdr's fast direct connection" switch back on before dialing. Without that, a
/// share switched off could only be upgraded by hand, one press at a time, and
/// would stay on the OS mount again at every launch.
#[tokio::test]
async fn asking_for_a_direct_session_switches_the_share_back_on() {
    let own = OwnNetwork::new();
    use crate::network::known_shares::{direct_connection_enabled, set_direct_connection_enabled};

    let dir = TestDir::new("connect_directly_consent");
    let volume = Registered::at(&own, "consent", &dir);
    let (server, share) = ("198.51.100.44", "switched-off");
    set_direct_connection_enabled(server, share, false);

    let found = claim_mounted_share_within(own.live.registry, &volume.0, Duration::from_secs(3), move |_| {
        MountRead::Smb(SmbMountInfo {
            server: server.to_string(),
            share: share.to_string(),
            subpath: None,
            username: None,
            port: 445,
        })
    })
    .await;

    let enabled = direct_connection_enabled(&[server], share);
    set_direct_connection_enabled(server, share, true);
    assert!(found.is_ok(), "the share is there: {found:?}");
    assert!(enabled, "asking for the direct session must switch the share back on");
}

/// An agent's tool and the indexer reach the upgrade with nobody clicking for it. Both used the
/// person's door, which connected a switched-off share AND switched it back on: turning drive
/// indexing off and on again was enough.
#[tokio::test]
async fn an_upgrade_nobody_clicked_for_leaves_what_a_person_switched_off() {
    let own = OwnNetwork::new();
    use crate::network::known_shares::{direct_connection_enabled, set_direct_connection_enabled};
    use crate::network::smb_switches::set_direct_smb_enabled;

    let dir = TestDir::new("connect_directly_unasked");
    let volume = Registered::at(&own, "unasked", &dir);
    let (server, share) = ("198.51.100.45", "stays-off");
    let limit = Duration::from_secs(3);

    set_direct_connection_enabled(server, share, false);
    let share_off =
        connect_directly_unless_switched_off_within(&own, &volume.0, limit, move |_| mounted_share(server, share))
            .await;
    let still_off = !direct_connection_enabled(&[server], share);
    set_direct_connection_enabled(server, share, true);

    set_direct_smb_enabled(false);
    let all_off =
        connect_directly_unless_switched_off_within(&own, &volume.0, limit, move |_| mounted_share(server, share))
            .await;
    let clicked = claim_mounted_share_within(own.live.registry, &volume.0, limit, move |_| {
        mounted_share(server, share)
    })
    .await;
    set_direct_smb_enabled(true);

    assert!(
        matches!(share_off, Err(DirectConnectionOff)),
        "the share's switch: {share_off:?}"
    );
    assert!(still_off, "and it stays off");
    assert!(matches!(all_off, Err(DirectConnectionOff)), "the setting: {all_off:?}");
    assert!(clicked.is_ok(), "a person's click still goes through: {clicked:?}");
}

/// A mount read that finds `share` from `server`.
fn mounted_share(server: &str, share: &str) -> MountRead {
    MountRead::Smb(SmbMountInfo {
        server: server.to_string(),
        share: share.to_string(),
        subpath: None,
        username: None,
        port: 445,
    })
}

/// A guest's mount has no password to save, so asking for one had no answer: "Turn on direct
/// connection" in the delete dialog ended at a sign-in on a share that connects by itself (#2298).
#[tokio::test]
async fn a_guests_mount_connects_as_a_guest_and_an_accounts_mount_asks() {
    use cmdr_smb::volume::testing::memory_server::MemorySmbServer;

    let own = OwnNetwork::new();
    let server = MemorySmbServer::start(&["docs"]).await;
    let port = server.port();
    let mounted_as = move |account: Option<&'static str>| {
        move |_: &str| {
            MountRead::Smb(SmbMountInfo {
                server: "127.0.0.1".to_string(),
                share: "docs".to_string(),
                subpath: None,
                username: account.map(str::to_string),
                port,
            })
        }
    };
    let limit = Duration::from_secs(3);
    let dir = TestDir::new("connect_directly_guest");

    let account = Registered::at(&own, "account", &dir);
    let asked =
        connect_directly_unless_switched_off_within(&own, &account.0, limit, mounted_as(Some("test_user_1"))).await;
    assert!(
        matches!(asked, Ok(UpgradeResult::CredentialsNeeded { .. })),
        "{asked:?}"
    );

    let guest = Registered::at(&own, "guest", &dir);
    let connected = connect_directly_unless_switched_off_within(&own, &guest.0, limit, mounted_as(Some("GUEST"))).await;
    assert!(matches!(connected, Ok(UpgradeResult::Success)), "{connected:?}");
    let volume = own.live.registry.get(&guest.0).expect("registered");
    assert_eq!(volume.backend_kind(), cmdr_fs::volume::BackendKind::Smb);
}
