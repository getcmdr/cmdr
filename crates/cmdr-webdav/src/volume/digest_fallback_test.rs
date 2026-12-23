//! A plain `http` server that offers both sign-ins: Digest goes first, so the
//! password stays off the wire, and Basic takes over where Digest turns out not
//! to work. Against [`AuthGate`], which can get Digest wrong in each way a real
//! server might (`DETAILS.md` § "Digest"). Digest by itself: `digest_test.rs`.

use std::sync::Arc;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::certificates::InMemoryCertificates;
use cmdr_fs::volume::host::credentials::InMemoryCredentials;
use cmdr_fs::volume::secret_store::SignIn;
use cmdr_fs::volume::{ConnectionState, StreamLength, TransportFault, Volume, VolumeError};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::auth_gate::{AuthGate, Breaks, BrokenDigest, Offers, Seen};
use super::digest_test::{connected, dial, let_the_nonce_sit, outline, refusal, stream, upload};
use super::testing::{FIXTURE_PASSWORD, FIXTURE_USER, at};
use super::{WebdavVolume, connect_webdav_volume, tls_front};
use crate::errors::WebdavConnectError;
use crate::params::WebdavConnectionParams;

const EVERY_WAY: [Breaks; 4] = [
    Breaks::Refuses,
    Breaks::RefusesTheSameNonce,
    Breaks::BadRequest,
    Breaks::SaysStale,
];

/// Digest goes wrong as `how` says for every request, from now on.
fn breaks(gate: &AuthGate, how: Breaks) {
    breaks_on(gate, how, None, "");
}

fn breaks_on(gate: &AuthGate, how: Breaks, method: Option<&'static str>, within: &'static str) {
    gate.rules().broken = Some(BrokenDigest { how, method, within });
}

fn basics(seen: &[Seen]) -> usize {
    seen.iter().filter(|one| one.is_basic()).count()
}

fn signed(seen: &[Seen]) -> usize {
    seen.iter().filter(|one| one.is_signed()).count()
}

/// How often a file went out, ❌ not counting the empty `PUT` that only asks.
fn uploads(seen: &[Seen]) -> usize {
    seen.iter()
        .filter(|one| one.method == "PUT" && one.condition.is_none())
        .count()
}

fn is_a_timeout<T>(answer: &Result<T, VolumeError>) -> bool {
    answer.as_ref().err().and_then(VolumeError::transport_fault) == Some(TransportFault::Timeout)
}

/// Sends the 5,000-byte upload the way the transfer engine does: three tries at a
/// fault that's worth another, and measured once if the server wants a length.
/// Answers how it ended, and how many times it went.
async fn upload_as_the_engine_does(
    volume: &WebdavVolume,
    rel: &str,
    mut length: StreamLength,
) -> (Result<u64, VolumeError>, usize) {
    let (mut attempt, mut sent) = (1, 0);
    loop {
        let answer = stream(volume, rel, length, false).await;
        sent += 1;
        match &answer {
            Err(VolumeError::LengthRequired(_)) if length == StreamLength::Unknown => {
                length = StreamLength::Known(5000);
            }
            failed if is_a_timeout(failed) && attempt < 3 => attempt += 1,
            _ => return (answer, sent),
        }
    }
}

/// The client is on Basic for good: whatever goes out next carries it, and
/// nothing is signed.
async fn assert_stays_on_basic(gate: &AuthGate, volume: &WebdavVolume, what: &str) {
    // Digest working again changes nothing.
    gate.rules().broken = None;
    gate.take_seen();
    volume.list_directory(volume.root(), None).await.expect("a listing");
    upload(volume, "tree/after.bin").await.expect("a streamed PUT");
    assert!(volume.clone_client().await.expect("a live client").ping().await);
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [("PROPFIND", None), ("PUT", None), ("OPTIONS", None)],
        "{what}"
    );
    assert!(seen.iter().all(Seen::is_basic), "{what}: {seen:?}");
}

