//! How the share listing treats a host the person means to sign in to.

use super::*;
use crate::network::smb_cache::cache_shares;
use crate::network::testing::{Heard, RecordedEvents};

fn listing(auth_mode: AuthMode) -> ShareListResult {
    ShareListResult {
        shares: Vec::new(),
        auth_mode,
        from_cache: false,
    }
}

/// ❗ **A host someone typed an account for never answers with a guest
/// listing.** On a `map to guest = bad user` Samba a guest "succeeds" with an
/// almost-empty list, and the person has already said they want to sign in. So
/// a guest listing in the cache doesn't count, and nothing is dialed as guest:
/// the answer is "sign in", which the frontend takes to the Keychain and then
/// the sheet. `host.invalid` proves nothing was dialed, since reaching it would
/// be a `HostUnreachable`.
#[tokio::test]
async fn a_host_that_wants_an_account_asks_for_one_instead_of_listing_as_guest() {
    cache_shares("wants-account-guest-cached", &listing(AuthMode::GuestAllowed), 60_000);

    let answer = list_shares(
        "wants-account-guest-cached",
        "host.invalid",
        None,
        445,
        None,
        GuestAttempt::Skip,
        Some(2_000),
        Some(0),
        &RecordedEvents::default(),
    )
    .await;

    assert!(
        matches!(answer, Err(ShareListError::AuthRequired { .. })),
        "got {answer:?}"
    );
}

/// A server name that doesn't resolve (ERR-VPGWJ: a saved `NUC8`) answers "couldn't find
/// it", as guest and with an account alike, ❌ never the `ProtocolError` that read as
/// "Something went wrong" and sent the listing to a CLI that asks the same resolver.
/// `host.invalid` never resolves (RFC 6761).
#[tokio::test]
async fn a_name_that_does_not_resolve_is_resolution_failed_without_a_cli_fallback() {
    for credentials in [None, Some(("test_user_1", "12345678"))] {
        let answer = list_shares(
            "unresolvable-name",
            "host.invalid",
            None,
            445,
            credentials,
            GuestAttempt::Try,
            Some(5_000),
            Some(0),
            &RecordedEvents::default(),
        )
        .await;

        assert!(
            matches!(answer, Err(ShareListError::ResolutionFailed { .. })),
            "has_creds={}: got {answer:?}",
            credentials.is_some()
        );
    }
}

/// A server that takes the TCP connection and closes it on the first bytes it reads,
/// the way an SMB1-only server treats an SMB2 NEGOTIATE (ERR-BAJ53).
async fn hang_up_server() -> (u16, tokio::task::JoinHandle<()>) {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 64];
            let _ = socket.read(&mut buf).await;
        }
    });
    (port, server)
}

/// What the negotiate probe says about the server at `127.0.0.1:port`, after a listing
/// that lost its connection.
async fn probe(err: &smb2::Error, port: u16, timeout: Duration) -> Option<ShareListError> {
    negotiate_hang_up(err, "testnas.local", Some("127.0.0.1"), port, timeout).await
}

#[tokio::test]
async fn a_server_that_hangs_up_on_negotiate_reads_as_protocol_unsupported() {
    let (port, server) = hang_up_server().await;
    let refusal = probe(&smb2::Error::Disconnected, port, Duration::from_secs(2)).await;
    server.abort();
    assert!(
        matches!(refusal, Some(ShareListError::ProtocolUnsupported { .. })),
        "got {refusal:?}"
    );
}

/// An SMB1 server that does answer, in SMB1's own framing (`\xffSMB`), ends the probe
/// the same way: smb2 can't read the frame and drops the connection.
#[tokio::test]
async fn a_server_that_answers_in_smb1_framing_reads_as_protocol_unsupported() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(&[0, 0, 0, 8, 0xff, b'S', b'M', b'B', 0, 0, 0, 0])
                .await;
            let mut held = [0u8; 64];
            let _ = socket.read(&mut held).await;
        }
    });
    let refusal = probe(&smb2::Error::Disconnected, port, Duration::from_secs(2)).await;
    server.abort();
    assert!(
        matches!(refusal, Some(ShareListError::ProtocolUnsupported { .. })),
        "got {refusal:?}"
    );
}

/// A server that's gone (nothing listens) is an outage, not a hang-up.
#[tokio::test]
async fn a_server_that_is_gone_is_no_negotiate_hang_up() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let refusal = probe(&smb2::Error::Disconnected, port, Duration::from_secs(2)).await;
    assert!(refusal.is_none(), "got {refusal:?}");
}

/// A server that takes the connection and stays silent never hung up: the probe's own
/// deadline ends it, and the listing keeps its classification.
#[tokio::test]
async fn a_silent_server_is_no_negotiate_hang_up() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let silent = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let refusal = probe(&smb2::Error::Disconnected, port, Duration::from_millis(300)).await;
    silent.abort();
    assert!(refusal.is_none(), "got {refusal:?}");
}

