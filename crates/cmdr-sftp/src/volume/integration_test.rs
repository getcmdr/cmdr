//! What only a real server can answer: the auth ladder, the trust decisions
//! against real host keys, the reading surface, and the two crate hazards.
//!
//! ❗ **Every `#[ignore]`d test in this crate is a Docker cell**, by
//! construction: the integration lane runs `--run-ignored only` over the whole
//! package, so anything ignored here runs in CI whatever it's called. A
//! measurement that must NOT gate CI needs its own env gate rather than an
//! `#[ignore]`.
//!
//! The servers, the ports, and what each one is for:
//! `apps/desktop/test/sftp-servers/README.md`.

use cmdr_fs::app_path;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::host_keys::{HostKeyVerdict, HostKeys, InMemoryHostKeys};
use cmdr_fs::volume::{SignInShape, SshAsk, Volume, VolumeError};
use tokio_util::sync::CancellationToken;

use super::testing::*;
use super::{HostKeyApproval, SftpConnectOutcome, SftpVolume, connect_sftp_volume};
use crate::auth::{SignInReason, SignInRefusal};
use crate::transport::HostKeyPromptKind;

const FIXTURE: &str = "sftp-servers/start.sh (sftp-fixture)";

// ── The four auth rungs ──────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_password_from_the_store_signs_in_and_lists() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let entries = volume.list_directory(&app_at(&volume, "."), None).await.expect(FIXTURE);
    assert!(
        entries.iter().any(|e| e.name == "hello.txt"),
        "the fixture's landmark file must be in the root listing, found {:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    assert!(entries.iter().any(|e| e.name == "photos" && e.is_directory));
    // `.` and `..` are protocol entries, never pane entries.
    assert!(!entries.iter().any(|e| e.name == "." || e.name == ".."));
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn an_unencrypted_key_file_signs_in_where_a_password_is_refused() {
    // `sftp-fixture-keyonly` sets `PasswordAuthentication no`, so the ladder has
    // to reach its key rung to get anywhere.
    let params = fixture_params("KEYONLY", 12481).with_key_file(fixture_key_path("keyonly"));
    let host = fixture_host(&params, None);
    let volume = connect_fixture(&host, params).await;

    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    assert_eq!(
        volume.auth_rung(),
        crate::auth::AuthRungUsed::KeyFile {
            passphrase_protected: false
        }
    );
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_passphrase_protected_key_unlocks_from_the_secret_store() {
    // ❗ And the rung it records is what says how a dropped session may rebuild
    // itself: out of the same store, one try, then a person.
    let params = fixture_params("PASSPHRASE", 12482).with_key_file(fixture_key_path("passphrase"));
    let host = fixture_host(&params, Some(FIXTURE_KEY_PASSPHRASE));
    let volume = connect_fixture(&host, params).await;

    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    let rung = volume.auth_rung();
    assert_eq!(
        rung,
        crate::auth::AuthRungUsed::KeyFile {
            passphrase_protected: true
        }
    );
    assert_eq!(
        crate::auth::reconnect_policy(rung),
        crate::auth::ReconnectPolicy::RetryOnceFromStore
    );
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_single_prompt_keyboard_interactive_server_signs_in() {
    // `PasswordAuthentication no` + `KbdInteractiveAuthentication yes` is what a
    // hardened server without 2FA looks like, and PAM asks exactly one hidden
    // question. Anything longer is real 2FA and stops for a human.
    let params = fixture_params("KBDINT", 12483);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    assert_eq!(volume.auth_rung(), crate::auth::AuthRungUsed::KeyboardInteractive);
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_that_refuses_every_rung_says_so_typed() {
    // ❗ A typed variant, never a message match: the app puts a different thing
    // in front of the user for a rejection than for an unreachable server.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some("not-the-password"));
    let volume_id = "sftp-wrong-password";

    // First contact needs approving before auth is even reached.
    let first = connect_sftp_volume(
        "fixture",
        &cmdr_fs::testing::test_volume_id(volume_id),
        params.clone(),
        host.clone(),
        CancellationToken::new(),
    )
    .await
    .expect(FIXTURE);
    let SftpConnectOutcome::NeedsHostKeyApproval(prompt) = first else {
        panic!("a fresh store must ask about the host key first");
    };
    super::approve_host_key(&host, &prompt.host, prompt.port, &prompt.algorithm, &prompt.fingerprint)
        .await
        .expect(FIXTURE);

    let refused = connect_sftp_volume(
        "fixture",
        &cmdr_fs::testing::test_volume_id(volume_id),
        params,
        host,
        CancellationToken::new(),
    )
    .await;
    let refusal = refusal_of(refused);
    assert_eq!(refusal.reason, SignInReason::PasswordRejected);
    assert!(
        refusal.accepts.password && refusal.accepts.public_key,
        "a stock server takes both"
    );
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_ladder_with_nothing_behind_any_rung_asks_for_a_sign_in() {
    // ❗ Not the same answer as a rejection, and the difference is what the user
    // is shown: nothing was ever offered here, so telling them their password is
    // wrong would be telling someone who has never entered one. The key-only
    // server is the honest setting for it — password auth is off there, and this
    // volume has no key file, no agent, and no stored secret.
    let params = fixture_params("KEYONLY", 12481);
    let host = fixture_host(&params, None);
    let volume_id = "sftp-no-credentials";

    let first = connect_sftp_volume(
        "fixture",
        &cmdr_fs::testing::test_volume_id(volume_id),
        params.clone(),
        host.clone(),
        CancellationToken::new(),
    )
    .await
    .expect(FIXTURE);
    let SftpConnectOutcome::NeedsHostKeyApproval(prompt) = first else {
        panic!("a fresh store must ask about the host key first");
    };
    super::approve_host_key(&host, &prompt.host, prompt.port, &prompt.algorithm, &prompt.fingerprint)
        .await
        .expect(FIXTURE);

    let refused = connect_sftp_volume(
        "fixture",
        &cmdr_fs::testing::test_volume_id(volume_id),
        params,
        host,
        CancellationToken::new(),
    )
    .await;
    let refusal = refusal_of(refused);
    assert_eq!(refusal.reason, SignInReason::NothingOffered);
    assert_eq!(
        refusal.shape(),
        SignInShape::Ssh {
            ask: SshAsk::Keys,
            password_accepted: false
        },
        "❌ no password box over a server that takes only keys"
    );
}

/// Why a real server didn't let a dial in.
fn refusal_of(outcome: Result<SftpConnectOutcome, crate::SftpConnectError>) -> SignInRefusal {
    match outcome {
        Err(crate::SftpConnectError::SignInRefused(refusal)) => refusal,
        Err(other) => panic!("expected a refused sign-in, got {other:?}"),
        Ok(_) => panic!("expected a refused sign-in, got in"),
    }
}

// ── Host-key trust, against real keys ────────────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_offering_two_key_types_is_not_a_changed_key() {
    // ❗ The cell the whole `(host, port, algorithm)` + pin design exists for.
    // `sftp-fixture-twokeys` holds an ed25519 AND an rsa host key. Approve
    // whichever it presents, reconnect, and it must come back Trusted rather
    // than crying man-in-the-middle — that alarm has to stay believable.
    let params = fixture_params("TWOKEYS", 12484);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));

    let volume = connect_fixture(&host, params.clone()).await;
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    drop(volume);

    for attempt in 0..3 {
        let again = connect_sftp_volume(
            "fixture",
            &cmdr_fs::testing::test_volume_id("sftp-twokeys"),
            params.clone(),
            host.clone(),
            CancellationToken::new(),
        )
        .await
        .expect(FIXTURE);
        assert!(
            matches!(again, SftpConnectOutcome::Connected(_)),
            "reconnect {attempt} to a two-key server asked again instead of recognizing the pinned key"
        );
    }
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_key_that_is_not_the_one_we_stored_reads_as_changed() {
    // Two real servers with two real identities. Storing one's fingerprint
    // against the other's address is exactly what a man-in-the-middle looks like
    // from the client's side, and it must NOT take the first-contact path.
    let stock = fixture_params("OPENSSH", 12480);
    let stock_host = fixture_host(&stock, Some(FIXTURE_PASSWORD));
    let stock_key = first_contact_prompt(&stock_host, stock.clone()).await;

    let impostor = fixture_params("CHANGEDKEY", 12485);
    let store = InMemoryHostKeys::new().with_entry(
        &impostor.host,
        impostor.port,
        &stock_key.algorithm,
        &stock_key.fingerprint,
    );
    let host = VolumeHost::builder().host_keys(std::sync::Arc::new(store)).build();

    let prompt = first_contact_prompt(&host, impostor).await;
    assert_eq!(
        prompt.kind,
        HostKeyPromptKind::Changed,
        "a key that isn't the stored one must never share the one-click path a first-seen key takes"
    );
    assert_ne!(prompt.fingerprint, stock_key.fingerprint);
}

// ── The reading surface ──────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn metadata_answers_the_three_questions_the_panes_ask() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let file = volume
        .get_metadata(&app_at(&volume, "ten-bytes.txt"))
        .await
        .expect(FIXTURE);
    assert_eq!(file.name, "ten-bytes.txt");
    assert_eq!(file.size, Some(10));
    assert!(!file.is_directory);
    assert!(file.modified_at.is_some(), "a pane column reads this");

    let dir = volume.get_metadata(&app_at(&volume, "photos")).await.expect(FIXTURE);
    assert!(dir.is_directory);
    assert_eq!(dir.size, None, "a directory's size is the walker's answer, not stat's");

    assert!(volume.is_directory(&app_at(&volume, "photos")).await.expect(FIXTURE));
    assert!(!volume.is_directory(&app_at(&volume, "hello.txt")).await.expect(FIXTURE));
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    assert!(!volume.exists(&app_at(&volume, "nothing-here.txt")).await);

    let missing = volume.get_metadata(&app_at(&volume, "nothing-here.txt")).await;
    assert!(matches!(missing, Err(VolumeError::NotFound(_))), "got {missing:?}");
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_path_outside_the_volume_root_is_refused_by_the_backend_not_the_server() {
    // The server would happily serve `/etc/passwd` to this account. Refusing is
    // ours to do, and anchoring would have asked for `/srv/data/etc/passwd`.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let outside = volume.list_directory(app_path!("/etc"), None).await;
    assert!(matches!(outside, Err(VolumeError::NotFound(_))), "got {outside:?}");
    assert!(!volume.exists(app_path!("/etc/passwd")).await);
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_big_directory_and_a_deep_nest_both_come_back_whole() {
    let params = fixture_params("BIGDIR", 12489);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let many = volume
        .list_directory(&app_at(&volume, "many"), None)
        .await
        .expect(FIXTURE);
    assert_eq!(many.len(), 5_000, "a paged readdir must not stop at the first batch");

    let mut deep = String::from("deep");
    for level in 0..40 {
        deep.push_str(&format!("/level-{level}"));
    }
    assert!(volume.is_directory(&app_at(&volume, &deep)).await.expect(FIXTURE));
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_listing_progress_report_lands_once_with_the_whole_tally() {
    // ❗ The seam is a `dyn` trait object: one call per LISTING, never one per
    // entry. `RecordingListings::change_count` is the same instrument for the
    // mutation side.
    use std::sync::Mutex;
    let params = fixture_params("BIGDIR", 12489);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let reports = Mutex::new(Vec::new());
    let record = |progress: cmdr_fs::volume::ListingProgress| {
        reports.lock().expect("no panics in this closure").push(progress);
    };
    let entries = volume
        .list_directory(&app_at(&volume, "many"), Some(&record))
        .await
        .expect(FIXTURE);

    let reports = reports.into_inner().expect("no panics in this closure");
    assert_eq!(reports.len(), 1, "5 000 entries must not produce 5 000 seam calls");
    assert_eq!(reports[0].files, entries.len());
}

/// SFTP names are bytes, and a server may hold any (#193). Each lists as a row of its own, the
/// row's path reads that very file, and the session goes on.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_folder_with_a_name_that_is_not_utf8_lists_and_the_session_stays_up() {
    use cmdr_fs::app_path::{AppNameBuf, AppPathBuf};
    let params = fixture_params("ODDNAMES", 12490);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let rows = volume
        .list_directory(&app_at(&volume, "latin1"), None)
        .await
        .expect(FIXTURE);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        *rows[0].name,
        *AppNameBuf::from_native_bytes(b"caf\xE9.txt").expect("a name")
    );
    let sent = AppPathBuf::from_text(&rows[0].path.wire()).expect("a row's path");
    assert_eq!(volume.read_range(&sent, 0, 16).await.expect(FIXTURE), b"ok");

    // Names that ARE valid UTF-8, however awkward, still come back intact, on the same session.
    let fine = volume
        .list_directory(&app_at(&volume, "utf8"), None)
        .await
        .expect(FIXTURE);
    assert!(fine.iter().any(|e| e.name == "🦀.txt"));
    assert!(fine.iter().any(|e| e.name.wire().starts_with("naïve")));
    assert!(fine.iter().any(|e| e.name == "a b  c.txt"));
}

/// #1310 against a real server: a name holding a plane-16 escape-range code point, made
/// through the app's spelling of it (the server's own alphabet, bytes), lists under its literal text, and the row's path read
/// back through the wire's door (what a command reads a row by) stats, reads, and deletes
/// that same file, ❌ never a file literally named with the escape code points.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_name_holding_an_escape_range_code_point_round_trips_through_the_app() {
    use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, Namer, PathArithmetic};
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;
    let dir = scratch_dir("escape-range-name");
    clean_scratch(&volume, &dir).await;
    let folder = app_at(&volume, &dir);
    volume.create_directory(&folder).await.expect(FIXTURE);

    let name = "x\u{10FEFF}\u{10E800}.txt";
    let made = folder
        .join(&AppNameBuf::from_native_text(name, Namer::Bytes).expect("a plain name"))
        .expect("an app path");
    volume.create_file(&made, b"plane 16").await.expect(FIXTURE);

    let rows = volume.list_directory(&folder, None).await.expect(FIXTURE);
    assert_eq!(rows.len(), 1, "one file, under one name: {rows:?}");
    assert_eq!(
        rows[0].name.native_text_in(Namer::Bytes).as_deref(),
        Some(name),
        "the server holds the literal text"
    );
    let sent = AppPathBuf::from_text(&rows[0].path.wire()).expect("an app path");
    assert_eq!(sent, made, "the row's path is the value the app made");
    assert_eq!(volume.get_metadata(&sent).await.expect(FIXTURE).size, Some(8));
    let mut stream = volume.open_read_stream(&sent).await.expect(FIXTURE);
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect(FIXTURE));
    }
    assert_eq!(bytes, b"plane 16");

    volume.delete(&sent).await.expect(FIXTURE);
    let after = volume.list_directory(&folder, None).await.expect(FIXTURE);
    assert!(after.is_empty(), "the delete reached the listed file: {after:?}");
    clean_scratch(&volume, &dir).await;
}

