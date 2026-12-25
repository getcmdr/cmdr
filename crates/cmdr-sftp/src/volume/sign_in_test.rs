//! Signing back in on a live volume: what a person picks, against real servers.
//!
//! The offers themselves are `transport/sign_in_test.rs`'s; this is what a VOLUME does
//! with the answer: what it asks for next, what it keeps, and how it comes back.

use cmdr_fs::volume::{SignInShape, SshAsk, Volume, VolumeError};
use tokio_util::sync::CancellationToken;

use super::testing::*;
use super::{SftpVolume, SignInAnswer};
use crate::SftpConnectError;
use crate::auth::{SignInReason, SignInRound, SignInWith};

fn picking(with: SignInWith) -> SignInRound {
    SignInRound {
        with,
        typed_secret: None,
    }
}

fn key_file(path: &std::path::Path) -> SignInWith {
    SignInWith::KeyFile {
        path: path.to_string_lossy().into_owned(),
    }
}

/// Signs in on `volume`, answering why it was refused.
async fn refused(volume: &SftpVolume, round: SignInRound) -> SignInReason {
    match volume.sign_in(round, false, CancellationToken::new()).await {
        Err(SftpConnectError::SignInRefused(refusal)) => refusal.reason,
        other => panic!("expected a refused sign-in, got {other:?}"),
    }
}

/// A key-only server saved with no key and no agent, whose session dropped: ❌ no
/// password box, and only the pick that CONNECTED stays.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_a_key_only_volume_asks_for_a_key_and_keeps_the_one_that_worked() {
    let key = fixture_key_path("keyonly");
    let params = fixture_params("KEYONLY", 12481).with_key_file(&key);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params.clone()).await;
    volume.set_redial_params(&params.remote_root, None, false);
    volume.simulate_session_loss().await;

    let down = volume.attempt_reconnect().await;
    assert!(
        matches!(down, Err(VolumeError::PermissionDenied { .. })),
        "got {down:?}"
    );
    assert_eq!(
        volume.sign_in_prompt(),
        SignInShape::Ssh {
            ask: SshAsk::Keys,
            password_accepted: false
        }
    );

    let missing = key_file(std::path::Path::new("/nowhere/id_ed25519"));
    assert_eq!(
        refused(&volume, picking(missing)).await,
        SignInReason::KeyFileUnreadable
    );
    assert_eq!(
        volume.redial_params().key_file,
        None,
        "a pick that didn't connect leaves nothing"
    );

    let called_off = CancellationToken::new();
    called_off.cancel();
    let cancelled = volume.sign_in(picking(key_file(&key)), false, called_off).await;
    assert!(
        matches!(cancelled, Err(SftpConnectError::Cancelled)),
        "got {cancelled:?}"
    );
    assert_eq!(
        volume.redial_params().key_file,
        None,
        "and neither does a cancelled one"
    );

    let signed_in = volume
        .sign_in(picking(key_file(&key)), false, CancellationToken::new())
        .await;
    assert!(matches!(signed_in, Ok(SignInAnswer::SignedIn(_))), "got {signed_in:?}");
    assert_eq!(volume.redial_params().key_file, Some(key));
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
}

/// ❗ What the SSH-config aliases lean on: `keyFile` plus `useAgent: false`, an encrypted
/// file, and an agent that holds its key among others. It connects with no passphrase
/// anywhere, and comes back the same way.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_an_encrypted_key_the_agent_holds_needs_no_passphrase() {
    use crate::auth::{AuthRungUsed, UnattendedReconnect};
    use crate::transport::test_peers::{fresh_key, run_agent_holding, unlocked};

    let key = fixture_key_path("passphrase");
    let agent = run_agent_holding(&[fresh_key(), unlocked(&key, FIXTURE_KEY_PASSPHRASE)]).await;
    let params = fixture_params("PASSPHRASE", 12482).with_key_file(&key);
    let host = fixture_host(&params, None);

    let volume = connect_fixture(&host, params).await;
    assert_eq!(volume.auth_rung(), AuthRungUsed::KeyFileThroughAgent);
    assert_eq!(volume.sign_in_prompt(), SignInShape::Nothing);
    assert_eq!(volume.unattended_reconnect().await, UnattendedReconnect::Ready);

    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("nothing has to be asked");
    assert_eq!(volume.auth_rung(), AuthRungUsed::KeyFileThroughAgent);

    // The agent goes away, so the file is locked again: the passphrase, by its name.
    drop(agent);
    volume.simulate_session_loss().await;
    assert!(volume.attempt_reconnect().await.is_err());
    assert_eq!(
        volume.sign_in_prompt(),
        SignInShape::Ssh {
            ask: SshAsk::KeyPassphrase,
            password_accepted: false
        }
    );
    let wrong = SignInRound {
        with: SignInWith::KeyPassphrase,
        typed_secret: Some("nope".to_string()),
    };
    assert_eq!(refused(&volume, wrong).await, SignInReason::KeyPassphraseWrong);
    let right = SignInRound {
        with: SignInWith::KeyPassphrase,
        typed_secret: Some(FIXTURE_KEY_PASSPHRASE.to_string()),
    };
    let signed_in = volume.sign_in(right, false, CancellationToken::new()).await;
    assert!(matches!(signed_in, Ok(SignInAnswer::SignedIn(_))), "got {signed_in:?}");
}
