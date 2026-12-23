//! An upload of unknown length, against a server that gets it wrong in the ways
//! the real ones here don't ([`FakeDav`]): it refuses it, drops it, or answers
//! 201 and keeps none of it or a part. ❗ Every one of them has to end as
//! `LengthRequired` with nothing left at the target, and the same file sent
//! with its length has to land. What the real servers answer:
//! `integration_test.rs` and `nextcloud_test.rs`.
//!
//! ❗ The sources here are tiny, so the read-ahead that would find out their
//! length (`read_ahead_test.rs`) is off.

use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{
    StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, VolumeReadStream, WriteMode,
};

use super::WebdavVolume;
use super::fake_dav::{FakeDav, Mode, SERVING};
use super::fake_uploads::{BodyEnd, LengthlessPuts, Listings};
use super::testing::at;
use super::unknown_length::LengthNeeded;
use crate::errors::{Attempted, map_bare_status};

/// One thing a [`Scripted`] source does when asked for a piece.
pub(super) enum Step {
    Piece(Vec<u8>),
    /// Waits until the server has received some of the body.
    UntilSomeArrived(Arc<FakeDav>),
    /// Waits until the test says so.
    Until(Arc<tokio::sync::Notify>),
    /// Waits until the server has answered an upload, ❗ waking nobody: it goes
    /// on when the client next asks, which is as it reads that answer.
    OnceAnswered(Arc<FakeDav>),
    /// Does this, then goes on to the next step.
    Do(Box<dyn FnOnce() + Send>),
    Fail,
    Hang,
}

/// A source of unknown length that does what its script says, then ends.
struct Scripted {
    steps: VecDeque<Step>,
    read: u64,
}

pub(super) fn scripted(steps: impl IntoIterator<Item = Step>) -> Box<dyn VolumeReadStream> {
    Box::new(Scripted {
        steps: steps.into_iter().collect(),
        read: 0,
    })
}

/// `bytes` in pieces of `len`, the last one shorter.
pub(super) fn pieces(bytes: &[u8], len: usize) -> Box<dyn VolumeReadStream> {
    scripted(bytes.chunks(len).map(|piece| Step::Piece(piece.to_vec())))
}

fn the_sources_own_fault() -> VolumeError {
    VolumeError::ArchiveDamaged("the tail doesn't decode".into())
}

impl VolumeReadStream for Scripted {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            loop {
                match self.steps.pop_front()? {
                    Step::Piece(piece) => {
                        self.read += piece.len() as u64;
                        return Some(Ok(piece));
                    }
                    Step::UntilSomeArrived(server) => {
                        wait_until_async(Duration::from_secs(5), "the body to reach the server", || {
                            server.lengthless_bytes() > 0
                        })
                        .await;
                    }
                    Step::Until(told) => told.notified().await,
                    Step::OnceAnswered(server) => {
                        std::future::poll_fn(|_| {
                            if server.uploads().is_empty() {
                                Poll::Pending
                            } else {
                                Poll::Ready(())
                            }
                        })
                        .await;
                    }
                    Step::Do(act) => act(),
                    Step::Fail => return Some(Err(the_sources_own_fault())),
                    Step::Hang => std::future::pending::<()>().await,
                }
            }
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Unknown
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn modified_at(&self) -> Option<SystemTime> {
        None
    }
}

pub(super) fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

pub(super) async fn write(
    volume: &WebdavVolume,
    path: &AppPath,
    length: StreamLength,
    stream: Box<dyn VolumeReadStream>,
) -> Result<StreamWritten, VolumeError> {
    volume
        .write_from_stream(path, WriteMode::CreateOrReplace, length, stream, &|_| {
            ControlFlow::Continue(())
        })
        .await
}

/// Where the fake keeps the file these cells write.
const TARGET: &str = "/dav/tree/notes.txt";

async fn on_the_tree() -> (Arc<FakeDav>, WebdavVolume, cmdr_fs::app_path::AppPathBuf) {
    let server = Arc::new(FakeDav::start().await);
    let (volume, _) = server.connected().await;
    volume.set_upload_read_ahead(0);
    let path = at(&volume, "tree/notes.txt");
    (server, volume, path)
}