/// Every operation on a name that isn't UTF-8 reaches exactly that file (#193): beside it sit
/// one that differs in a single invalid byte, and one named the way a lossy spelling of either
/// would be. In a folder whose own name isn't UTF-8.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn every_operation_on_a_name_that_is_not_utf8_reaches_that_file_alone() {
    use cmdr_fs::app_path::{AppNameBuf, AppPath, PathArithmetic};
    use std::ops::ControlFlow;
    use std::time::{Duration, UNIX_EPOCH};
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;
    let dir = scratch_dir("non-utf8-name");
    clean_scratch(&volume, &dir).await;
    volume.create_directory(&app_at(&volume, &dir)).await.expect(FIXTURE);

    let under = |parent: &AppPath, name: &[u8]| {
        parent
            .join(&AppNameBuf::from_native_bytes(name).expect("a name"))
            .expect("an app path")
    };
    let folder = under(&app_at(&volume, &dir), b"d\xEDa");
    let made = volume.create_directory_all(&under(&folder, b"m\xE1s")).await;
    assert_eq!(made.expect(FIXTURE), cmdr_fs::volume::DirectoryCreation::Created);
    let (acute, grave) = (under(&folder, b"caf\xE9.txt"), under(&folder, b"caf\xE8.txt"));
    let lossy = under(&folder, "caf\u{FFFD}.txt".as_bytes());
    for (path, bytes) in [(&acute, &b"acute"[..]), (&grave, b"grave!"), (&lossy, b"literal")] {
        volume.create_file(path, bytes).await.expect(FIXTURE);
    }
    let sizes = async || {
        let mut found = Vec::new();
        for row in volume.list_directory(&folder, None).await.expect(FIXTURE) {
            found.push((row.name.to_native_bytes().expect("bytes").into_owned(), row.size));
        }
        found.sort();
        found
    };
    let rows = |mut rows: Vec<(&[u8], Option<u64>)>| {
        rows.push((b"m\xE1s", None));
        rows.sort();
        rows.into_iter()
            .map(|(name, size)| (name.to_vec(), size))
            .collect::<Vec<_>>()
    };
    let literal: (&[u8], _) = ("caf\u{FFFD}.txt".as_bytes(), Some(7));
    assert_eq!(
        sizes().await,
        rows(vec![(b"caf\xE9.txt", Some(5)), (b"caf\xE8.txt", Some(6)), literal])
    );

    // Its date and its mode.
    let dated = UNIX_EPOCH + Duration::from_secs(1_000_000);
    volume.apply_metadata(&acute, &Default::default(), Some(dated)).await;
    assert_eq!(
        volume.get_metadata(&acute).await.expect(FIXTURE).modified_at,
        Some(1_000_000)
    );
    assert_ne!(
        volume.get_metadata(&grave).await.expect(FIXTURE).modified_at,
        Some(1_000_000)
    );
    assert!(volume.read_attributes(&acute).await.expect(FIXTURE).mode.is_some());

    // A name taken by the look-alike is free; its own is taken.
    let taken = volume.create_file(&grave, b"x").await;
    assert!(matches!(taken, Err(VolumeError::AlreadyExists(_))), "{taken:?}");

    // A copy on the server, a rename over the look-alike when asked, and a delete.
    let copy = under(&folder, b"copi\xE9.txt");
    volume
        .copy_within(&acute, &copy, &|_, _| ControlFlow::Continue(()))
        .await
        .expect(FIXTURE);
    volume.rename(&copy, &grave, true).await.expect(FIXTURE);
    assert_eq!(
        sizes().await,
        rows(vec![(b"caf\xE9.txt", Some(5)), (b"caf\xE8.txt", Some(5)), literal])
    );
    volume.delete(&acute).await.expect(FIXTURE);
    assert_eq!(sizes().await, rows(vec![(b"caf\xE8.txt", Some(5)), literal]));

    volume.delete(&grave).await.expect(FIXTURE);
    volume.delete(&lossy).await.expect(FIXTURE);
    volume
        .delete_directory(&under(&folder, b"m\xE1s"), None)
        .await
        .expect(FIXTURE);
    volume.delete_directory(&folder, None).await.expect(FIXTURE);
    clean_scratch(&volume, &dir).await;
}

