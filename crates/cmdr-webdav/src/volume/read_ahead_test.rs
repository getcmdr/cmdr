//! A small source of unknown length is a small file: read to its end before a
//! request goes out, it's one `PUT` with a length, on every server. One past the
//! limit goes the way `unknown_length_test.rs` is about, byte for byte.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{StreamLength, Volume, VolumeError, VolumeReadStream, WriteMode};

use super::WebdavVolume;
use super::fake_dav::FakeDav;
use super::fake_uploads::{BodyEnd, LengthlessPuts};
use super::read_ahead::{READ_AHEAD, read_ahead};
use super::testing::at;
use super::unknown_length_test::{Step, pattern, pieces, scripted, write};

const LIMIT: usize = READ_AHEAD as usize;

/// A server, a volume on it, and a file to write with where the fake keeps it.
struct Setup {
    server: Arc<FakeDav>,
    volume: WebdavVolume,
    path: AppPathBuf,
    target: &'static str,
}

impl Setup {
    async fn plain() -> Self {
        let server = Arc::new(FakeDav::start().await);
        let (volume, _) = server.connected().await;
        let path = at(&volume, "tree/notes.txt");
        Self {
            server,
            volume,
            path,
            target: "/dav/tree/notes.txt",
        }
    }

    async fn nextcloud() -> Self {
        let server = Arc::new(FakeDav::start().await);
        let volume = server.connected_as_nextcloud().await;
        assert!(volume.takes_chunked_uploads().await);
        let path = at(&volume, "notes.txt");
        Self {
            server,
            volume,
            path,
            target: "/remote.php/dav/files/test_user_1/notes.txt",
        }
    }

    async fn both() -> [Self; 2] {
        [Self::plain().await, Self::nextcloud().await]
    }

    /// What the server was asked since the first `before` requests.
    fn asked_since(&self, before: usize) -> Vec<String> {
        self.server.methods().split_off(before)
    }
}

/// One `PUT` with its length and nothing else, up to exactly the limit, whatever
/// the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_ends_within_the_limit_is_one_put_with_its_length() {
    for len in [0, 1, 2_000, LIMIT - 1, LIMIT] {
        for setup in Setup::both().await {
            let what = format!("length {len}, {}", setup.target);
            let bytes = pattern(len);
            let before = setup.server.methods().len();

            let written = write(
                &setup.volume,
                &setup.path,
                StreamLength::Unknown,
                pieces(&bytes, 70_001),
            )
            .await
            .unwrap_or_else(|e| panic!("{what}: {e:?}"));

            assert_eq!(written.bytes, len as u64, "{what}");
            assert_eq!(setup.asked_since(before), ["PUT"], "{what}");
            let uploads = setup.server.uploads();
            assert_eq!(
                (uploads[0].declared, uploads[0].end),
                (Some(len), BodyEnd::Clean),
                "{what}"
            );
            assert_eq!(setup.server.stored(setup.target), Some(bytes), "{what}");
        }
    }
}

/// One byte more goes up as a file of unknown length, starting with the bytes
/// already read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_one_byte_past_the_limit_goes_up_without_a_length_and_whole() {
    let bytes = pattern(LIMIT + 1);
    for (setup, expected) in Setup::both().await.into_iter().zip([
        ["PUT", "PROPFIND"].as_slice(),
        ["MKCOL", "PUT", "MOVE", "PROPFIND"].as_slice(),
    ]) {
        let before = setup.server.methods().len();

        let written = write(
            &setup.volume,
            &setup.path,
            StreamLength::Unknown,
            pieces(&bytes, 70_001),
        )
        .await
        .unwrap_or_else(|e| panic!("{}: {e:?}", setup.target));

        assert_eq!(written.bytes, bytes.len() as u64);
        assert_eq!(setup.asked_since(before), expected);
        assert_eq!(setup.server.uploads()[0].declared, None);
        assert_eq!(
            setup.server.stored(setup.target),
            Some(bytes.clone()),
            "{}",
            setup.target
        );
    }
}

/// A source that fails while it's read ahead fails the write, and the server
/// never hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_fails_while_read_ahead_sends_nothing() {
    for setup in Setup::both().await {
        let before = setup.server.methods().len();
        let source = scripted([Step::Piece(pattern(2_000)), Step::Fail]);

        let failed = write(&setup.volume, &setup.path, StreamLength::Unknown, source).await;

        assert!(matches!(failed, Err(VolumeError::ArchiveDamaged(_))), "{failed:?}");
        assert_eq!(setup.asked_since(before), Vec::<String>::new());
        assert!(setup.volume.supports_unknown_length_writes());
    }
}

/// A Cancel while the source keeps the next piece waiting is heard, though no
/// request is open to carry it, and none ever is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_reading_ahead_sends_nothing() {
    for setup in Setup::both().await {
        let before = setup.server.methods().len();
        let reports = AtomicUsize::new(0);

        let cancelled = setup
            .volume
            .write_from_stream(
                &setup.path,
                WriteMode::CreateOrReplace,
                StreamLength::Unknown,
                scripted([Step::Piece(pattern(2_000)), Step::Hang]),
                &|progress| {
                    assert_eq!(progress.bytes_written, 0, "nothing is on its way yet");
                    // The second report, so the wait is on by then.
                    if reports.fetch_add(1, Ordering::SeqCst) == 0 {
                        ControlFlow::Continue(())
                    } else {
                        ControlFlow::Break(())
                    }
                },
            )
            .await;

        assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "{cancelled:?}");
        assert_eq!(setup.asked_since(before), Vec::<String>::new());
    }
}

