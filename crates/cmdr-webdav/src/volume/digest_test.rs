//! Which sign-in a volume picks, and what a Digest one does when its nonce runs
//! out, against [`AuthGate`] (`DETAILS.md` § "Digest"). The hashes themselves:
//! `src/digest_test.rs`. A real Digest server: `integration_test.rs`.

use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::credentials::InMemoryCredentials;
use cmdr_fs::volume::{
    ConnectionState, StreamLength, TransportFault, Volume, VolumeError, VolumeReadStream, WriteMode,
};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::auth_gate::{AuthGate, Offers, Seen};
use super::fake_uploads::LengthlessPuts;
use super::testing::{FIXTURE_PASSWORD, FIXTURE_USER, at};
use super::{WebdavVolume, connect_webdav_volume};
use crate::digest::NONCE_TRUST;
use crate::errors::{Attempted, WebdavConnectError};
use crate::params::WebdavConnectionParams;

pub(super) async fn dial(gate: &AuthGate) -> Result<WebdavVolume, WebdavConnectError> {
    dial_as_typed(&format!("http://127.0.0.1:{}/dav/", gate.port)).await
}

async fn dial_as_typed(address: &str) -> Result<WebdavVolume, WebdavConnectError> {
    let base = Url::parse(address).expect("a valid URL");
    let params = WebdavConnectionParams::new(base, FIXTURE_USER, "/");
    let credentials = InMemoryCredentials::new().with_entry(
        &params.credential_service(),
        Some(FIXTURE_USER),
        FIXTURE_USER,
        FIXTURE_PASSWORD,
    );
    let host = VolumeHost::builder()
        .runtime(tokio::runtime::Handle::current())
        .credentials(Arc::new(credentials))
        .build();
    connect_webdav_volume(
        "gate",
        &cmdr_fs::testing::test_volume_id("webdav-gate"),
        params,
        host,
        CancellationToken::new(),
    )
    .await
}

/// A connected volume, and only what the gate sees from here on.
pub(super) async fn connected(gate: &AuthGate) -> WebdavVolume {
    let volume = dial(gate).await.expect("the gate lets the right password in");
    gate.take_seen();
    volume
}

pub(super) fn refusal(dialed: Result<WebdavVolume, WebdavConnectError>) -> WebdavConnectError {
    match dialed {
        Ok(_) => panic!("connected, where a refusal was owed"),
        Err(refusal) => refusal,
    }
}

/// Methods and the gate's own refusals, which is what most cells are about.
pub(super) fn outline(seen: &[Seen]) -> Vec<(&str, Option<u16>)> {
    seen.iter().map(|one| (one.method.as_str(), one.refused)).collect()
}

struct Pieces {
    left: usize,
    read: u64,
    /// Whether it says how much it holds.
    length_known: bool,
    /// Never ends after its last piece, where a cell has to be answered first.
    hangs: bool,
}