/// The client is still on Digest: the next request goes out signed, and gets
/// through.
async fn assert_still_on_digest(gate: &AuthGate, volume: &WebdavVolume, what: &str) {
    gate.rules().broken = None;
    gate.take_seen();
    volume.list_directory(volume.root(), None).await.expect("a listing");
    let seen = gate.take_seen();
    assert_eq!((signed(&seen) > 0, basics(&seen)), (true, 0), "{what}: {seen:?}");
}

// ── At connect ───────────────────────────────────────────────────────

/// Whatever is wrong with the server's Digest, it connects over Basic, as it did
/// before Cmdr tried Digest, after one signed attempt (two where it says `stale`).
#[tokio::test]
async fn a_digest_that_does_not_work_at_the_connect_leaves_basic() {
    for how in EVERY_WAY {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        breaks(&gate, how);

        let volume = dial(&gate).await.unwrap_or_else(|e| panic!("{how:?}: {e:?}"));

        let seen = gate.take_seen();
        let tries = if how == Breaks::SaysStale { 2 } else { 1 };
        assert_eq!((signed(&seen), basics(&seen)), (tries, 1), "{how:?}: {seen:?}");
        assert!(seen.last().is_some_and(Seen::is_basic), "{how:?}: {seen:?}");
        assert_stays_on_basic(&gate, &volume, &format!("{how:?}")).await;
    }
}

/// A 207 that isn't a listing is no proof that Digest works either.
#[tokio::test]
async fn a_signed_probe_answered_with_no_listing_leaves_basic() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.rules().garbles_signed_listings = true;

    let volume = dial(&gate).await.expect("Basic signs in");

    assert_stays_on_basic(&gate, &volume, "a garbled 207").await;
}

/// ❗ A connection that breaks on the signed probe ends the connect: it says
/// nothing about Digest, so it's no reason to send the password.
#[tokio::test]
async fn a_connection_lost_over_the_signed_probe_sends_no_password() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    breaks(&gate, Breaks::Drops);

    let refused = refusal(dial(&gate).await);

    assert!(matches!(refused, WebdavConnectError::Unreachable(_)), "got {refused:?}");
    assert_eq!(basics(&gate.take_seen()), 0);
}

#[tokio::test]
async fn a_wrong_password_is_one_attempt_per_sign_in() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.rules().password = "another".to_string();

    let refused = refusal(dial(&gate).await);

    assert!(
        matches!(refused, WebdavConnectError::AuthenticationRejected),
        "got {refused:?}"
    );
    let seen = gate.take_seen();
    assert_eq!(
        outline(&seen),
        [
            ("PROPFIND", Some(401)),
            ("PROPFIND", Some(401)),
            ("PROPFIND", Some(401))
        ]
    );
    assert!(seen[1].is_signed() && seen[2].is_basic(), "{seen:?}");
}

/// ❗ Where guests may list the root, a signed listing proves nothing, and a
/// server that ignores the sign-in could show less without a word. So Basic stays.
#[tokio::test]
async fn a_root_guests_may_list_keeps_basic() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.rules().guests_may_look = true;

    let volume = dial(&gate).await.expect("Basic signs in");

    assert_eq!(signed(&gate.take_seen()), 0);
    assert_stays_on_basic(&gate, &volume, "a root guests may list").await;
}

/// A Digest Cmdr can't answer leaves the Basic beside it, as ever.
#[tokio::test]
async fn basic_beside_a_digest_cmdr_cannot_answer_is_served_as_ever() {
    let header = "Digest realm=\"gate\", nonce=\"n\", qop=\"auth-int\", Basic realm=\"gate\"";
    let gate = AuthGate::start(Offers::BasicUnsaid(header)).await;

    let volume = dial(&gate).await.expect("Basic signs in");

    let seen = gate.take_seen();
    assert_eq!(outline(&seen), [("PROPFIND", Some(401)), ("PROPFIND", None)]);
    assert!(seen[1].is_basic());
    assert_stays_on_basic(&gate, &volume, "an unanswerable Digest").await;
}