/// The good case: one `PUT` naming no length, one question after it, and the
/// bytes are there. Progress says it doesn't know the length either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_of_unknown_length_is_one_put_and_one_question() {
    let (server, volume, path) = on_the_tree().await;
    let bytes = pattern(300_000);
    let (reported, asked_before) = (Mutex::new(Vec::new()), server.requests("PROPFIND"));

    let written = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            pieces(&bytes, 70_001),
            &|progress: StreamWriteProgress| {
                reported.lock().unwrap().push(progress);
                ControlFlow::Continue(())
            },
        )
        .await
        .expect("a server that takes it");

    assert_eq!(written.bytes, bytes.len() as u64);
    assert_eq!(server.stored(TARGET), Some(bytes.clone()));
    let uploads = server.uploads();
    assert_eq!(uploads.len(), 1);
    assert_eq!((uploads[0].declared, uploads[0].end), (None, BodyEnd::Clean));
    assert_eq!(
        server.requests("PROPFIND") - asked_before,
        1,
        "the stored length, asked once"
    );
    assert!(volume.supports_unknown_length_writes());
    let reported = reported.into_inner().unwrap();
    assert!(
        reported
            .windows(2)
            .all(|two| two[0].bytes_written <= two[1].bytes_written)
    );
    assert!(
        reported
            .iter()
            .all(|progress| progress.expected_length == StreamLength::Unknown)
    );
    assert_eq!(
        reported.last().map(|progress| progress.bytes_written),
        Some(bytes.len() as u64)
    );
}

/// An empty source is an empty file, ❌ never a server short of its length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_source_of_unknown_length_lands_empty() {
    let (server, volume, path) = on_the_tree().await;

    let written = write(&volume, &path, StreamLength::Unknown, scripted([])).await;

    assert_eq!(written.expect("lands").bytes, 0);
    assert_eq!(server.stored(TARGET), Some(Vec::new()));
    assert!(volume.supports_unknown_length_writes());
}

/// A known length goes out as it always has: named on the `PUT`, and nothing
/// asked afterwards, whatever the server thinks of the other kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_known_length_is_named_and_never_asked_back() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::Refuses("411 Length Required"));
    let bytes = pattern(200_000);
    let asked_before = server.requests("PROPFIND");

    let length = StreamLength::Known(bytes.len() as u64);
    write(&volume, &path, length, pieces(&bytes, 70_001))
        .await
        .expect("lands");

    assert_eq!(server.stored(TARGET), Some(bytes.clone()));
    let declared: Vec<_> = server.uploads().iter().map(|upload| upload.declared).collect();
    assert_eq!(declared, vec![Some(bytes.len())]);
    assert_eq!(server.requests("PROPFIND"), asked_before);
}

/// A refused upload that named its length keeps its own refusal, ❌ never the
/// ask for the length it had: that's how a wrong guess ends with the real
/// reason. Nor does it say anything about the other kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_known_length_keeps_its_own_refusal() {
    let (server, volume, path) = on_the_tree().await;
    for (status, code) in [
        ("400 Bad Request", 400),
        ("411 Length Required", 411),
        ("501 Not Implemented", 501),
    ] {
        server.refuse_known_lengths(status);
        let code = reqwest::StatusCode::from_u16(code).expect("a status");
        let expected = map_bare_status(code, "/tree/notes.txt", Attempted::Reaching);

        let failed = write(&volume, &path, StreamLength::Known(10), pieces(&pattern(10), 10)).await;

        let failed = failed.expect_err(status);
        assert_eq!(
            std::mem::discriminant(&failed),
            std::mem::discriminant(&expected),
            "{status}: {failed:?}"
        );
        assert!(volume.supports_unknown_length_writes(), "{status}");
    }
}

/// Writes files of unknown length onto a server that gets them wrong as `wrong`
/// says, and holds the volume to its half: each ends as `LengthRequired` with
/// nothing left at the target, the server counts as needing lengths after
/// exactly `remembered_after` of them (so the next is refused before a request
/// goes out), and the file lands whole once it's sent with its length.
async fn assert_found_to_need_the_length(what: &str, remembered_after: usize, wrong: impl FnOnce(&FakeDav)) {
    let (server, volume, path) = on_the_tree().await;
    wrong(&server);
    let bytes = pattern(300_000);

    for upload in 1..=remembered_after {
        assert!(
            volume.supports_unknown_length_writes(),
            "{what}: not settled by {upload}"
        );
        let failed = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 70_001)).await;
        assert!(
            matches!(failed, Err(VolumeError::LengthRequired(_))),
            "{what}, {upload}: {failed:?}"
        );
        assert_eq!(server.nodes(), Vec::<String>::new(), "{what}: nothing is left behind");
    }
    assert!(!volume.supports_unknown_length_writes(), "{what}: remembered");

    let puts = server.uploads().len();
    let again = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 70_001)).await;
    assert!(
        matches!(again, Err(VolumeError::LengthRequired(_))),
        "{what}: {again:?}"
    );
    assert_eq!(server.uploads().len(), puts, "{what}: refused before a byte went out");

    let length = StreamLength::Known(bytes.len() as u64);
    write(&volume, &path, length, pieces(&bytes, 70_001))
        .await
        .unwrap_or_else(|e| panic!("{what}: with its length it lands: {e:?}"));
    assert_eq!(server.stored(TARGET), Some(bytes), "{what}");
}