impl VolumeReadStream for Pieces {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.left == 0 && self.hangs {
                std::future::pending::<()>().await;
            }
            self.left = self.left.checked_sub(1)?;
            self.read += 1000;
            Some(Ok(vec![b'x'; 1000]))
        })
    }
    fn total_size(&self) -> StreamLength {
        if self.length_known {
            StreamLength::Known(self.read + 1000 * self.left as u64)
        } else {
            StreamLength::Unknown
        }
    }
    fn bytes_read(&self) -> u64 {
        self.read
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

/// A `PUT` whose body is in memory, and which asks nothing first, so it's the request
/// that meets whatever the server does next.
pub(super) async fn put_in_memory(volume: &WebdavVolume, rel: &str, body: &'static [u8]) -> Result<(), VolumeError> {
    let remote = volume.to_remote_path(&at(volume, rel))?;
    let client = volume.clone_client().await?;
    let request = client
        .request(reqwest::Method::PUT, client.url_for(&remote, false))
        .body(body);
    volume
        .send(&client, request, &remote, Attempted::Reaching)
        .await
        .map(|_| ())
}

/// A streamed upload of 5,000 bytes.
pub(super) async fn upload(volume: &WebdavVolume, rel: &str) -> Result<u64, VolumeError> {
    stream(volume, rel, StreamLength::Known(5000), false).await
}

/// The same, from a source that doesn't know its length.
async fn upload_lengthless(volume: &WebdavVolume, rel: &str) -> Result<u64, VolumeError> {
    stream(volume, rel, StreamLength::Unknown, false).await
}

pub(super) async fn stream(
    volume: &WebdavVolume,
    rel: &str,
    length: StreamLength,
    hangs: bool,
) -> Result<u64, VolumeError> {
    // The source is tiny, and the cells are about one that isn't.
    volume.set_upload_read_ahead(0);
    let source = Pieces {
        left: 5,
        read: 0,
        length_known: length != StreamLength::Unknown,
        hangs,
    };
    volume
        .write_from_stream(
            &at(volume, rel),
            WriteMode::CreateOrReplace,
            length,
            Box::new(source),
            &|_| ControlFlow::Continue(()),
        )
        .await
        .map(|written| written.bytes)
}

/// The nonce hasn't been used for longer than a streamed upload trusts one.
pub(super) async fn let_the_nonce_sit(volume: &WebdavVolume) {
    volume
        .clone_client()
        .await
        .expect("a live client")
        .age_nonce(NONCE_TRUST);
}

// ── Which sign-in ────────────────────────────────────────────────────

/// ❗ THE cell for the password: whatever a Digest server is sent, over a whole
/// session's worth of requests, no `Basic` header is among it. Nor is there one
/// where Basic is offered beside a Digest that works.
#[tokio::test]
async fn a_digest_server_never_sees_the_password() {
    for offers in [Offers::Digest, Offers::DigestAndBasic] {
        assert_never_sees_the_password(offers).await;
    }
}

async fn assert_never_sees_the_password(offers: Offers) {
    let gate = AuthGate::start(offers).await;
    let volume = dial(&gate).await.expect("Digest signs in");

    volume.list_directory(volume.root(), None).await.expect("a listing");
    volume
        .create_file(&at(&volume, "tree/a & b.txt"), b"x")
        .await
        .expect("a PUT");
    upload(&volume, "tree/big.bin").await.expect("a streamed PUT");
    volume
        .rename(&at(&volume, "tree/a & b.txt"), &at(&volume, "tree/c.txt"), false)
        .await
        .expect("a MOVE");
    volume.delete(&at(&volume, "tree/c.txt")).await.expect("a DELETE");
    volume
        .open_read_stream_at_offset(&at(&volume, "nolength.txt"), 3)
        .await
        .expect("a ranged GET");
    volume.attempt_reconnect().await.expect("a live volume");
    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("a fresh dial");
    assert!(volume.clone_client().await.expect("a live client").ping().await);

    let seen = gate.take_seen();
    assert_eq!(seen[0].authorization, None, "it asks before it says who it is");
    assert_eq!(outline(&seen)[..2], [("PROPFIND", Some(401)), ("PROPFIND", None)]);
    for one in &seen {
        assert!(!one.is_basic(), "the password went out in the clear: {one:?}");
        assert!(
            one.is_signed() || one.method == "OPTIONS" || one.refused == Some(401),
            "nothing goes unsigned but the first question and the silence watch's: {one:?}"
        );
    }
    let methods: Vec<&str> = seen.iter().map(|one| one.method.as_str()).collect();
    for method in ["PROPFIND", "PUT", "MOVE", "DELETE", "GET", "OPTIONS"] {
        assert!(
            methods.contains(&method),
            "{method} was never sent, so this proves nothing about it"
        );
    }
    assert!(seen.iter().all(|one| one.refused != Some(400)), "{seen:?}");
}

/// A Basic server gets what it always got, after one question over plain
/// `http`.
#[tokio::test]
async fn a_basic_server_is_asked_once_and_then_served_as_ever() {
    for offers in [Offers::Basic, Offers::Unnamed] {
        let gate = AuthGate::start(offers).await;
        let volume = dial(&gate).await.expect("Basic signs in");
        volume.list_directory(volume.root(), None).await.expect("a listing");
        volume.clone_client().await.expect("a live client").ping().await;

        let seen = gate.take_seen();
        assert_eq!(
            outline(&seen),
            [
                ("PROPFIND", Some(401)),
                ("PROPFIND", None),
                ("PROPFIND", None),
                ("OPTIONS", None)
            ],
            "{offers:?}"
        );
        assert_eq!(seen[0].authorization, None, "{offers:?}");
        assert!(seen[1..].iter().all(Seen::is_basic), "{offers:?}: {seen:?}");
    }
}

/// ❗ A server that says "Digest" is never sent the password, a Digest Cmdr
/// can't answer included, whatever else it names.
#[tokio::test]
async fn a_digest_cmdr_cannot_answer_is_refused_without_the_password() {
    for header in [
        "NTLM, Digest realm=\"gate\", nonce=\"n\", qop=\"auth-int\"",
        "Digest realm=\"gate\", nonce=\"n\", qop=\"auth-int\"",
        "Digest realm=\"x, Basic y\", nonce=\"n\", algorithm=SHA-512-256, qop=\"auth\"",
    ] {
        let gate = AuthGate::start(Offers::Only(header)).await;
        let refused = refusal(dial(&gate).await);
        assert!(
            matches!(refused, WebdavConnectError::AuthMethodUnsupported),
            "{header}: got {refused:?}"
        );
        let seen = gate.take_seen();
        assert_eq!(outline(&seen), [("PROPFIND", Some(401))], "{header}");
        assert_eq!(seen[0].authorization, None, "{header}");
    }
}

/// A server that names some other scheme may take Basic all the same, so it's
/// tried, and only its refusal says Cmdr can't sign in here.
#[tokio::test]
async fn a_scheme_cmdr_does_not_speak_still_gets_basic_tried() {
    for header in ["Bearer", "NTLM", "Negotiate"] {
        let gate = AuthGate::start(Offers::BasicUnsaid(header)).await;
        dial(&gate).await.expect("Basic signs in, unsaid");
        assert!(gate.take_seen()[1].is_basic(), "{header}");

        let gate = AuthGate::start(Offers::Only(header)).await;
        let refused = refusal(dial(&gate).await);
        assert!(
            matches!(refused, WebdavConnectError::AuthMethodUnsupported),
            "{header}: got {refused:?}"
        );
        assert_eq!(
            outline(&gate.take_seen()),
            [("PROPFIND", Some(401)), ("PROPFIND", Some(401))],
            "{header}"
        );
    }
}

/// The turn every `https` server takes, where Basic goes out without asking: a
/// refused one that names Digest is answered with Digest.
#[tokio::test]
async fn a_refused_basic_that_names_digest_signs_in_with_digest() {
    let gate = AuthGate::start(Offers::DigestOnceRefused).await;

    dial(&gate).await.expect("Digest signs in");

    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [("PROPFIND", Some(401)), ("PROPFIND", Some(401)), ("PROPFIND", None)]
    );
    assert!(seen[1].is_basic() && seen[2].is_signed(), "{seen:?}");
}