/// ❗ Over `https` Basic goes out at once, unasked, whatever the server offers, and
/// a refused one that names both isn't tried over Digest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_keeps_basic_whatever_is_offered() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    let port = tls_front::start(gate.port);
    let base = Url::parse(&format!("https://127.0.0.1:{port}/dav/")).expect("a valid URL");
    let params = WebdavConnectionParams::new(base, FIXTURE_USER, "/");
    let certificates = Arc::new(InMemoryCertificates::new());
    let connect = async || {
        let credentials = InMemoryCredentials::new().with_entry(
            &params.credential_service(),
            Some(FIXTURE_USER),
            FIXTURE_USER,
            FIXTURE_PASSWORD,
        );
        let host = VolumeHost::builder()
            .runtime(tokio::runtime::Handle::current())
            .credentials(Arc::new(credentials))
            .certificates(Arc::clone(&certificates) as Arc<_>)
            .build();
        connect_webdav_volume(
            "gate",
            &cmdr_fs::testing::test_volume_id("webdav-gate"),
            params.clone(),
            host,
            CancellationToken::new(),
        )
        .await
    };
    let WebdavConnectError::CertificateNeedsApproval(prompt) = refusal(connect().await) else {
        panic!("a self-signed certificate asks first");
    };
    certificates.pin("127.0.0.1", port, &prompt.fingerprint);

    let volume = connect().await.expect("Basic signs in");
    volume.list_directory(volume.root(), None).await.expect("a listing");
    let seen = gate.take_seen();
    assert_eq!(outline(&seen), [("PROPFIND", None), ("PROPFIND", None)]);
    assert!(seen.iter().all(Seen::is_basic), "{seen:?}");

    gate.rules().password = "another".to_string();
    let refused = refusal(connect().await);
    assert!(
        matches!(refused, WebdavConnectError::AuthenticationRejected),
        "got {refused:?}"
    );
    let seen = gate.take_seen();
    assert_eq!(outline(&seen), [("PROPFIND", Some(401))]);
    assert!(seen[0].is_basic());
}

// ── After the connect ────────────────────────────────────────────────

/// Digest gets the root and then stops working: a listing and a buffered write
/// go again over Basic themselves, and the client stays there.
#[tokio::test]
async fn a_digest_that_breaks_later_hands_over_to_basic() {
    for how in EVERY_WAY {
        for writes in [false, true] {
            let what = format!("{how:?}, writes={writes}");
            let gate = AuthGate::start(Offers::DigestAndBasic).await;
            let volume = connected(&gate).await;
            breaks(&gate, how);

            if writes {
                volume
                    .create_file(&at(&volume, "tree/a.txt"), b"whole")
                    .await
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(gate.dav.stored("/dav/tree/a.txt"), Some(b"whole".to_vec()), "{what}");
            } else {
                volume
                    .list_directory(volume.root(), None)
                    .await
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            }

            let seen = gate.take_seen();
            let over_basic = seen.iter().skip_while(|one| !one.is_basic());
            assert!(
                over_basic.clone().all(|one| one.is_basic() && one.refused.is_none()) && over_basic.count() > 0,
                "{what}: it got through at once: {seen:?}"
            );
            assert_stays_on_basic(&gate, &volume, &what).await;
        }
    }
}

/// A streamed upload can't go again by itself, so the engine's next try carries it
/// over Basic: known length or not, on a nonce just used or one that sat.
#[tokio::test]
async fn an_upload_a_broken_digest_turns_down_lands_on_the_next_try() {
    for how in EVERY_WAY {
        for length in [StreamLength::Known(5000), StreamLength::Unknown] {
            for sat in [false, true] {
                let what = format!("{how:?}, {length:?}, sat={sat}");
                let gate = AuthGate::start(Offers::DigestAndBasic).await;
                let volume = connected(&gate).await;
                breaks(&gate, how);
                if sat {
                    let_the_nonce_sit(&volume).await;
                }

                let (landed, sent) = upload_as_the_engine_does(&volume, "tree/big.bin", length).await;

                assert_eq!(landed.unwrap_or_else(|e| panic!("{what}: {e:?}")), 5000, "{what}");
                // The check of a nonce that sat finds out before the file goes.
                assert!(sent <= if sat { 1 } else { 3 }, "{what}: tries: {sent}");
                assert_eq!(gate.dav.stored("/dav/tree/big.bin"), Some(vec![b'x'; 5000]), "{what}");
                assert_eq!(volume.connection_state(), Some(ConnectionState::Direct), "{what}");
                assert!(volume.supports_unknown_length_writes(), "{what}");
                assert_stays_on_basic(&gate, &volume, &what).await;
            }
        }
    }
}

