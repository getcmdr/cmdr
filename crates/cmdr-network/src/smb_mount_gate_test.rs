//! The kernel-mount gate under "Always require SMB encryption" (#966): what
//! `smbutil statshares` says, and what the gate does with it. Nextest runs each
//! test in its own process, so a switch flipped here reaches no other test.

use super::*;
use crate::from_app::FromApp;
use crate::testing::OwnNetwork;
use cmdr_fs::app_path::{AppName, AppPathBuf, PathArithmetic};
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::testing::TestDir;

/// `smbutil statshares -m` on a share mounted from the `auth` fixture as is (Samba
/// offers a cipher and asks for none, so macOS doesn't encrypt), trimmed to its
/// header and the rows around the one read (macOS 27.0.1, 2026-11-05).
const IN_THE_CLEAR: &str = "
==================================================================================================
SHARE                         ATTRIBUTE TYPE                VALUE
==================================================================================================
private
                              SERVER_NAME                   127.0.0.1
                              SMB_VERSION                   SMB_3.1.1
                              SMB_ENCRYPT_ALGORITHMS        AES_128_CCM_ENABLED
                              SMB_ENCRYPT_ALGORITHMS        AES_256_GCM_ENABLED
                              SMB_CURR_ENCRYPT_ALGORITHM    OFF
                              SMB_SIGN_ALGORITHMS           AES_128_CMAC_ENABLED
                              SMB_CURR_SIGN_ALGORITHM       AES_128_GMAC
                              SIGNING_ON                    TRUE

--------------------------------------------------------------------------------------------------
";

/// The same fixture with `smb encrypt = required`, which makes macOS encrypt.
const ENCRYPTED: &str = "
==================================================================================================
SHARE                         ATTRIBUTE TYPE                VALUE
==================================================================================================
private
                              SERVER_NAME                   127.0.0.1
                              SMB_VERSION                   SMB_3.1.1
                              SMB_ENCRYPT_ALGORITHMS        AES_128_CCM_ENABLED
                              SMB_CURR_ENCRYPT_ALGORITHM    AES-128-GCM
                              SMB_CURR_SIGN_ALGORITHM       AES_128_GMAC
                              ENCRYPTION_REQUIRED           TRUE

--------------------------------------------------------------------------------------------------
";

/// What `smbutil statshares -m` prints for a path that isn't an SMB mount (exit 64).
const NOT_A_MOUNT: &str = "
==================================================================================================
SHARE                         ATTRIBUTE TYPE                VALUE
==================================================================================================

--------------------------------------------------------------------------------------------------
";

#[test]
fn statshares_says_which_mounts_are_encrypted() {
    assert_eq!(parse_statshares(IN_THE_CLEAR), MountEncryption::NotEncrypted);
    assert_eq!(parse_statshares(ENCRYPTED), MountEncryption::Encrypted);
}

/// No row, or a row with no value, proves nothing, and the gate keeps such a mount refused.
#[test]
fn a_table_without_the_row_proves_nothing() {
    assert_eq!(parse_statshares(NOT_A_MOUNT), MountEncryption::Unknown);
    assert_eq!(parse_statshares(""), MountEncryption::Unknown);
    assert_eq!(
        parse_statshares("                              SMB_CURR_ENCRYPT_ALGORITHM\n"),
        MountEncryption::Unknown
    );
}

fn gate_over(own: &FromApp, dir: &AppTestDir) -> UnverifiedSmbMount {
    UnverifiedSmbMount::new(
        cmdr_volumes::discovery::local_volume_on_mount("share", dir.native(), MountClass::SmbShare, own.host.clone())
            .expect("a scratch folder is a mount root"),
        dir.native().to_path_buf(),
        own.host.clone(),
        own.live.clone(),
    )
}

/// `name` inside the scratch folder, as an app path.
fn child(dir: &AppTestDir, name: &str) -> AppPathBuf {
    let name = AppName::from_app_spelling(name).expect("a plain name");
    dir.app_path().join(name).expect("a name inside the folder")
}

/// A mount that never proves encrypted (a scratch folder isn't an SMB mount at all,
/// so the probe can't tell) is refused while encryption is required, listing,
/// reading, and writing alike, with the typed error that names the setting.
#[tokio::test]
async fn an_unproven_mount_is_refused_while_encryption_is_required() {
    let own = OwnNetwork::new();
    let dir = AppTestDir::new("smb-gate-refused");
    std::fs::write(dir.native().join("a.txt"), b"a").expect("writes the fixture");
    cmdr_smb::SmbEncryption::set_required(true);
    let gate = gate_over(&own, &dir);

    assert!(matches!(
        gate.list_directory(dir.app_path(), None).await,
        Err(VolumeError::EncryptionRequired(_))
    ));
    assert!(matches!(
        gate.get_metadata(&child(&dir, "a.txt")).await,
        Err(VolumeError::EncryptionRequired(_))
    ));
    assert!(matches!(
        gate.open_read_stream(&child(&dir, "a.txt")).await,
        Err(VolumeError::EncryptionRequired(_))
    ));
    assert!(matches!(
        gate.create_directory(&child(&dir, "new")).await,
        Err(VolumeError::EncryptionRequired(_))
    ));
    assert!(!dir.native().join("new").exists(), "nothing went through the mount");
    cmdr_smb::SmbEncryption::set_required(false);
}