/// ❗ `http://user:password@nas/` as typed: reqwest turns credentials in a URL
/// into a Basic header on its own.
#[tokio::test]
async fn credentials_typed_into_the_address_never_go_out() {
    let gate = AuthGate::start(Offers::Digest).await;
    let typed = format!("http://{FIXTURE_USER}:{FIXTURE_PASSWORD}@127.0.0.1:{}/dav/", gate.port);

    let volume = dial_as_typed(&typed).await.expect("Digest signs in");
    volume.list_directory(volume.root(), None).await.expect("a listing");
    assert!(volume.clone_client().await.expect("a live client").ping().await);

    let seen = gate.take_seen();
    assert_eq!(seen[0].authorization, None, "{seen:?}");
    assert!(!seen.iter().any(Seen::is_basic), "{seen:?}");
}

/// A session the server opened for the unsigned question belongs to nobody, so
/// it isn't brought along by the signed requests.
#[tokio::test]
async fn the_unsigned_question_leaves_no_cookie_behind() {
    for guests_may_look in [false, true] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().guests_may_look = guests_may_look;
        let volume = dial(&gate).await.expect("Digest signs in");
        volume.list_directory(volume.root(), None).await.expect("a listing");
        let seen = gate.take_seen();
        assert!(seen.iter().any(|one| one.refused == Some(401)), "{seen:?}");
        assert!(seen.iter().all(|one| one.cookie.is_none()), "{seen:?}");
    }
}

// ── A server guests may look at ──────────────────────────────────────

/// ❗ A server open to guests answers the unsigned look, so it's asked with a
/// write too, one that can't change anything: without it Basic would carry the
/// password to a server that only takes Digest.
#[tokio::test]
async fn a_digest_server_open_to_guests_never_sees_the_password() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().guests_may_look = true;

    let volume = dial(&gate).await.expect("Digest signs in");
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [("PROPFIND", None), ("MKCOL", Some(401)), ("PROPFIND", None)]
    );
    assert_eq!(
        (seen[0].authorization.as_deref(), seen[1].authorization.as_deref()),
        (None, None)
    );
    assert_eq!(seen[1].target, "/dav/");
    assert!(
        seen[1].condition.is_some(),
        "a condition nothing meets, so a root deleted a moment ago isn't made anew"
    );

    volume
        .create_file(&at(&volume, "tree/a.txt"), b"x")
        .await
        .expect("a PUT");
    upload(&volume, "tree/big.bin").await.expect("a streamed PUT");
    volume.delete(&at(&volume, "tree/a.txt")).await.expect("a DELETE");
    volume.attempt_reconnect().await.expect("a live volume");
    let seen = gate.take_seen();
    assert!(
        seen.iter().all(|one| one.is_signed() && one.refused.is_none()),
        "{seen:?}"
    );
}

/// A Basic server open to guests, and one with no sign-in at all, work as ever.
#[tokio::test]
async fn a_basic_server_open_to_guests_is_served_as_ever() {
    let gate = AuthGate::start(Offers::Basic).await;
    gate.rules().guests_may_look = true;
    let volume = dial(&gate).await.expect("it connects");
    upload(&volume, "tree/big.bin").await.expect("a streamed PUT");
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen)[..3],
        [("PROPFIND", None), ("MKCOL", Some(401)), ("PROPFIND", None)]
    );
    assert!(seen[2..].iter().all(Seen::is_basic), "{seen:?}");
}