/// ❗ A Digest that works for everything but a `PUT` is found out by the question about
/// the upload, itself one, or by the second `stale` in a row, so the upload lands within
/// the engine's three tries.
#[tokio::test]
async fn an_upload_lands_though_digest_fails_on_a_put_alone() {
    for how in EVERY_WAY {
        for length in [StreamLength::Known(5000), StreamLength::Unknown] {
            let what = format!("{how:?}, {length:?}");
            let gate = AuthGate::start(Offers::DigestAndBasic).await;
            let volume = connected(&gate).await;
            breaks_on(&gate, how, Some("PUT"), "");

            let (landed, _) = upload_as_the_engine_does(&volume, "tree/big.bin", length).await;

            assert_eq!(landed.unwrap_or_else(|e| panic!("{what}: {e:?}")), 5000, "{what}");
            assert_eq!(gate.dav.stored("/dav/tree/big.bin"), Some(vec![b'x'; 5000]), "{what}");
            assert_stays_on_basic(&gate, &volume, &what).await;
        }
    }
}

/// A server that judges the nonce once the body is in, by when a long upload has
/// outlived it, says yes to everything short. Two such refusals in a row send the
/// third try over Basic, as every one went before Cmdr tried Digest here.
#[tokio::test]
async fn an_upload_that_outlives_every_nonce_lands_on_the_third_try() {
    for length in [StreamLength::Known(5000), StreamLength::Unknown] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        let volume = connected(&gate).await;
        gate.rules().uploads_outlive_nonces = true;

        let (landed, sent) = upload_as_the_engine_does(&volume, "tree/big.bin", length).await;

        assert_eq!((landed.expect("lands over Basic"), sent), (5000, 3), "{length:?}");
        assert_eq!(
            gate.dav.stored("/dav/tree/big.bin"),
            Some(vec![b'x'; 5000]),
            "{length:?}"
        );
        assert_stays_on_basic(&gate, &volume, "a nonce no upload keeps").await;
    }
}

/// A folder that takes only Basic, inside a server that offers both.
#[tokio::test]
async fn a_folder_that_takes_only_basic_opens() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.dav.put_node("old", true);
    gate.rules().offers_in = Some(("/dav/tree/old", Offers::Basic));
    let volume = connected(&gate).await;

    volume
        .list_directory(&at(&volume, "tree/old"), None)
        .await
        .expect("a listing over Basic");

    let seen = gate.take_seen();
    assert_eq!((signed(&seen), basics(&seen)), (1, 1), "{seen:?}");
    assert_stays_on_basic(&gate, &volume, "a Basic folder").await;
}

/// ❗ A folder that offers only Digest never sees the password, though the root
/// offered both: a refusal that doesn't name Basic isn't answered with it.
#[tokio::test]
async fn a_folder_that_takes_only_digest_is_never_sent_the_password() {
    for how in [Breaks::Refuses, Breaks::RefusesTheSameNonce, Breaks::SaysStale] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        gate.dav.put_node("strict", true);
        gate.rules().offers_in = Some(("/dav/tree/strict", Offers::Digest));
        let volume = connected(&gate).await;
        breaks_on(&gate, how, None, "/dav/tree/strict");

        let listed = volume.list_directory(&at(&volume, "tree/strict"), None).await;
        let (sent, _) = upload_as_the_engine_does(&volume, "tree/strict/a.bin", StreamLength::Known(5000)).await;

        assert!(listed.is_err() && sent.is_err(), "{how:?}: {listed:?}, {sent:?}");
        let seen = gate.take_seen();
        assert_eq!(basics(&seen), 0, "{how:?}: {seen:?}");
        assert_still_on_digest(&gate, &volume, &format!("{how:?}")).await;
    }
}

