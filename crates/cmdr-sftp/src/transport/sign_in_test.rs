//! What Cmdr offers a server while signing in, asserted from the SERVER's side:
//! `test_peers::RecordingServer` writes down every key and password it's shown.

use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::credentials::InMemoryCredentials;
use cmdr_fs::volume::host::host_keys::InMemoryHostKeys;
use russh::MethodKind;
use russh::keys::ssh_key::LineEnding;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::auth::SignInReason;
use crate::transport::test_peers::*;
use crate::transport::{Opened, approve, open_session};

const PASSPHRASE: &str = "letmein";

/// Params for `server`, ❗ with the developer's own agent left out.
fn params_for(server: &RecordingServer) -> SftpConnectionParams {
    SftpConnectionParams::new("127.0.0.1", server.port, "test_user_1", "/").without_agent()
}

/// Dials `server` as far as the sign-in and answers how that went.
async fn sign_in(
    server: &RecordingServer,
    params: &SftpConnectionParams,
    stored: Option<&str>,
    round: Option<SignInRound>,
) -> Result<Entered, SignInReason> {
    let credentials = match stored {
        Some(secret) => InMemoryCredentials::new().with_entry(
            &params.credential_service(),
            Some(&params.username),
            &params.username,
            secret,
        ),
        None => InMemoryCredentials::new(),
    };
    let host = VolumeHost::builder()
        .host_keys(Arc::new(InMemoryHostKeys::new()))
        .credentials(Arc::new(credentials))
        .build();
    let host_key = fingerprint(server.host_key.public_key());
    approve(&host, "127.0.0.1", server.port, "ssh-ed25519", &host_key);
    let opened = open_session(params, &host, &CancellationToken::new())
        .await
        .expect("the test server answers");
    let Opened::Session(mut session) = opened else {
        panic!("its host key was approved a moment ago");
    };
    match authenticate(&mut session, params, &host, round.as_ref()).await {
        Ok(entered) => Ok(entered),
        Err(SftpConnectError::SignInRefused(refusal)) => Err(refusal.reason),
        Err(other) => panic!("a sign-in ends in or out, got {other:?}"),
    }
}

fn picked(with: SignInWith, typed: Option<&str>) -> Option<SignInRound> {
    Some(SignInRound {
        with,
        typed_secret: typed.map(str::to_string),
    })
}

fn keys_only(key: Option<&PrivateKey>) -> Door {
    Door {
        methods: vec![MethodKind::PublicKey],
        key: key.map(|key| key.public_key().clone()),
        ..Door::default()
    }
}