// ── The quirk servers still connect and list ─────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn every_quirk_server_is_reachable_and_serves_its_export() {
    // The three quirk fixtures sit in front of the real `sftp-server` through a
    // proxy, and the byte-path and write-path suites lean on them entirely. This
    // cell is what says the proxy itself is sound, so a red byte-path test later
    // reads as a byte-path bug rather than as a broken fixture.
    for (service, fallback) in [("NOPOSIXRENAME", 12486), ("SHORTREADS", 12487), ("SMALLLIMITS", 12488)] {
        let params = fixture_params(service, fallback);
        let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
        let volume = connect_fixture(&host, params).await;
        let entries = volume.list_directory(&app_at(&volume, "."), None).await.expect(service);
        assert!(
            entries.iter().any(|e| e.name == "hello.txt"),
            "{service} did not serve its export"
        );
    }
}

// ── The two crate hazards ────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn disconnecting_drops_the_session_instead_of_closing_it() {
    // ❗ `Sftp::close()` awaits a read task that only ends at reader EOF, which a
    // `russh` channel never reaches, so calling it here would hang this test
    // forever rather than fail it. Dropping is the clean shutdown, and this cell
    // is what stops someone "fixing" that back.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);

    tokio::time::timeout(std::time::Duration::from_secs(5), volume.disconnect())
        .await
        .expect("disconnecting must return promptly; a hang here means someone reached for close()");

    let after = volume.list_directory(&app_at(&volume, "."), None).await;
    assert!(
        matches!(after, Err(VolumeError::DeviceDisconnected(_))),
        "a disconnected volume fails fast rather than hanging, got {after:?}"
    );
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn abandoning_a_connect_does_not_panic_the_engines_task() {
    // ❗ These drops land ANYWHERE in the handshake, which is what makes this the
    // broad net: `cancel_test` aims at the hello on purpose, and this sweeps the
    // phases nothing can aim at. Aborting `Sftp::new` mid-hello is the move
    // `openssh-sftp-client` 0.15.8 made safe, so this pins the upstream fix as
    // much as our own teardown. A regression either side panics a SPAWNED task,
    // which tokio catches and fails nothing with, so `count_panics` is what
    // converts it back into a finding.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let panics = count_panics();

    let volume_id = cmdr_fs::testing::test_volume_id("sftp-abandoned");
    for _ in 0..10 {
        let dial = connect_sftp_volume(
            "fixture",
            &volume_id,
            params.clone(),
            host.clone(),
            CancellationToken::new(),
        );
        // Long enough to be mid-handshake, short enough to be nowhere near done.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(2), dial).await;
    }

    // The wait IS the subject: the panic fires when an abandoned dial reaches the
    // server's hello, so there is nothing to poll for — a condition that never
    // becomes true is exactly what passing looks like.
    // allowed-test-sleep: waiting out the window in which an abandoned dial would panic
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let volume = connect_fixture(&host, params).await;
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
    assert_eq!(
        panics.seen(),
        0,
        "an abandoned connect must not panic any task it leaves behind"
    );
}