/// The two refusals that say it outright settle it at once. Any other says it
/// badly, or means something else: the file is worth sending with its length,
/// and one such answer isn't held against the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_unknown_length_is_worth_sending_with_its_length() {
    for status in ["411 Length Required", "501 Not Implemented"] {
        assert_found_to_need_the_length(status, 1, |server| {
            server.lengthless_puts(LengthlessPuts::Refuses(status));
        })
        .await;
    }
    for status in [
        "301 Moved Permanently",
        "400 Bad Request",
        "402 Payment Required",
        "405 Method Not Allowed",
        "406 Not Acceptable",
        // With no pause to explain it (`webdav_pause_test.rs` has the one that does).
        "408 Request Timeout",
        "410 Gone",
        "412 Precondition Failed",
        "414 URI Too Long",
        "415 Unsupported Media Type",
        "417 Expectation Failed",
        "422 Unprocessable Content",
        "429 Too Many Requests",
        "431 Request Header Fields Too Large",
        "500 Internal Server Error",
        "502 Bad Gateway",
        "503 Service Unavailable",
        "504 Gateway Timeout",
        "505 HTTP Version Not Supported",
    ] {
        assert_found_to_need_the_length(status, 2, |server| {
            server.lengthless_puts(LengthlessPuts::Refuses(status));
        })
        .await;
    }
}

/// A refusal that states a fact about the account, the target, or the room is
/// the answer, as it is for any upload: the same file with its length would
/// hear it too, and it says nothing about lengths.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_over_the_account_the_target_or_the_room_is_the_answer() {
    for (status, code) in [
        ("401 Unauthorized", 401),
        ("403 Forbidden", 403),
        ("404 Not Found", 404),
        ("409 Conflict", 409),
        ("413 Content Too Large", 413),
        ("423 Locked", 423),
        ("507 Insufficient Storage", 507),
    ] {
        let (server, volume, path) = on_the_tree().await;
        server.lengthless_puts(LengthlessPuts::Refuses(status));
        let code = reqwest::StatusCode::from_u16(code).expect("a status");
        let expected = map_bare_status(code, "/tree/notes.txt", Attempted::Reaching);

        for _ in 0..3 {
            let failed = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(10), 10)).await;
            let failed = failed.expect_err(status);
            assert_eq!(
                std::mem::discriminant(&failed),
                std::mem::discriminant(&expected),
                "{status}: {failed:?}"
            );
        }
        assert_eq!(server.uploads().len(), 3, "{status}: each one was asked");
        assert!(volume.supports_unknown_length_writes(), "{status}");
    }
}

/// A refusal the connection is to blame for keeps its retry, whatever its
/// status.
#[test]
fn a_refusal_that_is_the_connections_fault_says_nothing_about_the_length() {
    let status = reqwest::StatusCode::INTERNAL_SERVER_ERROR;
    let lost = VolumeError::ConnectionTimeout("timed out".into());
    assert_eq!(LengthNeeded::behind(status, &lost), None);
    let refused = map_bare_status(status, "/tree/notes.txt", Attempted::Reaching);
    assert_eq!(
        LengthNeeded::behind(status, &refused),
        Some(LengthNeeded::Refused(status))
    );
}

/// One upload lost to something else (a connection the server closed as the
/// upload took it, a listing that didn't come) isn't held against a server that
/// takes the next one: only two with none taken in between are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_that_lands_clears_what_the_one_before_it_suggested() {
    let (server, volume, path) = on_the_tree().await;
    let bytes = pattern(1_000);
    let upload = async || write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333)).await;

    for _ in 0..3 {
        server.lengthless_puts(LengthlessPuts::Drops);
        let lost = upload().await;
        assert!(matches!(lost, Err(VolumeError::LengthRequired(_))), "{lost:?}");
        assert!(volume.supports_unknown_length_writes(), "one says nothing yet");
        server.lengthless_puts(LengthlessPuts::Stores);
        upload().await.expect("lands");
    }

    server.lengthless_puts(LengthlessPuts::Drops);
    assert!(upload().await.is_err());
    server.lengthless_puts(LengthlessPuts::Refuses("400 Bad Request"));
    assert!(upload().await.is_err());
    assert!(!volume.supports_unknown_length_writes(), "two in a row, of either kind");
}