/// ❗ A listing such a server answers says nothing about the nonce, since it
/// never read the sign-in: an upload after a long look around still renews it
/// first, with a request the server does judge.
#[tokio::test]
async fn a_look_a_guest_may_have_does_not_vouch_for_the_nonce() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().guests_may_look = true;
        gate.rules().says_stale = says_stale;
        let volume = connected(&gate).await;
        gate.rules().expire();
        let_the_nonce_sit(&volume).await;
        volume.list_directory(volume.root(), None).await.expect("a listing");

        upload(&volume, "tree/big.bin")
            .await
            .expect("an upload past the expiry");
        assert_eq!(
            outline(&gate.take_seen()),
            [("PROPFIND", None), ("MKCOL", Some(401)), ("MKCOL", None), ("PUT", None)],
            "says_stale={says_stale}"
        );

        // And one that runs out right as the upload arrives.
        gate.rules().expires_at = Some("PUT");
        let cut = upload(&volume, "tree/later.bin").await;
        assert_eq!(
            cut.as_ref().err().and_then(VolumeError::transport_fault),
            Some(TransportFault::Timeout),
            "says_stale={says_stale}: got {cut:?}"
        );
        upload(&volume, "tree/later.bin").await.expect("the engine's next try");
    }
}

/// ❗ The renewal asks the upload's own folder: an account that may write to one
/// folder may well be refused at the root.
#[tokio::test]
async fn an_upload_past_the_expiry_asks_its_own_folder_and_not_the_root() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.dav.put_node("team", true);
        {
            let mut rules = gate.rules();
            rules.guests_may_look = true;
            rules.says_stale = says_stale;
            rules.closed = Some("/dav/");
            rules.open = Some("/dav/tree/team/");
        }
        let volume = connected(&gate).await;
        gate.rules().expire();
        let_the_nonce_sit(&volume).await;

        upload(&volume, "tree/team/big.bin")
            .await
            .expect("an upload into the folder this account may write to");

        let seen = gate.take_seen();
        assert_eq!(
            outline(&seen),
            [("MKCOL", Some(401)), ("MKCOL", None), ("PUT", None)],
            "says_stale={says_stale}"
        );
        assert!(
            seen.iter().all(|one| one.target.starts_with("/dav/tree/team/")),
            "{seen:?}"
        );
    }
}

/// The connect can't tell a wrong password on such a server, and the first
/// write, which does, signs nothing twice (the DELETE is the cleanup every
/// refused upload gets).
#[tokio::test]
async fn a_wrong_password_on_a_server_open_to_guests_signs_nothing_twice() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().guests_may_look = true;
    gate.rules().password = "another".to_string();
    let volume = connected(&gate).await;
    volume.list_directory(volume.root(), None).await.expect("a listing");
    gate.take_seen();

    let refused = upload(&volume, "tree/big.bin").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    assert_eq!(outline(&gate.take_seen()), [("PUT", Some(401)), ("DELETE", Some(401))]);
}

// ── A wrong password ─────────────────────────────────────────────────

/// ❗ One signed attempt, ❌ never a second: a NAS that locks an account counts
/// each one.
#[tokio::test]
async fn a_wrong_password_is_one_attempt() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().password = "another".to_string();

    let refused = refusal(dial(&gate).await);

    assert!(
        matches!(refused, WebdavConnectError::AuthenticationRejected),
        "got {refused:?}"
    );
    let seen = gate.take_seen();
    assert_eq!(outline(&seen), [("PROPFIND", Some(401)), ("PROPFIND", Some(401))]);
    assert_eq!(seen.iter().filter(|one| one.is_signed()).count(), 1);
}

/// The unattended reconnect keeps its one try, and then waits for a person.
#[tokio::test]
async fn an_unattended_reconnect_spends_one_attempt_on_a_changed_password() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    volume.simulate_session_loss().await;

    let first = volume.attempt_reconnect().await;
    let second = volume.attempt_reconnect().await;

    assert!(first.is_err() && second.is_err(), "got {first:?} and {second:?}");
    assert_eq!(volume.connection_state(), Some(ConnectionState::NeedsSignIn));
    let signed = gate.take_seen().iter().filter(|one| one.is_signed()).count();
    assert_eq!(signed, 1, "a refused secret is never offered again unattended");
}

/// A password changed on the server mid-session: the first request can't tell
/// that from an expired nonce and signs once more, every later one is a single
/// attempt.
#[tokio::test]
async fn a_password_changed_mid_session_costs_one_extra_attempt_once() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    gate.rules().expire();

    for expected in [2, 1, 1] {
        let refused = volume.list_directory(volume.root(), None).await;
        assert!(
            matches!(refused, Err(VolumeError::PermissionDenied { .. })),
            "got {refused:?}"
        );
        assert_eq!(gate.take_seen().len(), expected);
    }
}