// ── The byte path ────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_short_reading_server_still_hands_the_file_back_byte_for_byte() {
    // ❗ THE cell for the engine's offset hazard. `sftp-fixture-shortreads`
    // truncates every `SSH_FXP_DATA` to 4 KiB, which SFTP explicitly allows, so a
    // reader that advances by the length it ASKED for skips 251 KiB and then reads
    // the following chunk twice. The file says where each of its own bytes
    // belongs, so the damage is an assertion rather than a mystery.
    let params = fixture_params("SHORTREADS", 12487);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let read = read_whole(&volume, FIXTURE_LARGE_FILE).await;

    assert!(
        read.len() >= 1024 * 1024,
        "the fixture's large file must be worth windowing"
    );
    assert_same_bytes(&read, &fixture_large_bytes(read.len()), "a short-read stream");
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_stream_knows_its_size_before_it_yields_a_byte() {
    // The transfer layer draws its progress bar from `total_size()` before the
    // first chunk lands, so an honest answer there is what keeps an ETA honest.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let mut stream = volume
        .open_read_stream(&app_at(&volume, FIXTURE_LARGE_FILE))
        .await
        .expect(FIXTURE);
    let size = stream.total_size().known().expect("SFTP file size is known");
    assert!(size >= 1024 * 1024);

    let mut read = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        read.extend_from_slice(&chunk.expect(FIXTURE));
    }
    assert_eq!(read.len() as u64, size, "the size promised up front is what arrived");
    assert_eq!(stream.bytes_read(), size);
    assert_same_bytes(&read, &fixture_large_bytes(read.len()), "a whole-file stream");
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_with_stingy_limits_still_reads_byte_exact() {
    // `limits@openssh.com` at 8 KiB a read against a 255 KiB chunk: the engine
    // clamps every request down, so each chunk takes 32 answers instead of one.
    // Correctness, not speed, is what this one is about.
    let params = fixture_params("SMALLLIMITS", 12488);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let read = read_whole(&volume, FIXTURE_LARGE_FILE).await;

    assert_same_bytes(&read, &fixture_large_bytes(read.len()), "a stingy-limits stream");
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn four_streams_on_one_volume_each_get_their_own_bytes() {
    // Concurrency 4 means four operations sharing ONE channel and one open file
    // handle per stream. Cloned handles that shared an offset would cross-talk
    // here, and every stream would come back a mixture of the others' chunks.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let reads = futures_util::future::join_all((0..4).map(|_| read_whole(&volume, FIXTURE_LARGE_FILE))).await;

    for (index, read) in reads.iter().enumerate() {
        assert_same_bytes(
            read,
            &fixture_large_bytes(read.len()),
            &format!("concurrent stream {index}"),
        );
    }
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn dropping_a_read_stream_early_leaves_the_session_usable() {
    // Cancellation is a drop, and a cancelled copy is the ordinary case rather
    // than the exceptional one. What must not survive it is a half-read response
    // poisoning the channel for whatever the pane does next.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let mut stream = volume
        .open_read_stream(&app_at(&volume, FIXTURE_LARGE_FILE))
        .await
        .expect(FIXTURE);
    let first = stream.next_chunk().await.expect(FIXTURE).expect(FIXTURE);
    assert!(!first.is_empty());
    assert!(
        stream.bytes_read() < stream.total_size().known().expect("SFTP file size is known"),
        "the cell is only meaningful if the file is still mid-read"
    );
    drop(stream);

    // The session answers, and it answers correctly: a full re-read afterwards
    // rules out a response arena left holding the abandoned window's chunks.
    let read = read_whole(&volume, FIXTURE_LARGE_FILE).await;
    assert_same_bytes(&read, &fixture_large_bytes(read.len()), "a read after a cancelled one");
    assert!(volume.exists(&app_at(&volume, "hello.txt")).await);
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_bounded_range_comes_back_exactly() {
    // What remote-archive browsing asks for: a `.zip`'s central directory is a
    // window at the tail, and one byte either side is a wrong answer.
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let expected = fixture_large_bytes(2 * 1024 * 1024);
    let range = volume
        .read_range(&app_at(&volume, FIXTURE_LARGE_FILE), 1_000_000, 300_000)
        .await
        .expect(FIXTURE);
    assert_same_bytes(&range, &expected[1_000_000..1_300_000], "a bounded range");

    // Wholly past the end is an empty answer, never an error: an archive reader
    // probing for a tail it hasn't sized yet does exactly this.
    let past_end = volume
        .read_range(&app_at(&volume, FIXTURE_LARGE_FILE), 1 << 40, 4096)
        .await
        .expect(FIXTURE);
    assert!(past_end.is_empty());
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_range_read_from_a_short_reading_server_is_byte_exact_too() {
    // ❗ `read_range` is the natural place to reach for the engine's `read_all`,
    // which is exactly what holes a file on this server.
    let params = fixture_params("SHORTREADS", 12487);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let range = volume
        .read_range(&app_at(&volume, FIXTURE_LARGE_FILE), 100_000, 200_000)
        .await
        .expect(FIXTURE);

    let expected = fixture_large_bytes(300_000);
    assert_same_bytes(&range, &expected[100_000..300_000], "a short-read bounded range");
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_cancelled_listing_stops_instead_of_finishing_the_walk() {
    // 5 000 entries over a link with latency in it is many round trips, and a pane
    // the user navigated away from must stop paying for them.
    let params = fixture_params("BIGDIR", 12489);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let cancel = CancellationToken::new();
    cancel.cancel();
    let listing = volume
        .list_directory_with_cancel(&app_at(&volume, "many"), None, Some(&cancel))
        .await;

    assert!(
        matches!(listing, Err(VolumeError::Cancelled(_))),
        "a cancelled listing answers typed, never with a partial result"
    );
    // And the session is still the session: the token stopped a walk, not a
    // connection.
    let entries = volume.list_directory(&app_at(&volume, "."), None).await.expect(FIXTURE);
    assert!(entries.iter().any(|e| e.name == "hello.txt"));
}

// ── Helpers ──────────────────────────────────────────────────────────

/// Streams a whole file the way the copy path does.
async fn read_whole(volume: &SftpVolume, path: &str) -> Vec<u8> {
    let mut stream = volume.open_read_stream(&app_at(volume, path)).await.expect(FIXTURE);
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect(FIXTURE));
    }
    out
}

/// Dials once against an empty store and returns the approval prompt.
async fn first_contact_prompt(
    host: &VolumeHost,
    params: crate::params::SftpConnectionParams,
) -> crate::transport::HostKeyPrompt {
    match connect_sftp_volume(
        "fixture",
        &cmdr_fs::testing::test_volume_id("sftp-first-contact"),
        params,
        host.clone(),
        CancellationToken::new(),
    )
    .await
    {
        Ok(SftpConnectOutcome::NeedsHostKeyApproval(prompt)) => prompt,
        other => panic!(
            "expected an approval prompt from a fresh store, got {:?}",
            other.is_ok()
        ),
    }
}

// ── What the server said it can do ───────────────────────────────────

/// A stock OpenSSH server advertises the extensions this crate asks about, and
/// the probe reads them all off one hello.
///
/// ❗ Read ONCE, at dial. The set arrives in `SSH_FXP_VERSION` and cannot change
/// while the session lives, so a path that branches on it branches on a plain
/// value — which is what lets the fallback for a server WITHOUT one be driven
/// without standing up such a server.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_stock_server_advertises_the_extensions_this_crate_asks_about() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let extensions = volume.server_extensions().await.expect(FIXTURE);

    assert!(extensions.posix_rename, "OpenSSH has had it since 4.7");
    assert!(extensions.copy_data, "and this one since 9.0");
    assert!(extensions.fsync);
    assert!(extensions.hardlink);
    assert!(extensions.statvfs, "and this one since 5.1");
}

/// ⚠️ A server that advertises none of them says so, and every path that
/// branches on one takes its fallback.
///
/// ❗ `copy-data` carries NO `@openssh.com` suffix where every other extension
/// here does (`sftp-server.c`, OpenSSH 9.9p2, read 2026-08-22). The fixture's
/// drop list names what the server actually sends, and a suffixed entry there
/// silently dropped nothing — which is what this cell caught.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_with_the_extensions_dropped_advertises_none_of_them() {
    let params = fixture_params("NOPOSIXRENAME", 12486);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let extensions = volume.server_extensions().await.expect(FIXTURE);

    assert!(
        !extensions.posix_rename,
        "the rename fallback is what this fixture is for"
    );
    assert!(!extensions.copy_data, "and so is the copy one");
    assert!(!extensions.statvfs, "and the free-space one");
    assert!(
        extensions.fsync,
        "only the three named are dropped: the fixture is stock OpenSSH otherwise"
    );
}

/// A server that answers `statvfs@openssh.com` reports a real, bounded figure
/// for the volume root, and the same one for a folder on the same filesystem.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_with_statvfs_reports_its_free_space() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let space = volume.get_space_info().await.expect(FIXTURE);

    let total = space.total_bytes().expect("a real filesystem has a ceiling");
    let available = space.available_bytes().expect("and so room left to report");
    assert!(total > 0, "a zero total is a misread unit, not a disk");
    assert!(available <= total);
    assert!(space.used_bytes() <= total);
    let at_root = volume.get_space_info_at(app_path!("/")).await.expect(FIXTURE);
    assert_eq!(
        at_root.total_bytes(),
        Some(total),
        "the root asked by path is the same filesystem"
    );
}