/// Only a lost connection is worth the second dial: a timeout, a refusal, or a TCP
/// connect that never got through is its own answer, so the probe never runs (the
/// hang-up server would say yes).
#[tokio::test]
async fn only_a_lost_connection_is_probed() {
    let (port, server) = hang_up_server().await;
    for err in [
        smb2::Error::Timeout,
        smb2::Error::Auth {
            message: "bad password".to_string(),
        },
        smb2::Error::ConnectFailed {
            host: "testnas.local".to_string(),
            attempts: Vec::new(),
        },
    ] {
        let refusal = probe(&err, port, Duration::from_secs(2)).await;
        assert!(refusal.is_none(), "{err:?} got {refusal:?}");
    }
    server.abort();
}

/// A server that closes the connection right after smb2's NEGOTIATE (SMB1-only, ERR-BAJ53)
/// is online, so it reads as `ProtocolUnsupported`, ❌ never `HostUnreachable`, on the guest
/// leg and the account leg alike.
#[tokio::test]
async fn a_server_that_hangs_up_on_negotiate_is_not_called_unreachable() {
    let (port, server) = hang_up_server().await;

    for credentials in [None, Some(("test_user_1", "12345678"))] {
        let answer = list_shares_smb2(
            "testnas.local",
            Some("127.0.0.1"),
            port,
            credentials,
            GuestAttempt::Try,
            Duration::from_secs(4),
        )
        .await;
        assert!(
            matches!(answer, Err(ShareListError::ProtocolUnsupported { .. })),
            "credentials={} got {answer:?}",
            credentials.is_some()
        );
    }
    server.abort();
}

/// ❗ **Credentials the caller passed are the question, so guest is never tried
/// first.** Someone pressed "Sign in as…" or the listing is using the stored
/// password: on a `map to guest = bad user` Samba a guest leg "succeeds" with the
/// guest's list, and that list would come back instead of the account's.
#[test]
fn credentials_always_skip_the_guest_leg() {
    assert_eq!(GuestAttempt::Try.given_credentials(true), GuestAttempt::Skip);
    assert_eq!(GuestAttempt::Skip.given_credentials(true), GuestAttempt::Skip);
    assert_eq!(
        GuestAttempt::Try.given_credentials(false),
        GuestAttempt::Try,
        "no credentials: guest first, as ever"
    );
    assert_eq!(GuestAttempt::Skip.given_credentials(false), GuestAttempt::Skip);
}

/// An account's own listing in the cache still answers: it is exactly what the
/// person asked for, and re-dialing it on every open would be wasted round-trips.
#[tokio::test]
async fn an_account_listing_in_the_cache_still_answers_a_host_that_wants_one() {
    cache_shares("wants-account-creds-cached", &listing(AuthMode::CredsRequired), 60_000);

    let answer = list_shares(
        "wants-account-creds-cached",
        "host.invalid",
        None,
        445,
        None,
        GuestAttempt::Skip,
        Some(2_000),
        Some(0),
        &RecordedEvents::default(),
    )
    .await
    .expect("the cached account listing");

    assert!(answer.from_cache);
    assert_eq!(answer.auth_mode, AuthMode::CredsRequired);
}

fn share(name: &str, comment: &str) -> cmdr_smb::ShareInfo {
    cmdr_smb::ShareInfo {
        name: name.to_string(),
        is_disk: true,
        comment: Some(comment.to_string()),
        is_hidden: false,
    }
}

/// ❗ **A share the server lists twice reaches the pane once** (cmdr-reports#81,
/// ERR-6JV77). A macOS file server answered an authenticated `NetShareEnum` with
/// one name twice, and the share list keys its rows on the name, so Svelte threw
/// `each_key_duplicate` and the whole window crashed on every open of that host.
/// The name is the share's identity, folded the way `smb_volume_id` folds it (NFC,
/// case-insensitive, as a tree connect reads it), so the first spelling wins and
/// the order stays the server's.
#[test]
fn a_share_the_server_lists_twice_reaches_the_pane_once() {
    let listed = ShareListResult {
        shares: vec![
            share("Projects", "first"),
            share("Public", ""),
            share("Projects", "second"),
            share("projects", "case differs"),
            share("Cafe\u{301}", "decomposed"),
            share("Caf\u{e9}", "composed"),
        ],
        auth_mode: AuthMode::CredsRequired,
        from_cache: false,
    };

    let answer = with_unique_share_names(listed);

    let names: Vec<(&str, Option<&str>)> = answer
        .shares
        .iter()
        .map(|s| (s.name.as_str(), s.comment.as_deref()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("Projects", Some("first")),
            ("Public", Some("")),
            ("Cafe\u{301}", Some("decomposed")),
        ]
    );
    assert_eq!(answer.auth_mode, AuthMode::CredsRequired);
}

// ── Always require SMB encryption ──────────────────────────────────

/// Requires encryption for one test and lifts it when the test ends. Nextest runs
/// each test in its own process, so no other test sees it.
struct EncryptionRequired;

impl EncryptionRequired {
    fn on() -> Self {
        cmdr_smb::SmbEncryption::set_required(true);
        Self
    }
}

impl Drop for EncryptionRequired {
    fn drop(&mut self) {
        cmdr_smb::SmbEncryption::set_required(false);
    }
}