/// The requirement lifted: the gate hands the listing to the mount at once, before
/// the registry has swapped it out.
#[tokio::test]
async fn a_lifted_requirement_lets_the_listing_through() {
    let own = OwnNetwork::new();
    let dir = AppTestDir::new("smb-gate-lifted");
    std::fs::write(dir.native().join("a.txt"), b"a").expect("writes the fixture");
    cmdr_smb::SmbEncryption::set_required(false);
    let gate = gate_over(&own, &dir);

    let entries = gate
        .list_directory(dir.app_path(), None)
        .await
        .expect("lists through the mount");
    assert_eq!(entries.len(), 1);
}

/// Flipping the requirement re-registers the SMB kernel mounts the registry serves,
/// both ways, and leaves every other volume alone.
#[tokio::test]
async fn a_flip_moves_every_smb_mount_behind_the_gate_and_back() {
    let own = OwnNetwork::new();
    let share = TestDir::new("smb-gate-flip-share");
    let disk = TestDir::new("smb-gate-flip-disk");
    let manager = own.live.registry;
    let (share_id, disk_id) = ("test-smb-gate-flip-share", "test-smb-gate-flip-disk");
    cmdr_smb::SmbEncryption::set_required(false);
    manager.register(
        &cmdr_fs::testing::test_volume_id(share_id),
        mount_volume("share", &share, MountClass::SmbShare, &own.host, &own.live).expect("a mount root"),
    );
    manager.register(
        &cmdr_fs::testing::test_volume_id(disk_id),
        mount_volume("disk", &disk, MountClass::LocalDisk, &own.host, &own.live).expect("a mount root"),
    );

    cmdr_smb::SmbEncryption::set_required(true);
    follow_requirement(&own.host, &own.live).await;
    let gated = manager.get(share_id).expect("the share stays registered");
    assert!(
        gated.as_any().is::<UnverifiedSmbMount>(),
        "the share is behind the gate"
    );
    assert!(
        refuses(own.live.registry, share_id).await,
        "a scratch folder never proves encrypted"
    );
    assert!(cmdr_volumes::discovery::is_local_volume(
        manager.get(disk_id).expect("registered").as_ref()
    ));

    cmdr_smb::SmbEncryption::set_required(false);
    follow_requirement(&own.host, &own.live).await;
    assert!(
        cmdr_volumes::discovery::is_local_volume(manager.get(share_id).expect("registered").as_ref()),
        "the requirement lifted hands the share back to the plain mount"
    );
    assert!(!refuses(own.live.registry, share_id).await);

    manager.unregister(share_id);
    manager.unregister(disk_id);
}

/// Every SMB kernel mount goes through the gate while encryption is required, and
/// none does while it isn't; other mounts never do.
#[tokio::test]
async fn the_gate_stands_only_for_an_smb_mount_under_the_requirement() {
    let own = OwnNetwork::new();
    let dir = TestDir::new("smb-gate-choice");
    cmdr_smb::SmbEncryption::set_required(false);
    assert!(cmdr_volumes::discovery::is_local_volume(
        mount_volume("share", &dir, MountClass::SmbShare, &own.host, &own.live)
            .expect("a mount root")
            .as_ref()
    ));
    cmdr_smb::SmbEncryption::set_required(true);
    assert!(
        mount_volume("share", &dir, MountClass::SmbShare, &own.host, &own.live)
            .expect("a mount root")
            .as_any()
            .is::<UnverifiedSmbMount>()
    );
    assert!(cmdr_volumes::discovery::is_local_volume(
        mount_volume("disk", &dir, MountClass::OtherNetwork, &own.host, &own.live)
            .expect("a mount root")
            .as_ref()
    ));
    cmdr_smb::SmbEncryption::set_required(false);
}

/// The registry survives a mount root holding a `..`: building its volume answers `None` (and
/// logs why) instead of panicking, so a registration sweep or a mount event goes on without it.
#[test]
#[cfg(unix)] // POSIX-only: mount roots spelled the POSIX way.
fn the_registry_survives_a_dot_dot_mount_root() {
    let own = OwnNetwork::new();
    use std::path::Path;

    for root in [Path::new("/Volumes/.."), Path::new("/Volumes/../X"), Path::new("")] {
        assert!(
            cmdr_volumes::discovery::local_volume_on_mount("other", root, MountClass::LocalDisk, own.host.clone())
                .is_none(),
            "{root:?}"
        );
        assert!(
            mount_volume("share", root, MountClass::LocalDisk, &own.host, &own.live).is_none(),
            "{root:?}"
        );
        assert!(
            mount_volume("share", root, MountClass::SmbShare, &own.host, &own.live).is_none(),
            "{root:?}"
        );
    }
}