/// A server without `statvfs@openssh.com` can't tell, and says so without
/// asking: `NotSupported`, which every caller reads as "go ahead", ❌ never "full".
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_server_without_statvfs_cant_tell_its_free_space() {
    let params = fixture_params("NOPOSIXRENAME", 12486);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    assert!(matches!(volume.get_space_info().await, Err(VolumeError::NotSupported)));
}

/// A volume with no session behind it has no answer, rather than a wrong one.
#[tokio::test]
async fn a_volume_with_no_session_reports_no_extensions() {
    let volume = super::test_support::make_test_volume();
    assert!(matches!(
        volume.server_extensions().await,
        Err(VolumeError::DeviceDisconnected(_))
    ));
}

// ── The second half of the approval flow ─────────────────────────────

/// An approval names one exact key, and it stops being an approval the moment
/// the server presents another one.
///
/// ❗ The whole point of the two-phase flow. The prompt shows a fingerprint, the
/// user reads it, and some time passes before they click: recording whatever
/// they clicked without re-asking the server lets an approval be replayed
/// against a key they never saw. So the fingerprint on its way in has to be the
/// fingerprint on the wire, or nothing is written at all.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn an_approval_for_one_key_is_never_recorded_against_another() {
    // Two real servers with two real identities, so the fingerprint being
    // approved is a genuine one that simply belongs somewhere else.
    let stock = fixture_params("OPENSSH", 12480);
    let stock_host = fixture_host(&stock, Some(FIXTURE_PASSWORD));
    let stock_key = first_contact_prompt(&stock_host, stock).await;

    let impostor = fixture_params("CHANGEDKEY", 12485);
    let store = std::sync::Arc::new(InMemoryHostKeys::new());
    let host = VolumeHost::builder()
        .host_keys(std::sync::Arc::clone(&store) as std::sync::Arc<dyn HostKeys>)
        .build();

    let outcome = super::approve_host_key(
        &host,
        &impostor.host,
        impostor.port,
        &stock_key.algorithm,
        &stock_key.fingerprint,
    )
    .await;

    assert!(
        matches!(outcome, Ok(HostKeyApproval::Superseded(_))),
        "approving a key the server doesn't present must refuse, got {outcome:?}"
    );
    assert_eq!(
        store.verdict(
            &impostor.host,
            impostor.port,
            &stock_key.algorithm,
            &stock_key.fingerprint
        ),
        HostKeyVerdict::Unknown,
        "nothing may be written when the fingerprint on the wire isn't the one approved"
    );
}