/// A pause parks the source, so one that comes while reading ahead leaves no body
/// silent: the request goes out once the source goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_parked_while_reading_ahead_opens_no_request() {
    let setup = Setup::plain().await;
    let before = setup.server.methods().len();
    let (parked, go_on) = (Arc::new(AtomicUsize::new(0)), Arc::new(tokio::sync::Notify::new()));
    let source = {
        let parked = Arc::clone(&parked);
        scripted([
            Step::Piece(pattern(1_000)),
            Step::Do(Box::new(move || {
                parked.store(1, Ordering::SeqCst);
            })),
            Step::Until(Arc::clone(&go_on)),
            Step::Piece(pattern(1_000)),
        ])
    };
    let writing = {
        let (volume, path) = (setup.volume.twin(), setup.path.clone());
        tokio::spawn(async move { write(&volume, &path, StreamLength::Unknown, source).await })
    };
    wait_until_async(Duration::from_secs(5), "the source to be parked", || {
        parked.load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(setup.asked_since(before), Vec::<String>::new());

    go_on.notify_one();

    assert_eq!(writing.await.expect("no panic").expect("lands").bytes, 2_000);
    assert_eq!(setup.asked_since(before), ["PUT"]);
}

/// On a server that refuses uploads without a length, a small file lands at the
/// first try, and teaches the volume nothing about the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_small_source_lands_at_once_on_a_server_that_wants_lengths() {
    for setup in Setup::both().await {
        setup
            .server
            .lengthless_puts(LengthlessPuts::Refuses("411 Length Required"));
        let bytes = pattern(2_000);

        write(&setup.volume, &setup.path, StreamLength::Unknown, pieces(&bytes, 333))
            .await
            .expect("lands");

        assert_eq!(setup.server.stored(setup.target), Some(bytes.clone()));
        assert!(setup.volume.supports_unknown_length_writes(), "nothing was shown");

        // Once a bigger one has shown it, a small one that was already past the
        // engine's question lands all the same, and a big one is refused unsent.
        let big = pattern(LIMIT + 1);
        let refused = write(&setup.volume, &setup.path, StreamLength::Unknown, pieces(&big, 70_001)).await;
        assert!(matches!(refused, Err(VolumeError::LengthRequired(_))), "{refused:?}");
        assert!(!setup.volume.supports_unknown_length_writes());
        write(&setup.volume, &setup.path, StreamLength::Unknown, pieces(&bytes, 333))
            .await
            .expect("lands");
        let before = setup.server.methods().len();
        let refused = write(&setup.volume, &setup.path, StreamLength::Unknown, pieces(&big, 70_001)).await;
        assert!(matches!(refused, Err(VolumeError::LengthRequired(_))), "{refused:?}");
        assert_eq!(setup.asked_since(before), Vec::<String>::new());
    }
}

/// `CreateNew` stages a small one like any other, after one look at its name, and
/// asks nothing about it afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_small_create_new_is_one_put_and_one_move() {
    let setup = Setup::plain().await;
    // The folder's first new file asks about `Overwrite` too (`new_file.rs`).
    let first = at(&setup.volume, "tree/first.txt");
    setup.volume.create_file(&first, b"").await.expect("lands");
    let before = setup.server.methods().len();

    setup
        .volume
        .write_from_stream(
            &setup.path,
            WriteMode::CreateNew,
            StreamLength::Unknown,
            pieces(&pattern(2_000), 333),
            &|_| ControlFlow::Continue(()),
        )
        .await
        .expect("lands");

    assert_eq!(setup.asked_since(before), ["PROPFIND", "PUT", "MOVE"]);
    assert_eq!(setup.server.stored(setup.target), Some(pattern(2_000)));
}

/// A source with metadata of its own.
struct Dated(Box<dyn VolumeReadStream>);

const DATE: std::time::SystemTime = std::time::UNIX_EPOCH;

impl VolumeReadStream for Dated {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        self.0.next_chunk()
    }
    /// ❗ A claim nobody vouches for, which must not be taken for the length.
    fn total_size(&self) -> StreamLength {
        StreamLength::Known(7)
    }
    fn bytes_read(&self) -> u64 {
        self.0.bytes_read()
    }
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        Some(DATE)
    }
    fn metadata(&self, _wanted: MetadataClasses) -> CarriedMetadata {
        CarriedMetadata {
            created: Some(DATE),
            ..CarriedMetadata::default()
        }
    }
}

/// The stream handed back is the source: every byte once and in order, its own
/// dates, and a length only once it ended.
#[tokio::test]
async fn a_source_read_ahead_reads_as_itself() {
    let bytes = pattern(1_000);
    for (limit, length) in [
        (0, StreamLength::Unknown),
        (999, StreamLength::Unknown),
        (1_000, StreamLength::Known(1_000)),
        (5_000, StreamLength::Known(1_000)),
    ] {
        let source = Box::new(Dated(pieces(&bytes, 300)));
        let (found, mut read) = read_ahead(source, limit).await.expect("it reads");

        assert_eq!((found, read.total_size()), (length, length), "limit {limit}");
        assert_eq!(read.bytes_read(), 0, "limit {limit}");
        assert_eq!(read.modified_at(), Some(DATE));
        assert_eq!(read.metadata(MetadataClasses::CREATED).created, Some(DATE));
        let mut out = Vec::new();
        while let Some(piece) = read.next_chunk().await {
            out.extend(piece.expect("it reads"));
            assert_eq!(read.bytes_read(), out.len() as u64);
        }
        assert_eq!(out, bytes, "limit {limit}");
    }
}