/// A server that has shown it needs lengths isn't talked out of it by an upload
/// that was already on its way and landed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_that_lands_late_leaves_a_settled_answer_settled() {
    let (server, volume, path) = on_the_tree().await;
    let go_on = Arc::new(tokio::sync::Notify::new());
    let source = scripted([
        Step::Piece(pattern(1_000)),
        Step::Piece(pattern(1_000)),
        Step::Until(Arc::clone(&go_on)),
    ]);
    let early = {
        let (volume, path) = (volume.twin(), path.clone());
        tokio::spawn(async move { write(&volume, &path, StreamLength::Unknown, source).await })
    };
    wait_until_async(Duration::from_secs(5), "the first upload to be on its way", || {
        server.lengthless_bytes() > 0
    })
    .await;

    server.lengthless_puts(LengthlessPuts::Refuses("411 Length Required"));
    // Spawned: the fake holds its clean-up until no body is on its way.
    let refused = {
        let (volume, path) = (volume.twin(), at(&volume, "tree/other.txt"));
        tokio::spawn(async move { write(&volume, &path, StreamLength::Unknown, pieces(&pattern(10), 10)).await })
    };
    wait_until_async(Duration::from_secs(5), "the refusal to settle it", || {
        !volume.supports_unknown_length_writes()
    })
    .await;
    server.lengthless_puts(LengthlessPuts::Stores);
    go_on.notify_one();

    early.await.expect("no panic").expect("the first one lands");
    assert!(refused.await.expect("no panic").is_err());
    assert!(!volume.supports_unknown_length_writes());
}

/// ❗ The ones only the question afterwards catches: 201, and none of the file
/// or a part of it on the disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_201_over_none_or_a_part_of_the_file_is_never_believed() {
    for kept in [0, 150_000] {
        assert_found_to_need_the_length(&format!("keeps {kept}"), 1, |server| {
            server.lengthless_puts(LengthlessPuts::Keeps(kept));
        })
        .await;
    }
}

/// A server that lists no length can't vouch for the upload, so it doesn't
/// count as stored. ❗ Nor does one such answer count as a server that shortens
/// them: a busy one that couldn't answer just then looks the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_nothing_can_be_checked_by_never_counts_as_stored() {
    for listings in [
        Listings::WithoutLengths,
        Listings::Refused("500 Internal Server Error"),
        Listings::Refused("404 Not Found"),
    ] {
        assert_found_to_need_the_length(&format!("{listings:?}"), 2, |server| server.listings(listings)).await;
    }
}

/// A server that went away before it could say what it stored is a lost
/// connection: the engine waits it out and sends the file again as it was, and
/// nothing is held against the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_lost_over_the_stored_length_is_a_lost_connection() {
    let (server, volume, path) = on_the_tree().await;
    server.listings(Listings::Dropped);

    for _ in 0..2 {
        let failed = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(10), 10)).await;
        assert!(matches!(failed, Err(VolumeError::DeviceDisconnected(_))), "{failed:?}");
        assert_eq!(server.nodes(), Vec::<String>::new());
    }

    assert!(volume.supports_unknown_length_writes());
}

/// A Cancel while the server keeps the stored length to itself is heard, though
/// no body is on its way to carry it, and the upload goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_over_the_stored_length_is_heard_and_leaves_nothing() {
    let (server, volume, path) = on_the_tree().await;
    server.listings(Listings::Held);
    let asked_before = server.requests("PROPFIND");

    let cancelled = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            pieces(&pattern(10), 10),
            &|_| {
                if server.requests("PROPFIND") > asked_before {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await;

    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
    assert_eq!(server.nodes(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_201_before_the_body_ended_is_never_believed() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::AnswersEarly);
    let asked_before = server.requests("PROPFIND");

    // A source still going when the answer is in.
    let source = scripted([Step::Piece(pattern(1_000)), Step::Piece(pattern(1_000)), Step::Hang]);
    let failed = write(&volume, &path, StreamLength::Unknown, source).await;

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_eq!(server.nodes(), Vec::<String>::new());
    assert_eq!(
        server.requests("PROPFIND"),
        asked_before,
        "nothing to ask: it can't have it all"
    );
    assert!(!volume.supports_unknown_length_writes());
}

/// The source's own failure is the answer, whatever the server made of the
/// upload meanwhile: measuring the file would only read into it again.
///
/// ❗ On one thread, so the order is the one it's about: the client reads the
/// answer and asks for the next piece in one go, before the upload hears of
/// either.
#[tokio::test(flavor = "current_thread")]
async fn a_source_that_fails_as_a_201_comes_early_is_the_sources_fault() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::AnswersEarly);
    let source = scripted([
        Step::Piece(pattern(1_000)),
        Step::Piece(pattern(1_000)),
        Step::OnceAnswered(Arc::clone(&server)),
        Step::Fail,
    ]);

    let failed = write(&volume, &path, StreamLength::Unknown, source).await;

    assert!(matches!(failed, Err(VolumeError::ArchiveDamaged(_))), "{failed:?}");
    assert!(volume.supports_unknown_length_writes());
}