/// The ordinary half: the key the server really presents gets recorded, and the
/// next dial walks straight past the prompt.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn approving_the_key_the_server_presents_records_it() {
    let params = fixture_params("OPENSSH", 12480);
    let store = std::sync::Arc::new(InMemoryHostKeys::new());
    let host = VolumeHost::builder()
        .host_keys(std::sync::Arc::clone(&store) as std::sync::Arc<dyn HostKeys>)
        .credentials(std::sync::Arc::new(
            cmdr_fs::volume::host::credentials::InMemoryCredentials::new().with_entry(
                &params.credential_service(),
                Some(&params.username),
                &params.username,
                FIXTURE_PASSWORD,
            ),
        ))
        .build();

    let prompt = first_contact_prompt(&host, params.clone()).await;
    let outcome = super::approve_host_key(&host, &prompt.host, prompt.port, &prompt.algorithm, &prompt.fingerprint)
        .await
        .expect(FIXTURE);
    assert!(matches!(outcome, HostKeyApproval::Recorded));

    let volume_id = cmdr_fs::volume::sftp_volume_id(&params.host, params.port, &params.username);
    let second = connect_sftp_volume("fixture", &volume_id, params, host.clone(), CancellationToken::new())
        .await
        .expect(FIXTURE);
    assert!(
        matches!(second, SftpConnectOutcome::Connected(_)),
        "a recorded key means the next dial never asks again"
    );
}