/// ❗ A server that broke may never have looked at the sign-in, so its 503 says
/// nothing for the nonce: the next refusal is final, ❌ not a second attempt.
#[tokio::test]
async fn a_server_that_broke_does_not_vouch_for_the_nonce() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    assert!(volume.list_directory(volume.root(), None).await.is_err());
    gate.rules().breaks_at = Some("PROPFIND");
    assert!(volume.list_directory(volume.root(), None).await.is_err());
    gate.take_seen();

    assert!(volume.list_directory(volume.root(), None).await.is_err());

    assert_eq!(outline(&gate.take_seen()), [("PROPFIND", Some(401))]);
}

// ── A nonce that runs out ────────────────────────────────────────────

#[tokio::test]
async fn an_expired_nonce_is_renewed_and_the_request_goes_again() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().says_stale = says_stale;
        let volume = connected(&gate).await;
        volume.list_directory(volume.root(), None).await.expect("a listing");

        gate.rules().expire();
        volume
            .list_directory(volume.root(), None)
            .await
            .expect("a listing past the expiry");
        gate.rules().expire();
        put_in_memory(&volume, "tree/note.txt", b"so it can go twice")
            .await
            .expect("a PUT past the expiry");
        volume
            .list_directory(volume.root(), None)
            .await
            .expect("a listing on the new nonce");

        let seen = gate.take_seen();
        assert_eq!(
            outline(&seen)[..6],
            [
                ("PROPFIND", None),
                ("PROPFIND", Some(401)),
                ("PROPFIND", None),
                ("PUT", Some(401)),
                ("PUT", None),
                ("PROPFIND", None),
            ],
            "says_stale={says_stale}"
        );
        assert!(seen[6..].iter().all(|one| one.refused.is_none()), "{seen:?}");
    }
}

/// `Authentication-Info` hands the next nonce over, so nothing is refused.
#[tokio::test]
async fn the_next_nonce_a_server_hands_out_is_the_one_used() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().hands_out_next = true;
    let volume = connected(&gate).await;

    for _ in 0..3 {
        volume.list_directory(volume.root(), None).await.expect("a listing");
    }
    upload(&volume, "tree/big.bin").await.expect("a streamed PUT");

    assert_eq!(
        outline(&gate.take_seen()),
        [
            ("PROPFIND", None),
            ("PROPFIND", None),
            ("PROPFIND", None),
            ("PUT", None)
        ]
    );
}

/// ❗ Many requests share one nonce, each with a count of its own (the gate
/// answers a repeated one 400), through an expiry in the middle.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_share_a_nonce_through_its_expiry() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().says_stale = says_stale;
        let volume = Arc::new(connected(&gate).await);

        for _ in 0..4 {
            let listings: Vec<_> = (0..12)
                .map(|_| {
                    let volume = Arc::clone(&volume);
                    tokio::spawn(async move { volume.list_directory(volume.root(), None).await.map(|_| ()) })
                })
                .collect();
            gate.rules().expire();
            for listing in listings {
                listing.await.expect("the listing ran").expect("and came back");
            }
        }
        assert!(gate.take_seen().iter().all(|one| one.refused != Some(400)));
    }
}

/// ❗ A refusal that might be the account's is answered with ONE more signature,
/// however often the requests around it vouch for the nonce meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_folder_is_asked_for_twice_at_most() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.put_node("closed", true);
    gate.rules().closed = Some("/dav/tree/closed");
    let volume = Arc::new(connected(&gate).await);
    let around: Vec<_> = (0..4)
        .map(|_| {
            let volume = Arc::clone(&volume);
            tokio::spawn(async move {
                loop {
                    volume
                        .list_directory(volume.root(), None)
                        .await
                        .expect("an open folder");
                }
            })
        })
        .collect();

    for _ in 0..40 {
        gate.take_seen();
        let refused = volume.list_directory(&at(volume.as_ref(), "tree/closed"), None).await;
        assert!(
            matches!(refused, Err(VolumeError::PermissionDenied { .. })),
            "got {refused:?}"
        );
        let asked = gate
            .take_seen()
            .iter()
            .filter(|one| one.target.contains("closed"))
            .count();
        assert!(asked <= 2, "signed for it once more than it may: {asked}");
    }
    for task in around {
        task.abort();
    }
}

/// A server whose nonces are good once turns parallel requests away several
/// times over, each time saying the password is fine.
#[tokio::test]
async fn a_request_goes_again_up_to_three_times_while_the_server_says_stale() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;

    gate.rules().stale_answers = 3;
    volume
        .list_directory(volume.root(), None)
        .await
        .expect("the fourth signature is taken");
    assert_eq!(gate.take_seen().len(), 4);
}