/// A key file in a folder of its own, taken away when dropped.
struct KeyOnDisk(PathBuf, #[expect(dead_code, reason = "holds the folder")] TestDir);

impl KeyOnDisk {
    fn writing(key: &PrivateKey, passphrase: Option<&str>) -> Self {
        let key = match passphrase {
            // The cheapest KDF settings: a test unlocks this, nobody attacks it.
            Some(passphrase) => key
                .encrypt_with(
                    russh::keys::ssh_key::Cipher::Aes256Ctr,
                    russh::keys::ssh_key::Kdf::Bcrypt {
                        salt: vec![7; 16],
                        rounds: 1,
                    },
                    7,
                    passphrase,
                )
                .expect("a key encrypts"),
            None => key.clone(),
        };
        let dir = TestDir::new("sftp-key");
        let path = dir.join("id_ed25519");
        let text = key.to_openssh(LineEnding::LF).expect("a key encodes");
        std::fs::write(&path, text.as_bytes()).expect("a temp file");
        Self(path, dir)
    }

    fn pick(&self) -> SignInWith {
        SignInWith::KeyFile {
            path: self.0.to_string_lossy().into_owned(),
        }
    }
}

// ── What the server takes ────────────────────────────────────────────

/// ❗ David's Mac: key-only, saved with neither an agent nor a key file.
#[tokio::test]
async fn a_password_never_reaches_a_server_that_takes_only_keys() {
    let server = RecordingServer::start(keys_only(None)).await;
    let params = params_for(&server);

    let refused = sign_in(&server, &params, Some("hunter2"), None).await;
    assert_eq!(refused.unwrap_err(), SignInReason::NothingOffered);

    let typed = sign_in(&server, &params, None, picked(SignInWith::Password, Some("hunter2"))).await;
    assert_eq!(typed.unwrap_err(), SignInReason::NothingOffered);

    assert_eq!(
        server.seen(),
        vec![Seen::None, Seen::None],
        "it was asked what it takes, and shown nothing"
    );
}

#[tokio::test]
async fn a_server_that_asks_for_nothing_lets_us_in() {
    let server = RecordingServer::start(Door {
        open: true,
        methods: vec![MethodKind::Password],
        ..Door::default()
    })
    .await;

    let entered = sign_in(&server, &params_for(&server), None, None)
        .await
        .expect("an open door");
    assert_eq!(entered.rung, AuthRungUsed::NoCredential);
}

#[tokio::test]
async fn a_refused_password_says_so_and_reports_the_keys_the_server_also_takes() {
    let server = RecordingServer::start(Door {
        methods: vec![MethodKind::PublicKey, MethodKind::Password],
        password: Some("openthedoor".to_string()),
        ..Door::default()
    })
    .await;
    let params = params_for(&server);

    let refused = sign_in(&server, &params, None, picked(SignInWith::Password, Some("nope"))).await;
    assert_eq!(refused.unwrap_err(), SignInReason::PasswordRejected);

    let entered = sign_in(&server, &params, Some("openthedoor"), None)
        .await
        .expect("the right password");
    assert_eq!(entered.rung, AuthRungUsed::Password);
    assert!(entered.accepts.public_key && entered.accepts.password);
}

/// `AuthenticationMethods publickey,password`: the key is right, and only half the way.
#[tokio::test]
async fn a_server_that_wants_a_key_and_then_a_password_gets_both() {
    let key = fresh_key();
    let server = RecordingServer::start(Door {
        password: Some("openthedoor".to_string()),
        key_then_password: true,
        ..keys_only(Some(&key))
    })
    .await;
    let file = KeyOnDisk::writing(&key, None);
    let params = params_for(&server).with_key_file(&file.0);

    let entered = sign_in(&server, &params, Some("openthedoor"), None)
        .await
        .expect("both factors");
    assert_eq!(entered.rung, AuthRungUsed::Password);

    // With no password anywhere, the next question is the password, ❌ not the key.
    let refused = sign_in(&server, &params, None, None).await;
    assert_eq!(refused.unwrap_err(), SignInReason::NothingOffered);
}

// ── A key file ───────────────────────────────────────────────────────

#[tokio::test]
async fn a_key_file_that_cannot_be_read_is_its_own_reason() {
    let server = RecordingServer::start(keys_only(None)).await;
    let missing = SignInWith::KeyFile {
        path: "/nowhere/id_ed25519".to_string(),
    };
    let params = missing.offered_with(params_for(&server));

    let refused = sign_in(&server, &params, None, picked(missing, None)).await;
    assert_eq!(refused.unwrap_err(), SignInReason::KeyFileUnreadable);
    assert_eq!(server.keys_offered(), Vec::<String>::new());
}

#[tokio::test]
async fn an_encrypted_key_file_asks_for_its_passphrase_and_knows_a_wrong_one() {
    let key = fresh_key();
    let server = RecordingServer::start(Door {
        methods: vec![MethodKind::PublicKey, MethodKind::Password],
        ..keys_only(Some(&key))
    })
    .await;
    let file = KeyOnDisk::writing(&key, Some(PASSPHRASE));
    let _agent = run_agent_holding(&[]).await;
    let params = file.pick().offered_with(params_for(&server));

    let needed = sign_in(&server, &params, None, picked(file.pick(), None)).await;
    assert_eq!(needed.unwrap_err(), SignInReason::KeyPassphraseNeeded);

    let wrong = sign_in(&server, &params, None, picked(file.pick(), Some("nope"))).await;
    assert_eq!(wrong.unwrap_err(), SignInReason::KeyPassphraseWrong);

    let entered = sign_in(&server, &params, None, picked(file.pick(), Some(PASSPHRASE)))
        .await
        .expect("the right passphrase");
    assert_eq!(
        entered.rung,
        AuthRungUsed::KeyFile {
            passphrase_protected: true
        }
    );
    // ❗ The server takes passwords too, and a passphrase is none of its business.
    assert_eq!(server.passwords(), Vec::<String>::new());
}

/// The stored secret unlocked the key, so it's the passphrase: a server that turns the
/// key down and takes passwords must not be told it.
#[tokio::test]
async fn a_stored_passphrase_is_never_sent_as_a_password() {
    let server = RecordingServer::start(Door {
        methods: vec![MethodKind::PublicKey, MethodKind::Password],
        ..Door::default()
    })
    .await;
    let file = KeyOnDisk::writing(&fresh_key(), Some(PASSPHRASE));
    let _agent = run_agent_holding(&[]).await;
    let params = params_for(&server).with_key_file(&file.0);

    let refused = sign_in(&server, &params, Some(PASSPHRASE), None).await;
    assert_eq!(refused.unwrap_err(), SignInReason::KeysRejected);
    assert_eq!(server.passwords(), Vec::<String>::new());
}

// ── The agent ────────────────────────────────────────────────────────

/// ❗ Without the person's say, no agent key is shown to anybody.
#[tokio::test]
async fn the_agents_keys_stay_home_until_somebody_picks_them() {
    let key = fresh_key();
    let server = RecordingServer::start(keys_only(Some(&key))).await;
    let _agent = run_agent_holding(std::slice::from_ref(&key)).await;
    let params = params_for(&server);

    let refused = sign_in(&server, &params, None, None).await;
    assert_eq!(refused.unwrap_err(), SignInReason::NothingOffered);
    assert_eq!(server.keys_offered(), Vec::<String>::new());

    let entered = sign_in(
        &server,
        &SignInWith::Agent.offered_with(params),
        None,
        picked(SignInWith::Agent, None),
    )
    .await
    .expect("the agent holds the key");
    assert_eq!(entered.rung, AuthRungUsed::Agent);
}

#[tokio::test]
async fn an_empty_agent_and_a_turned_down_key_are_two_reasons() {
    let server = RecordingServer::start(keys_only(None)).await;
    let params = SignInWith::Agent.offered_with(params_for(&server));

    {
        let _agent = run_agent_holding(&[]).await;
        let refused = sign_in(&server, &params, None, picked(SignInWith::Agent, None)).await;
        assert_eq!(refused.unwrap_err(), SignInReason::AgentHoldsNoKeys);
    }
    let _agent = run_agent_holding(&[fresh_key()]).await;
    let refused = sign_in(&server, &params, None, picked(SignInWith::Agent, None)).await;
    assert_eq!(refused.unwrap_err(), SignInReason::KeysRejected);
}

/// ❗ The one thing an encrypted key file may ask the agent for is itself, with the
/// agent switched off for everything else.
#[tokio::test]
async fn an_encrypted_key_file_is_signed_by_the_agent_and_no_other_key_is_shown() {
    let (ours, other) = (fresh_key(), fresh_key());
    let server = RecordingServer::start(keys_only(Some(&ours))).await;
    let file = KeyOnDisk::writing(&ours, Some(PASSPHRASE));
    let _agent = run_agent_holding(&[other, ours.clone()]).await;
    let params = params_for(&server).with_key_file(&file.0);

    let entered = sign_in(&server, &params, None, None)
        .await
        .expect("the agent holds the key");

    assert_eq!(entered.rung, AuthRungUsed::KeyFileThroughAgent);
    assert_eq!(server.keys_offered(), vec![fingerprint(ours.public_key())]);
}

/// An agent holding only somebody else's key is no help, and says nothing to the server.
#[tokio::test]
async fn an_encrypted_key_file_the_agent_does_not_hold_falls_back_to_its_passphrase() {
    let (ours, other) = (fresh_key(), fresh_key());
    let server = RecordingServer::start(keys_only(Some(&ours))).await;
    let file = KeyOnDisk::writing(&ours, Some(PASSPHRASE));
    let _agent = run_agent_holding(&[other]).await;
    let params = params_for(&server).with_key_file(&file.0);

    let refused = sign_in(&server, &params, None, None).await;
    assert_eq!(refused.unwrap_err(), SignInReason::KeyPassphraseNeeded);
    assert_eq!(server.keys_offered(), Vec::<String>::new());

    let entered = sign_in(&server, &params, Some(PASSPHRASE), None)
        .await
        .expect("the stored passphrase");
    assert_eq!(
        entered.rung,
        AuthRungUsed::KeyFile {
            passphrase_protected: true
        }
    );
    assert_eq!(server.keys_offered(), vec![fingerprint(ours.public_key())]);
}

// ── Signatures ───────────────────────────────────────────────────────

#[test]
fn rsa_signs_with_a_hash_openssh_still_accepts() {
    // `None` maps to the legacy SHA-1 `ssh-rsa`, which OpenSSH has refused since
    // 8.8, so an RSA-only server would reject every key we offered.
    assert_eq!(rsa_hash_alg(Algorithm::Rsa { hash: None }), Some(HashAlg::Sha512));
    assert_eq!(rsa_hash_alg(Algorithm::Ed25519), None);
}