/// ❗ A folder this account may not open is refused over Basic too, so the refusal
/// is the answer and the client stays on Digest. Each request into it costs one
/// failed Basic sign-in on top.
#[tokio::test]
async fn a_folder_closed_to_the_account_leaves_the_client_on_digest() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.dav.put_node("closed", true);
    gate.rules().closed = Some("/dav/tree/closed");
    let volume = connected(&gate).await;
    let closed = at(&volume, "tree/closed");
    let refused = |answer: Result<u64, VolumeError>| {
        assert!(
            matches!(answer, Err(VolumeError::PermissionDenied { .. })),
            "got {answer:?}"
        );
    };

    for _ in 0..2 {
        refused(volume.list_directory(&closed, None).await.map(|_| 0));
        assert_eq!(basics(&gate.take_seen()), 1, "a listing");
        assert_still_on_digest(&gate, &volume, "after a closed listing").await;

        for length in [StreamLength::Known(5000), StreamLength::Unknown] {
            refused(stream(&volume, "tree/closed/a.bin", length, false).await);
            let seen = gate.take_seen();
            assert_eq!(outline(&seen)[0], ("PUT", Some(401)), "{seen:?}");
            assert_eq!(uploads(&seen), 1, "the file goes up once: {seen:?}");
            // The question about the upload, and the clean-up's DELETE.
            assert_eq!(basics(&seen), 2, "{seen:?}");
            assert_still_on_digest(&gate, &volume, "after a closed upload").await;
        }
    }
}

/// ❗ A file this account may not write, in a folder it may: the refusal is about that
/// file, so it goes up once. ❌ Nor does it cost the next file its Digest: that one's
/// upload over Basic would get through, and prove nothing.
#[tokio::test]
async fn a_file_closed_to_the_account_leaves_the_next_upload_on_digest() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.rules().closed = Some("/dav/tree/closed.bin");
    let volume = connected(&gate).await;

    for _ in 0..3 {
        let refused = stream(&volume, "tree/closed.bin", StreamLength::Known(5000), false).await;
        assert!(
            matches!(refused, Err(VolumeError::PermissionDenied { .. })),
            "got {refused:?}"
        );
        assert_eq!(uploads(&gate.take_seen()), 1);
    }

    upload(&volume, "tree/open.bin").await.expect("another file");
    assert_eq!(basics(&gate.take_seen()), 0);
    assert_still_on_digest(&gate, &volume, "a file of its own closed").await;
}

/// ❗ An answer that never got as far as the sign-in is no proof that Basic works: a
/// proxy that has seen too many refusals says 429 to the next one, whatever it holds.
#[tokio::test]
async fn a_basic_turned_away_unjudged_leaves_the_client_on_digest() {
    for (code, reason) in [
        (408, "Request Timeout"),
        (429, "Too Many Requests"),
        (431, "Request Header Fields Too Large"),
    ] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        gate.dav.put_node("closed", true);
        gate.rules().closed = Some("/dav/tree/closed");
        gate.rules().refuses_basic_with = Some((code, reason));
        let volume = connected(&gate).await;

        let listed = volume.list_directory(&at(&volume, "tree/closed"), None).await;
        assert!(
            matches!(listed, Err(VolumeError::PermissionDenied { .. })),
            "{code}: {listed:?}"
        );
        let sent = stream(&volume, "tree/closed/a.bin", StreamLength::Known(5000), false).await;
        assert!(
            matches!(sent, Err(VolumeError::PermissionDenied { .. })),
            "{code}: {sent:?}"
        );
        assert_still_on_digest(&gate, &volume, reason).await;
    }
}