/// ❗ Still stale after that is a fault worth another try, for every operation,
/// ❌ never "no permission": the server said the account is fine.
#[tokio::test]
async fn a_nonce_that_never_holds_is_a_fault_and_not_a_refusal() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.put_node("a.txt", false);
    let volume = connected(&gate).await;
    let file = at(&volume, "tree/a.txt");
    gate.rules().stale_answers = usize::MAX;

    let faults = [
        ("list", volume.list_directory(volume.root(), None).await.err()),
        ("stat", volume.get_metadata(&file).await.err()),
        ("open", volume.open_read_stream(&file).await.err()),
        ("range", volume.read_range(&file, 0, 4).await.err()),
        (
            "create",
            volume.create_file(&at(&volume, "tree/b.txt"), b"x").await.err(),
        ),
        ("mkdir", volume.create_directory(&at(&volume, "tree/c")).await.err()),
        ("delete", volume.delete(&file).await.err()),
        (
            "rename",
            volume.rename(&file, &at(&volume, "tree/d.txt"), false).await.err(),
        ),
        (
            "dates",
            volume
                .set_dates_impl(&file, Some(std::time::SystemTime::now()), None)
                .await
                .err(),
        ),
        ("upload", upload(&volume, "tree/big.bin").await.err()),
    ];
    for (what, fault) in faults {
        assert_eq!(
            fault.as_ref().and_then(VolumeError::transport_fault),
            Some(TransportFault::Timeout),
            "{what}: got {fault:?}"
        );
    }
    assert_eq!(volume.connection_state(), Some(ConnectionState::Direct));
}

/// ❗ A faulty server may say `stale=true` to a wrong password. A connect is
/// alone on a nonce it was handed a moment ago, so it signs twice at most and
/// then takes it for the refusal it is: ❌ never a fault, which the unattended
/// reconnect would go on retrying, one failed sign-in after another.
#[tokio::test]
async fn a_connect_told_stale_twice_is_a_refused_password() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    gate.rules().stale_answers = usize::MAX;
    let signed = || gate.take_seen().iter().filter(|one| one.is_signed()).count();

    let refused = refusal(dial(&gate).await);
    assert!(
        matches!(refused, WebdavConnectError::AuthenticationRejected),
        "got {refused:?}"
    );
    assert_eq!(signed(), 2);

    volume.simulate_session_loss().await;
    for _ in 0..3 {
        assert!(volume.attempt_reconnect().await.is_err());
    }
    assert_eq!(volume.connection_state(), Some(ConnectionState::NeedsSignIn));
    assert_eq!(signed(), 2, "one unattended dial, and then a person is asked");
}

/// One stale answer at the connect is what it says, and the next is taken.
#[tokio::test]
async fn a_connect_told_stale_once_signs_in() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().stale_answers = 1;
    dial(&gate).await.expect("the second signature is taken");
}

// ── A streamed upload, which can't go twice ──────────────────────────

/// The bytes go out once: a nonce that sat unused is renewed with one small
/// question first, and one used a moment ago is trusted.
#[tokio::test]
async fn an_upload_renews_a_nonce_that_sat_before_it_streams() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;

    upload(&volume, "tree/fresh.bin")
        .await
        .expect("an upload on a fresh nonce");
    assert_eq!(outline(&gate.take_seen()), [("PUT", None)]);

    gate.rules().expire();
    let_the_nonce_sit(&volume).await;
    upload(&volume, "tree/later.bin")
        .await
        .expect("an upload past the expiry");
    assert_eq!(
        outline(&gate.take_seen()),
        [("PROPFIND", Some(401)), ("PROPFIND", None), ("PUT", None)]
    );
}

/// ❗ A nonce that ran out anyway, right as the upload arrived, is a fault the
/// engine runs the file again for, ❌ never "no permission", and nothing takes
/// the volume offline.
#[tokio::test]
async fn an_upload_refused_as_stale_is_worth_another_try() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().says_stale = says_stale;
        let volume = connected(&gate).await;
        gate.rules().expires_at = Some("PUT");

        let cut = upload(&volume, "tree/big.bin").await;

        assert_eq!(
            cut.as_ref().err().and_then(VolumeError::transport_fault),
            Some(TransportFault::Timeout),
            "says_stale={says_stale}: got {cut:?}"
        );
        assert_eq!(volume.connection_state(), Some(ConnectionState::Direct));
        assert_eq!(
            upload(&volume, "tree/big.bin").await.expect("the engine's next try"),
            5000
        );
    }
}