/// A server that closes on such a body without a word, and is right there for
/// the next request: ❌ not an outage, whose wait would send the same thing again
/// until it gave up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_drops_an_unknown_length_and_is_still_there_needs_one() {
    assert_found_to_need_the_length("drops the connection", 2, |server| {
        server.lengthless_puts(LengthlessPuts::Drops);
    })
    .await;
}

/// A Cancel while the volume asks whether the server is still there is a
/// cancel, ❌ never the lost connection it was asking about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_asking_after_the_server_is_a_cancel() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::Drops);
    server.set(Mode {
        answer_probes: false,
        ..SERVING
    });

    let cancelled = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            pieces(&pattern(10), 10),
            &|_| {
                if server.probes_asked() > 0 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await;

    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
}

/// The same drop from a server that's gone IS an outage: it ends as the lost
/// connection, and nothing is held against the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_went_away_mid_upload_is_a_lost_connection() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::Drops);
    server.set(Mode {
        answer_probes: false,
        ..SERVING
    });

    let failed = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(300_000), 70_001)).await;

    assert!(matches!(failed, Err(VolumeError::DeviceDisconnected(_))), "{failed:?}");
    assert!(volume.supports_unknown_length_writes());
}

/// ❗ **A source that fails partway CUTS the body, ❌ never ends it**: a clean
/// end would store the prefix as the finished file. The fake keeps what a
/// cut-off body brought it, as rclone and Nextcloud do, so the volume has to
/// clear it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_fails_partway_cuts_the_body_and_leaves_nothing() {
    let (server, volume, path) = on_the_tree().await;
    let source = scripted([
        Step::Piece(pattern(70_001)),
        Step::Piece(pattern(70_001)),
        Step::UntilSomeArrived(Arc::clone(&server)),
        Step::Fail,
    ]);

    let failed = write(&volume, &path, StreamLength::Unknown, source).await;

    assert!(
        matches!(failed, Err(VolumeError::ArchiveDamaged(_))),
        "the source's own fault, not the server's: {failed:?}"
    );
    assert_eq!(server.nodes(), Vec::<String>::new());
    let ends: Vec<_> = server.uploads().iter().map(|upload| upload.end).collect();
    assert_eq!(ends, vec![BodyEnd::CutOff]);
    assert!(volume.supports_unknown_length_writes(), "the server did nothing wrong");
}

/// A cancel cuts the body too, and answers at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_cuts_the_body_and_leaves_nothing() {
    let (server, volume, path) = on_the_tree().await;
    let source = scripted([Step::Piece(pattern(70_001)), Step::Piece(pattern(70_001)), Step::Hang]);

    let cancelled = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            source,
            &|_| {
                if server.lengthless_bytes() > 0 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await;

    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
    assert_eq!(server.nodes(), Vec::<String>::new());
    let ends: Vec<_> = server.uploads().iter().map(|upload| upload.end).collect();
    assert_eq!(ends, vec![BodyEnd::CutOff]);
}

/// `CreateNew` stages here: the shortened body never reaches the name, and its
/// temp goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shortened_create_new_leaves_neither_the_name_nor_its_temp() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::Keeps(10));

    let failed = volume
        .write_from_stream(
            &path,
            WriteMode::CreateNew,
            StreamLength::Unknown,
            pieces(&pattern(1_000), 100),
            &|_| ControlFlow::Continue(()),
        )
        .await;

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_eq!(server.nodes(), Vec::<String>::new());
    assert_eq!(
        server.requests("MOVE"),
        1,
        "the question about `Overwrite` alone (`new_file.rs`)"
    );
}

/// What one connection showed isn't held against the next: a reconnect asks
/// the server afresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_asks_the_server_afresh() {
    let (server, volume, path) = on_the_tree().await;
    server.lengthless_puts(LengthlessPuts::Refuses("411 Length Required"));
    let refused = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(10), 10)).await;
    assert!(refused.is_err());
    assert!(!volume.supports_unknown_length_writes());

    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("the server is right there");

    assert!(volume.supports_unknown_length_writes());

    // A lone strike is forgotten too, so the next one is the first again.
    for _ in 0..2 {
        server.lengthless_puts(LengthlessPuts::Refuses("400 Bad Request"));
        let refused = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(10), 10)).await;
        assert!(refused.is_err());
        assert!(volume.supports_unknown_length_writes());
        volume.simulate_session_loss().await;
        volume.attempt_reconnect().await.expect("the server is right there");
    }
}

// ── Nextcloud's chunked upload ───────────────────────────────────────

const NEXTCLOUD_TARGET: &str = "/remote.php/dav/files/test_user_1/notes.txt";
const UPLOADS: &str = "/remote.php/dav/uploads/test_user_1";
const CHUNK: usize = 1_000;