/// A server that says 400 to the upload itself says it over Basic too, so that's
/// the answer, ❌ not a reason to stay on Basic. ❗ Nor to send the file again: the
/// question that settles it carries none of it.
#[tokio::test]
async fn a_400_about_the_file_sends_it_once_and_leaves_the_client_on_digest() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.dav.refuse_known_lengths("400 Bad Request");
    let volume = connected(&gate).await;

    let (failed, sent) = upload_as_the_engine_does(&volume, "tree/a.bin", StreamLength::Known(5000)).await;

    assert!(matches!(failed, Err(VolumeError::IoError { .. })), "got {failed:?}");
    assert_eq!(sent, 1);
    let seen = gate.take_seen();
    assert_eq!((uploads(&seen), basics(&seen)), (1, 1), "{seen:?}");
    assert_still_on_digest(&gate, &volume, "a 400 about the file").await;
}

/// ❗ The 400 of a server that wants a length is about that: the upload is asked
/// for with one at once, and no password goes out.
#[tokio::test]
async fn a_400_to_an_upload_without_a_length_is_about_the_length() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    gate.dav
        .lengthless_puts(super::fake_uploads::LengthlessPuts::Refuses("400 Bad Request"));
    let volume = connected(&gate).await;

    let (landed, sent) = upload_as_the_engine_does(&volume, "tree/a.bin", StreamLength::Unknown).await;

    assert_eq!((landed.expect("lands with its length"), sent), (5000, 2));
    assert_eq!(basics(&gate.take_seen()), 0);
    assert_still_on_digest(&gate, &volume, "a 400 about the length").await;
}

/// ❗ A nonce that runs out is renewed as it is on a Digest-only server, and no
/// Basic goes out for it: not for a request that can go again, not for an upload,
/// and not for parallel uploads that all meet the same expiry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expired_nonce_is_renewed_without_the_password() {
    for says_stale in [true, false] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        gate.rules().says_stale = says_stale;
        let volume = Arc::new(connected(&gate).await);

        gate.rules().expire();
        volume.list_directory(volume.root(), None).await.expect("a listing");
        gate.rules().expire();
        volume
            .create_file(&at(volume.as_ref(), "tree/a.txt"), b"x")
            .await
            .expect("a PUT");
        gate.rules().expire();
        let_the_nonce_sit(&volume).await;
        upload(&volume, "tree/sat.bin").await.expect("a renewed upload");

        for round in 0..3 {
            gate.rules().expire();
            let uploads: Vec<_> = (0..4)
                .map(|n| {
                    let volume = Arc::clone(&volume);
                    tokio::spawn(async move {
                        let rel = format!("tree/{round}-{n}.bin");
                        upload_as_the_engine_does(&volume, &rel, StreamLength::Known(5000)).await
                    })
                })
                .collect();
            for upload in uploads {
                let (landed, sent) = upload.await.expect("the upload ran");
                assert_eq!(landed.expect("and landed"), 5000);
                assert!(sent <= 2, "on the second try: {sent}");
            }
        }

        let seen = gate.take_seen();
        assert_eq!(basics(&seen), 0, "says_stale={says_stale}: {seen:?}");
        assert!(seen.iter().all(|one| one.refused != Some(400)), "{seen:?}");
    }
}

/// ❗ Digest-only stays Digest-only whatever goes wrong: nothing here has a way
/// back to Basic, a server whose Digest says 400 included.
#[tokio::test]
async fn a_digest_only_server_never_sees_the_password_however_it_fails() {
    for how in EVERY_WAY {
        let gate = AuthGate::start(Offers::Digest).await;
        let volume = connected(&gate).await;
        breaks(&gate, how);

        assert!(volume.list_directory(volume.root(), None).await.is_err(), "{how:?}");
        for length in [StreamLength::Known(5000), StreamLength::Unknown] {
            for _ in 0..3 {
                assert!(stream(&volume, "tree/a.bin", length, false).await.is_err(), "{how:?}");
            }
        }
        assert!(dial(&gate).await.is_err(), "{how:?}");
        volume.simulate_session_loss().await;
        assert!(volume.attempt_reconnect().await.is_err(), "{how:?}");

        let seen = gate.take_seen();
        assert_eq!(basics(&seen), 0, "{how:?}: {seen:?}");
    }
}

// ── Reconnects ───────────────────────────────────────────────────────

fn typed(secret: &str) -> SignIn {
    SignIn {
        username: FIXTURE_USER.to_string(),
        secret: secret.to_string(),
        remember: false,
    }
}