/// ❗ Apache refuses a folder this account may not write to exactly as a server
/// that never says `stale` refuses an expired nonce: a 401 with a new one. So
/// the FOLDER is asked about, ❌ not the root, or a big file would be streamed
/// three times over for a "timed out" that is really "no permission".
#[tokio::test]
async fn an_upload_into_a_closed_folder_is_final() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.put_node("closed", true);
    gate.rules().closed = Some("/dav/tree/closed/");
    let volume = connected(&gate).await;

    let refused = upload(&volume, "tree/closed/big.bin").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [("PUT", Some(401)), ("MKCOL", Some(401)), ("DELETE", Some(401))],
        "the DELETE is the cleanup every refused upload gets"
    );
    assert_eq!(seen[1].target, "/dav/tree/closed/");
}

/// A password changed since the last request is found out before the file is
/// streamed at a server that won't take it.
#[tokio::test]
async fn a_refused_renewal_ends_the_upload_before_its_first_byte() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    gate.rules().expire();
    let_the_nonce_sit(&volume).await;

    let refused = upload(&volume, "tree/big.bin").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    assert!(gate.take_seen().iter().all(|one| one.method != "PUT"));
}

/// An upload the ACCOUNT may not make stays "no permission": running it again
/// would stream the whole file for the same answer.
#[tokio::test]
async fn an_upload_refused_for_the_account_is_final() {
    let gate = AuthGate::start(Offers::Digest).await;
    let volume = connected(&gate).await;
    gate.rules().password = "another".to_string();
    gate.rules().expire();

    let refused = upload(&volume, "tree/big.bin").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
}

// ── An upload of unknown length (`unknown_length.rs`) ────────────────

/// ❗ It can't go twice either, and its refusal goes through a table of its own
/// (`refused_upload`): a nonce that ran out as it arrived is the same fault worth
/// another try, ❌ neither "no permission" nor a server short of a length. Whether
/// the refusal comes after the body or before the source has ended.
#[tokio::test]
async fn an_upload_of_unknown_length_refused_as_stale_is_worth_another_try() {
    for (says_stale, off_the_head) in [(true, false), (false, false), (true, true), (false, true)] {
        let what = format!("says_stale={says_stale}, off_the_head={off_the_head}");
        let gate = AuthGate::start(Offers::Digest).await;
        {
            let mut rules = gate.rules();
            rules.says_stale = says_stale;
            rules.refuses_off_the_head = off_the_head;
        }
        let volume = connected(&gate).await;
        gate.rules().expires_at = Some("PUT");

        let cut = stream(&volume, "tree/big.bin", StreamLength::Unknown, off_the_head).await;

        assert_eq!(
            cut.as_ref().err().and_then(VolumeError::transport_fault),
            Some(TransportFault::Timeout),
            "{what}: got {cut:?}"
        );
        assert_eq!(volume.connection_state(), Some(ConnectionState::Direct), "{what}");
        assert!(
            volume.supports_unknown_length_writes(),
            "{what}: a nonce says nothing about lengths"
        );
        assert_eq!(gate.dav.nodes(), Vec::<String>::new(), "{what}: nothing is left behind");
        gate.take_seen();

        let landed = upload_lengthless(&volume, "tree/big.bin").await;
        assert_eq!(landed.expect("the engine's next try"), 5000, "{what}");
        assert_eq!(
            outline(&gate.take_seen()),
            [("PUT", None), ("PROPFIND", None)],
            "{what}"
        );
        assert_eq!(gate.dav.stored("/dav/tree/big.bin"), Some(vec![b'x'; 5000]), "{what}");
    }
}

/// The nonce is renewed before the first byte here too, and one that runs out
/// while the bytes go up is renewed for the question about the stored length.
#[tokio::test]
async fn an_upload_of_unknown_length_outlives_the_nonce() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().says_stale = says_stale;
        let volume = connected(&gate).await;
        gate.rules().expire();
        let_the_nonce_sit(&volume).await;

        assert_eq!(upload_lengthless(&volume, "tree/a.bin").await.expect("it lands"), 5000);
        assert_eq!(
            outline(&gate.take_seen()),
            [
                ("PROPFIND", Some(401)),
                ("PROPFIND", None),
                ("PUT", None),
                ("PROPFIND", None)
            ],
            "says_stale={says_stale}"
        );

        gate.rules().expires_at = Some("PROPFIND");
        assert_eq!(upload_lengthless(&volume, "tree/b.bin").await.expect("it lands"), 5000);
        assert_eq!(
            outline(&gate.take_seen()),
            [("PUT", None), ("PROPFIND", Some(401)), ("PROPFIND", None)],
            "says_stale={says_stale}"
        );
        assert!(volume.supports_unknown_length_writes(), "says_stale={says_stale}");
    }
}

/// A folder this account may not write to stays "no permission", ❌ never the ask
/// for a length, which would have the whole file measured and sent for the same
/// answer.
#[tokio::test]
async fn an_upload_of_unknown_length_into_a_closed_folder_is_final() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.put_node("closed", true);
    gate.rules().closed = Some("/dav/tree/closed/");
    let volume = connected(&gate).await;

    let refused = upload_lengthless(&volume, "tree/closed/big.bin").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    assert_eq!(
        outline(&gate.take_seen()),
        [("PUT", Some(401)), ("MKCOL", Some(401)), ("DELETE", Some(401))]
    );
    assert!(volume.supports_unknown_length_writes());
}