async fn on_a_nextcloud() -> (Arc<FakeDav>, WebdavVolume, cmdr_fs::app_path::AppPathBuf) {
    let server = Arc::new(FakeDav::start().await);
    let volume = server.connected_as_nextcloud().await;
    assert!(volume.takes_chunked_uploads().await);
    volume.set_upload_chunk_size(CHUNK as u64);
    volume.set_upload_read_ahead(0);
    let path = at(&volume, "notes.txt");
    (server, volume, path)
}

/// Neither the target nor an uploads collection is there.
fn assert_nothing_left(server: &FakeDav) {
    assert_eq!(server.stored(NEXTCLOUD_TARGET), None);
    assert_eq!(server.keys_under(UPLOADS), Vec::<String>::new());
}

/// Chunk after chunk until the source ends, whether that's inside a chunk or
/// exactly on its boundary (❌ no empty chunk after it), each with no length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nextcloud_gets_an_unknown_length_in_chunks_to_the_sources_end() {
    for (len, expected) in [
        (1, vec![1]),
        (CHUNK, vec![CHUNK]),
        (CHUNK + 1, vec![CHUNK, 1]),
        (3 * CHUNK, vec![CHUNK, CHUNK, CHUNK]),
        (3 * CHUNK + 7, vec![CHUNK, CHUNK, CHUNK, 7]),
    ] {
        let (server, volume, path) = on_a_nextcloud().await;
        let bytes = pattern(len);

        let written = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333))
            .await
            .unwrap_or_else(|e| panic!("length {len}: {e:?}"));

        assert_eq!(written.bytes, len as u64);
        assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes), "length {len}");
        assert_eq!(server.keys_under(UPLOADS), Vec::<String>::new());
        let uploads = server.uploads();
        let sizes: Vec<_> = uploads.iter().map(|upload| upload.bytes.len()).collect();
        assert_eq!(sizes, expected, "length {len}");
        assert!(uploads.iter().all(|upload| upload.declared.is_none()));
    }
}

/// An empty source has no chunk to assemble, so it's one plain empty `PUT`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nextcloud_gets_an_empty_source_as_an_empty_put() {
    let (server, volume, path) = on_a_nextcloud().await;
    // The connect sends one of its own: it's how it asks about signing in.
    let asked_before = server.requests("MKCOL");

    let written = write(&volume, &path, StreamLength::Unknown, scripted([])).await;

    assert_eq!(written.expect("lands").bytes, 0);
    assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(Vec::new()));
    assert_eq!(server.requests("MKCOL"), asked_before);
    assert_eq!(server.uploads()[0].declared, Some(0));
}

/// A chunk refused for its length, and a chunk kept short that only the
/// assembled file's length gives away: both drop the whole upload, and the
/// file with its length still goes up in chunks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nextcloud_behind_a_proxy_that_needs_lengths_is_found_out() {
    for (wrong, settles_it) in [
        (LengthlessPuts::Refuses("411 Length Required"), true),
        (LengthlessPuts::Refuses("400 Bad Request"), false),
        (LengthlessPuts::Keeps(0), true),
        (LengthlessPuts::Keeps(CHUNK - 1), true),
    ] {
        let (server, volume, path) = on_a_nextcloud().await;
        server.lengthless_puts(wrong);
        let bytes = pattern(2 * CHUNK + 5);

        let failed = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333)).await;

        assert!(
            matches!(failed, Err(VolumeError::LengthRequired(_))),
            "{wrong:?}: {failed:?}"
        );
        assert_nothing_left(&server);
        assert_eq!(volume.supports_unknown_length_writes(), !settles_it, "{wrong:?}");

        let length = StreamLength::Known(bytes.len() as u64);
        write(&volume, &path, length, pieces(&bytes, 333)).await.expect("lands");
        assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes), "{wrong:?}");
    }
}

/// A Nextcloud on S3 whose hand-off loses the body of a chunk without a length
/// takes each empty chunk, and refuses only to put them together (500, over S3's
/// `EntityTooSmall`; watched on `nextcloud:35.0.3-apache` with VersityGW,
/// 2026-12-22). That refusal is about the length like a chunk's own, so the file
/// goes again with it, and lands. (It lists no lengths here, or the look at the
/// first chunk would have ended it.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nextcloud_that_cant_assemble_chunks_without_lengths_is_found_out() {
    let (server, volume, path) = on_a_nextcloud().await;
    server.lengthless_puts(LengthlessPuts::Keeps(0));
    server.refuse_to_assemble_empty_chunks("500 Internal Server Error");
    server.listings(Listings::WithoutLengths);
    let bytes = pattern(2 * CHUNK + 5);

    let failed = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333)).await;

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_eq!(server.requests("MOVE"), 1);
    assert_nothing_left(&server);

    let length = StreamLength::Known(bytes.len() as u64);
    write(&volume, &path, length, pieces(&bytes, 333)).await.expect("lands");
    assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes));
}