/// A volume whose client is on Basic by now, or still on Digest.
async fn connected_on(gate: &AuthGate, basic: bool) -> WebdavVolume {
    let volume = connected(gate).await;
    if basic {
        breaks(gate, Breaks::Refuses);
        volume.list_directory(volume.root(), None).await.expect("over Basic");
        gate.rules().broken = None;
        gate.take_seen();
    }
    volume
}

/// ❗ An unattended reconnect makes ONE failed sign-in on a changed password, over
/// whichever the last client was on, and then waits for a person. Theirs tries
/// both again.
#[tokio::test]
async fn a_changed_password_costs_an_unattended_reconnect_one_sign_in() {
    for basic in [false, true] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        let volume = connected_on(&gate, basic).await;
        gate.rules().password = "another".to_string();
        volume.simulate_session_loss().await;

        for _ in 0..3 {
            assert!(volume.attempt_reconnect().await.is_err());
        }

        assert_eq!(volume.connection_state(), Some(ConnectionState::NeedsSignIn));
        let seen = gate.take_seen();
        assert_eq!(
            (signed(&seen), basics(&seen)),
            if basic { (0, 1) } else { (1, 0) },
            "last on Basic: {basic}: {seen:?}"
        );

        assert!(volume.reconnect_with_credentials(typed("a typo")).await.is_err());
        let seen = gate.take_seen();
        assert_eq!((signed(&seen), basics(&seen)), (1, 1), "a person gets both: {seen:?}");

        volume
            .reconnect_with_credentials(typed("another"))
            .await
            .expect("the right password");
        let seen = gate.take_seen();
        assert_eq!((signed(&seen), basics(&seen)), (1, 0), "Digest first again: {seen:?}");
    }
}

/// A reconnect with nothing wrong keeps the sign-in the last client was on, and
/// asks before it says who it is either way.
#[tokio::test]
async fn a_reconnect_keeps_the_sign_in_the_last_client_ended_on() {
    for basic in [false, true] {
        let gate = AuthGate::start(Offers::DigestAndBasic).await;
        let volume = connected_on(&gate, basic).await;

        for _ in 0..2 {
            volume.simulate_session_loss().await;
            volume.attempt_reconnect().await.expect("a fresh dial");
            let seen = gate.take_seen();
            assert_eq!(outline(&seen), [("PROPFIND", Some(401)), ("PROPFIND", None)]);
            assert_eq!(seen[0].authorization, None);
            assert_eq!(seen[1].is_basic(), basic, "{seen:?}");
        }
    }
}

/// ❗ A client that reconnected on Digest has its way back too, and a server that
/// takes only Digest by then is never sent the password a Basic client held.
#[tokio::test]
async fn a_reconnect_goes_by_what_the_server_offers_now() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    let volume = connected(&gate).await;
    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("a fresh dial");
    breaks(&gate, Breaks::Refuses);
    volume.list_directory(volume.root(), None).await.expect("over Basic");
    gate.rules().broken = None;
    gate.rules().offers = Offers::Digest;
    gate.take_seen();

    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("over Digest");

    assert_eq!(basics(&gate.take_seen()), 0);
}

/// A server whose Digest started answering 400 while the volume was away: the
/// first reconnect keeps to Digest, and the next one finds Basic. ❌ Not a volume
/// that stays down for good with nothing to ask a person.
#[tokio::test]
async fn a_digest_that_broke_while_away_heals_on_the_next_reconnect() {
    let gate = AuthGate::start(Offers::DigestAndBasic).await;
    let volume = connected(&gate).await;
    breaks(&gate, Breaks::BadRequest);
    volume.simulate_session_loss().await;

    assert!(volume.attempt_reconnect().await.is_err());
    let seen = gate.take_seen();
    assert_eq!((signed(&seen), basics(&seen)), (1, 0), "{seen:?}");
    assert_eq!(volume.connection_state(), Some(ConnectionState::Disconnected));

    volume.attempt_reconnect().await.expect("over Basic");
    assert_stays_on_basic(&gate, &volume, "a reconnect").await;
}