/// ❗ The measured resend comes after a whole extra decode, which the nonce may
/// not outlive, so it's renewed before the file streams a second time.
#[tokio::test]
async fn a_measured_resend_renews_the_nonce_the_measuring_outlasted() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::Digest).await;
        gate.rules().says_stale = says_stale;
        gate.rules().wants_lengths = true;
        let volume = connected(&gate).await;

        let unmeasured = upload_lengthless(&volume, "tree/big.bin").await;
        assert!(
            matches!(unmeasured, Err(VolumeError::LengthRequired(_))),
            "got {unmeasured:?}"
        );
        assert!(!volume.supports_unknown_length_writes(), "a 411 settles it");
        assert_eq!(outline(&gate.take_seen()), [("PUT", Some(411)), ("DELETE", None)]);

        gate.rules().expire();
        let_the_nonce_sit(&volume).await;
        assert_eq!(
            upload(&volume, "tree/big.bin").await.expect("the measured resend"),
            5000
        );
        assert_eq!(
            outline(&gate.take_seen()),
            [("PROPFIND", Some(401)), ("PROPFIND", None), ("PUT", None)],
            "says_stale={says_stale}"
        );
        assert_eq!(gate.dav.stored("/dav/tree/big.bin"), Some(vec![b'x'; 5000]));
    }
}

/// A server that drops an upload without a length is asked whether it's still
/// there, unsigned. Its 401 to that is a yes, so the file goes again with its
/// length, ❌ not the wait for a server that's gone.
#[tokio::test]
async fn a_dropped_upload_of_unknown_length_is_sent_measured_over_digest_too() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.lengthless_puts(LengthlessPuts::Drops);
    let volume = connected(&gate).await;

    let dropped = upload_lengthless(&volume, "tree/big.bin").await;
    assert!(
        matches!(dropped, Err(VolumeError::LengthRequired(_))),
        "got {dropped:?}"
    );
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [("PUT", None), ("OPTIONS", Some(401)), ("DELETE", None)]
    );
    assert_eq!(seen[1].authorization, None);

    assert_eq!(
        upload(&volume, "tree/big.bin").await.expect("the measured resend"),
        5000
    );
}

// ── A folder that signs in elsewhere ─────────────────────────────────

/// ❗ A nested folder with a realm of its own that refuses this account leaves
/// ITS challenge behind. The next request anywhere else is then turned down for
/// the realm it was signed for, which says nothing about the account.
#[tokio::test]
async fn a_refused_folder_with_its_own_realm_costs_the_others_nothing() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.dav.put_node("vault", true);
    gate.rules().closed = Some("/dav/tree/vault");
    gate.rules().realm_of = Some(("/dav/tree/vault", "the vault"));
    let volume = connected(&gate).await;

    for _ in 0..2 {
        gate.take_seen();
        let refused = volume.list_directory(&at(&volume, "tree/vault"), None).await;
        assert!(
            matches!(refused, Err(VolumeError::PermissionDenied { .. })),
            "got {refused:?}"
        );
        assert_eq!(gate.take_seen().len(), 2, "signed for its own realm once");
        volume
            .list_directory(volume.root(), None)
            .await
            .expect("an open folder, right after a closed one");
    }

    let refused = volume.list_directory(&at(&volume, "tree/vault"), None).await;
    assert!(refused.is_err(), "got {refused:?}");
    let cut = upload(&volume, "tree/big.bin").await;
    assert_eq!(
        cut.as_ref().err().and_then(VolumeError::transport_fault),
        Some(TransportFault::Timeout),
        "a body can't go twice, so the engine sends it again: got {cut:?}"
    );
    upload(&volume, "tree/big.bin").await.expect("the engine's next try");
}

/// The retry with a trailing slash asks for another target, so it's signed for
/// that one (the gate answers 400 to a `uri` that isn't the request's).
#[tokio::test]
async fn the_retry_with_a_slash_signs_its_own_target() {
    let gate = AuthGate::start(Offers::Digest).await;
    gate.rules().redirects_slashless = true;
    gate.dav.put_node("a folder", true);
    let volume = connected(&gate).await;

    let folder = volume
        .get_metadata(&at(&volume, "tree/a folder"))
        .await
        .expect("a redirected stat");

    assert!(folder.is_directory);
    let seen = gate.take_seen();
    assert_eq!(outline(&seen), [("PROPFIND", Some(301)), ("PROPFIND", None)]);
    assert_eq!(seen[1].target, "/dav/tree/a%20folder/");
}