/// ❗ **A listing hands out APP paths, and they come straight back in.**
///
/// A pane holds what a listing gives it and passes it to the next call, and the
/// app anchors it against the volume root on the way
/// (`cmdr_fs::volume::root_anchored`). A bare server path would be joined ONTO
/// the root, arrive doubled, and strip back to a real, wrong directory. This is
/// the cell that would catch that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_a_listings_paths_are_what_the_app_hands_back() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;

    let entries = volume.list_directory(volume.root(), None).await.expect(FIXTURE);
    let hello = entries.iter().find(|e| e.name == "hello.txt").expect(FIXTURE);

    assert_eq!(
        hello.path,
        child(volume.root(), "hello.txt").wire(),
        "a listing spells an entry the way the volume root is spelled"
    );
    // The round trip a pane makes: the listed path, anchored the way the app
    // anchors it, back into the volume.
    let handed_back =
        cmdr_fs::volume::anchor_at_root(volume.root(), &hello.path.wire()).expect("a listed path anchors");
    assert_eq!(handed_back, child(volume.root(), "hello.txt"));
    assert!(volume.exists(&handed_back).await, "and it still names the same file");
}

/// A copy that waited out a long outage carries a download on from an offset
/// (`Volume::resume_read_stream`), on the file the first read saw; one written
/// over since (another size or date) is `SourceChanged`, before a byte reaches
/// the copy.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn a_read_resumes_on_its_named_file_and_refuses_a_rewritten_one() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;
    let dir = scratch_dir("resume");
    volume.create_directory(&app_at(&volume, &dir)).await.expect(FIXTURE);
    let path = format!("{dir}/resume.bin");
    let bytes = fixture_large_bytes(600_000);
    volume
        .create_file(&app_at(&volume, &path), &bytes)
        .await
        .expect(FIXTURE);

    let first = volume.open_read_stream(&app_at(&volume, &path)).await.expect(FIXTURE);
    let version = first.source_version().expect("an fstat names the file's version");
    drop(first);
    let mut rest = volume
        .resume_read_stream(&app_at(&volume, &path), &version, 250_000)
        .await
        .expect("the same file resumes");
    let mut read = Vec::new();
    while let Some(chunk) = rest.next_chunk().await {
        read.extend_from_slice(&chunk.expect(FIXTURE));
    }
    assert_same_bytes(&read, &bytes[250_000..], "exactly the bytes from the offset");

    volume.delete(&app_at(&volume, &path)).await.expect(FIXTURE);
    volume
        .create_file(&app_at(&volume, &path), &fixture_large_bytes(600_001))
        .await
        .expect(FIXTURE);
    match volume
        .resume_read_stream(&app_at(&volume, &path), &version, 250_000)
        .await
    {
        Err(VolumeError::SourceChanged(_)) => {}
        Err(other) => panic!("expected SourceChanged, got {other:?}"),
        Ok(_) => panic!("expected SourceChanged, got a stream"),
    }
    clean_scratch(&volume, &dir).await;
}