/// A Nextcloud that won't start a chunked upload still takes a small file as one
/// `PUT`, which is what the file is once its length is known. One that refuses
/// over the account stays the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nextcloud_that_wont_start_a_chunked_upload_gets_a_small_file_with_its_length() {
    let (server, volume, path) = on_a_nextcloud().await;
    let bytes = pattern(10);
    server.refuse_uploads_collections("403 Forbidden");
    let failed = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333)).await;
    assert!(
        matches!(failed, Err(VolumeError::PermissionDenied { .. })),
        "{failed:?}"
    );

    server.refuse_uploads_collections("500 Internal Server Error");
    let failed = write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333)).await;
    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");

    let length = StreamLength::Known(bytes.len() as u64);
    write(&volume, &path, length, pieces(&bytes, 333)).await.expect("lands");
    assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes));
}

/// ❗ The first chunk is looked at as soon as it's up, so a hand-off that loses
/// contents costs one chunk and ❌ not the whole file: no second one goes out, the
/// collection is gone, and the file is asked for with its length. Whichever way
/// the server names a chunk in its collection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_chunk_that_arrived_empty_or_short_ends_the_upload_there() {
    for listings in [Listings::Whole, Listings::NumberedParts] {
        for kept in [0, CHUNK - 1] {
            let what = format!("{listings:?}, keeps {kept}");
            let (server, volume, path) = on_a_nextcloud().await;
            server.listings(listings);
            server.lengthless_puts(LengthlessPuts::Keeps(kept));

            let failed = write(&volume, &path, StreamLength::Unknown, pieces(&pattern(3 * CHUNK), 333)).await;

            assert!(
                matches!(failed, Err(VolumeError::LengthRequired(_))),
                "{what}: {failed:?}"
            );
            assert_eq!(server.uploads().len(), 1, "{what}: no second chunk");
            assert_eq!(server.requests("MOVE"), 0, "{what}");
            assert_nothing_left(&server);
            assert!(!volume.supports_unknown_length_writes(), "{what}: it settles it");
        }
    }
}

/// A whole first chunk costs one question however many follow, and a file of one
/// chunk costs none: the only other question is the one at the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_chunk_is_asked_about_once_and_only_when_a_second_follows() {
    for listings in [Listings::Whole, Listings::NumberedParts] {
        for (len, questions) in [(CHUNK, 1), (CHUNK + 1, 2), (4 * CHUNK, 2)] {
            let (server, volume, path) = on_a_nextcloud().await;
            server.listings(listings);
            let asked_before = server.requests("PROPFIND");
            let bytes = pattern(len);

            write(&volume, &path, StreamLength::Unknown, pieces(&bytes, 333))
                .await
                .unwrap_or_else(|e| panic!("{listings:?}, length {len}: {e:?}"));

            assert_eq!(
                server.stored(NEXTCLOUD_TARGET),
                Some(bytes),
                "{listings:?}, length {len}"
            );
            assert_eq!(
                server.requests("PROPFIND") - asked_before,
                questions,
                "{listings:?}, length {len}"
            );
        }
    }
}

/// A file of known length is cut up without a question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunks_of_a_known_length_are_never_asked_about() {
    let (server, volume, path) = on_a_nextcloud().await;
    let bytes = pattern(3 * CHUNK);
    let asked_before = server.requests("PROPFIND");
    let length = StreamLength::Known(bytes.len() as u64);

    write(&volume, &path, length, pieces(&bytes, 333)).await.expect("lands");

    assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes));
    assert_eq!(server.requests("PROPFIND"), asked_before);
}

/// No length to read isn't a verdict: the upload carries on, and the look at the
/// whole file decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_chunk_nothing_can_be_read_about_carries_on() {
    for listings in [
        Listings::WithoutLengths,
        Listings::Refused("404 Not Found"),
        Listings::Refused("500 Internal Server Error"),
        Listings::Dropped,
    ] {
        let (server, volume, path) = on_a_nextcloud().await;
        server.listings(listings);
        let bytes = pattern(2 * CHUNK + 5);
        // The server lists as it should again by the time the file is assembled.
        let source = {
            let server = Arc::clone(&server);
            scripted([
                Step::Piece(bytes[..CHUNK].to_vec()),
                Step::Piece(bytes[CHUNK..2 * CHUNK].to_vec()),
                Step::Do(Box::new(move || server.listings(Listings::Whole))),
                Step::Piece(bytes[2 * CHUNK..].to_vec()),
            ])
        };

        write(&volume, &path, StreamLength::Unknown, source)
            .await
            .unwrap_or_else(|e| panic!("{listings:?}: {e:?}"));

        assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(bytes), "{listings:?}");
        assert!(volume.supports_unknown_length_writes(), "{listings:?}");
    }
}