/// ❗ The CLIs (`smbutil`, `smbclient`) know nothing about the requirement, so no
/// listing may fall back to them while it's on.
#[test]
fn no_cli_fallback_while_encryption_is_required() {
    assert!(cli_fallback_allowed(), "off by default");
    let _on = EncryptionRequired::on();
    assert!(!cli_fallback_allowed());
}

/// A guest session can't be encrypted but an account's can, so the guest leg's
/// encryption refusal asks for an account, the way an auth refusal does.
#[test]
fn a_guest_refused_for_encryption_asks_for_an_account() {
    assert!(guest_refusal_wants_an_account(&smb2::Error::EncryptionRequired));
    assert!(!guest_refusal_wants_an_account(&smb2::Error::EncryptionUnavailable {
        share: None
    }));
    assert!(!guest_refusal_wants_an_account(&smb2::Error::Timeout));
}

fn fixture_port(env: &str, default: u16) -> u16 {
    std::env::var(env).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// End to end under the requirement: a guest-friendly server's guest listing turns
/// into "sign in" (no plaintext guest list, no CLI fallback), and the account's
/// listing comes back over an encrypted session.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_required_encryption_sends_a_guest_listing_to_sign_in() {
    let _on = EncryptionRequired::on();
    let guest_port = fixture_port("SMB_CONSUMER_GUEST_PORT", 10480);
    let auth_port = fixture_port("SMB_CONSUMER_AUTH_PORT", 10481);

    let guest = list_shares(
        "smb-integration-encryption-guest",
        "127.0.0.1",
        None,
        guest_port,
        None,
        GuestAttempt::Try,
        None,
        Some(0),
        &RecordedEvents::default(),
    )
    .await;
    assert!(
        matches!(guest, Err(ShareListError::AuthRequired { .. })),
        "got {guest:?}"
    );

    let account = list_shares(
        "smb-integration-encryption-account",
        "127.0.0.1",
        None,
        auth_port,
        Some(("testuser", "testpass")),
        GuestAttempt::Try,
        None,
        Some(0),
        &RecordedEvents::default(),
    )
    .await
    .expect("an account's listing encrypts");
    assert!(!account.shares.is_empty());
}

/// A share listing whose reply was refused for its signature is told to the app under the
/// host, like a share's own refusal is under its volume (#1000).
#[test]
fn a_refused_signature_on_a_listing_is_told_as_a_tampering_signal() {
    let events = RecordedEvents::default();
    let refused: Result<ShareListResult, ShareListError> = Err(ShareListError::SignatureInvalid {
        message: "the reply's signature didn't match".to_string(),
    });
    tell_security_refusal("testnas", &refused, &events);
    assert_eq!(
        events.heard(),
        [Heard::ListingRefused(
            "testnas".into(),
            SecurityRefusal::ReplySignatureInvalid
        )]
    );
}

/// A share listing the server didn't confirm the negotiation for is told to the app under
/// the host, like a share's own refusal is under its volume (#931). Any other listing outcome
/// tells nothing.
#[test]
fn an_unconfirmed_negotiation_on_a_listing_is_told_as_a_tampering_signal() {
    let events = RecordedEvents::default();
    let unconfirmed: Result<ShareListResult, ShareListError> = Err(ShareListError::NegotiationInvalid {
        message: "the server answered a different dialect".to_string(),
    });
    tell_security_refusal("testnas", &unconfirmed, &events);
    tell_security_refusal(
        "testnas",
        &Err(ShareListError::Timeout {
            message: "slow".to_string(),
        }),
        &events,
    );
    tell_security_refusal("testnas", &Ok(listing(AuthMode::GuestAllowed)), &events);
    assert_eq!(
        events.heard(),
        [Heard::ListingRefused(
            "testnas".into(),
            SecurityRefusal::NegotiationInvalid
        )]
    );
}

/// ❗ **A listing that names no budget runs on the person's Settings** (#1514): `network.timeout`
/// bounds the dial and `network.shareCacheDuration` sets how long the answer is cached. The pane's
/// own listing (`share_list_sign_in::list_for_pane`) passes neither, so without this it ran on the
/// 15 s / 30 s defaults whatever the person chose. A caller's explicit budget still wins.
#[test]
fn a_changed_network_setting_changes_the_listing_budget() {
    use crate::network::smb_cache::{
        list_shares_timeout_ms, set_list_shares_timeout_ms, set_share_cache_ttl_ms, share_cache_ttl_ms,
    };
    let (previous_timeout, previous_ttl) = (list_shares_timeout_ms(), share_cache_ttl_ms());

    set_list_shares_timeout_ms(45_000);
    set_share_cache_ttl_ms(300_000);
    assert_eq!(
        listing_budget(None, None),
        ListingBudget {
            timeout: Duration::from_millis(45_000),
            cache_ttl_ms: 300_000,
        }
    );
    assert_eq!(
        listing_budget(Some(2_000), Some(0)),
        ListingBudget {
            timeout: Duration::from_millis(2_000),
            cache_ttl_ms: 0,
        },
        "an explicit budget wins over the settings"
    );

    set_list_shares_timeout_ms(previous_timeout);
    set_share_cache_ttl_ms(previous_ttl);
}