/// ❗ A whole first chunk vouches for itself alone: a later one cut short is still
/// caught by the length of the assembled file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_chunk_cut_short_is_caught_at_the_end() {
    let (server, volume, path) = on_a_nextcloud().await;
    let source = {
        let server = Arc::clone(&server);
        scripted([
            Step::Piece(pattern(CHUNK)),
            // Asked for once the first chunk is up.
            Step::Do(Box::new(move || server.lengthless_puts(LengthlessPuts::Keeps(10)))),
            Step::Piece(pattern(CHUNK)),
        ])
    };

    let failed = write(&volume, &path, StreamLength::Unknown, source).await;

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_eq!(server.requests("MOVE"), 1, "it got as far as assembling");
    assert_nothing_left(&server);
}

/// A Cancel while the server keeps the first chunk's length to itself is heard,
/// though no body is on its way to carry it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_over_the_first_chunks_length_leaves_nothing() {
    let (server, volume, path) = on_a_nextcloud().await;
    server.listings(Listings::Held);
    let asked_before = server.requests("PROPFIND");

    let cancelled = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            pieces(&pattern(2 * CHUNK), 333),
            &|_| {
                if server.requests("PROPFIND") > asked_before {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await;

    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
    assert_eq!(server.uploads().len(), 1, "no second chunk");
    assert_nothing_left(&server);
}

/// A chunk refused while the source keeps its next piece waiting ends the
/// upload there and then: ❌ never once the source gets around to it, which
/// the refused body, still holding the source, would otherwise wait for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chunk_refused_over_a_waiting_source_ends_at_once() {
    let (server, volume, path) = on_a_nextcloud().await;
    server.lengthless_puts(LengthlessPuts::RefusesAndStaysOpen);
    let source = scripted([Step::Piece(pattern(10)), Step::Piece(pattern(10)), Step::Hang]);

    let failed = tokio::time::timeout(
        Duration::from_secs(5),
        write(&volume, &path, StreamLength::Unknown, source),
    )
    .await
    .expect("the refusal is the answer, whatever the source is up to");

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_nothing_left(&server);
}

/// A source that fails past the first chunk drops the whole upload: ❌ the
/// chunks already up are never assembled into a prefix.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_fails_between_chunks_leaves_nothing_on_a_nextcloud() {
    for past_the_boundary in [0, 10] {
        let (server, volume, path) = on_a_nextcloud().await;
        let mut steps = vec![Step::Piece(pattern(CHUNK))];
        if past_the_boundary > 0 {
            steps.push(Step::Piece(pattern(past_the_boundary)));
        }
        steps.push(Step::Fail);

        let failed = write(&volume, &path, StreamLength::Unknown, scripted(steps)).await;

        assert!(matches!(failed, Err(VolumeError::ArchiveDamaged(_))), "{failed:?}");
        assert_nothing_left(&server);
        assert_eq!(server.requests("MOVE"), 0);
        assert!(volume.supports_unknown_length_writes());
    }
}

/// A Cancel while the source keeps the next chunk waiting is heard, though no
/// request is open to carry it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_between_chunks_leaves_nothing_on_a_nextcloud() {
    let (server, volume, path) = on_a_nextcloud().await;
    let source = scripted([Step::Piece(pattern(CHUNK)), Step::Hang]);

    let cancelled = volume
        .write_from_stream(
            &path,
            WriteMode::CreateOrReplace,
            StreamLength::Unknown,
            source,
            &|sent| {
                if sent.bytes_written >= CHUNK as u64 && server.uploads().len() == 1 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
        )
        .await;

    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
    assert_nothing_left(&server);
}

/// More than the most chunks an upload may have needs longer chunks, which
/// takes the length. ❗ That's this file's size, not the server's ways: it still
/// takes the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_past_the_chunk_limit_needs_its_length_and_the_next_one_doesnt() {
    let (server, volume, path) = on_a_nextcloud().await;
    volume.set_upload_chunk_limit(3);

    let failed = write(
        &volume,
        &path,
        StreamLength::Unknown,
        pieces(&pattern(3 * CHUNK + 1), 333),
    )
    .await;

    assert!(matches!(failed, Err(VolumeError::LengthRequired(_))), "{failed:?}");
    assert_nothing_left(&server);
    assert!(volume.supports_unknown_length_writes());
    let whole = pattern(3 * CHUNK);
    write(&volume, &path, StreamLength::Unknown, pieces(&whole, 333))
        .await
        .expect("exactly the limit fits");
    assert_eq!(server.stored(NEXTCLOUD_TARGET), Some(whole));
}
