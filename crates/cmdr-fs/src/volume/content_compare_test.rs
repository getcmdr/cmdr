use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::content_compare::{CompareSide, ContentVerdict, compare_files, shares_one_pipe};
use super::{BackendKind, StreamLength, Volume};
use crate::rt::Runtime;

mod scripted;
use scripted::{ReadScript, ScriptedVolume, Seen, path};

fn runtime() -> Runtime {
    tokio::runtime::Handle::current()
}

const TEXT: &[u8] = b"the quick brown fox jumps over the lazy dog";

/// Compares `/a` on `left` with `/b` on `right`; the answer and the bytes reported.
async fn compare(
    left: &Arc<ScriptedVolume>,
    right: &Arc<ScriptedVolume>,
    expected: Option<u64>,
) -> (Option<ContentVerdict>, u64) {
    compare_cancelling(left, right, expected, &CancellationToken::new()).await
}

async fn compare_cancelling(
    left: &Arc<ScriptedVolume>,
    right: &Arc<ScriptedVolume>,
    expected: Option<u64>,
    cancel: &CancellationToken,
) -> (Option<ContentVerdict>, u64) {
    let reported = AtomicU64::new(0);
    let on_bytes = |bytes: u64| {
        reported.fetch_add(bytes, Ordering::SeqCst);
    };
    let left: Arc<dyn Volume> = Arc::clone(left) as Arc<dyn Volume>;
    let right: Arc<dyn Volume> = Arc::clone(right) as Arc<dyn Volume>;
    let verdict = compare_files(
        (&left, &path("/a")),
        (&right, &path("/b")),
        expected,
        &runtime(),
        cancel,
        &on_bytes,
    )
    .await;
    (verdict, reported.load(Ordering::SeqCst))
}

fn side(at: &str, bytes: &[u8], chunks: &[usize]) -> Arc<ScriptedVolume> {
    ScriptedVolume::new()
        .file(at, bytes)
        .read(
            at,
            ReadScript {
                chunks: chunks.to_vec(),
                ..ReadScript::default()
            },
        )
        .shared()
}

fn silent(at: &str) -> Arc<ScriptedVolume> {
    ScriptedVolume::new()
        .file(at, TEXT)
        .read(
            at,
            ReadScript {
                silent: true,
                ..ReadScript::default()
            },
        )
        .shared()
}

fn size() -> Option<u64> {
    Some(TEXT.len() as u64)
}

#[tokio::test]
async fn the_same_bytes_in_differently_sized_chunks_are_the_same() {
    let left = side("/a", TEXT, &[3]);
    let right = side("/b", TEXT, &[7, 1, 16]);

    let (verdict, reported) = compare(&left, &right, size()).await;

    assert_eq!(verdict, Some(ContentVerdict::Same));
    assert_eq!(reported, TEXT.len() as u64, "every byte compared once");
}

#[tokio::test]
async fn without_an_expected_size_the_bytes_still_decide() {
    let left = side("/a", TEXT, &[5]);
    let right = side("/b", TEXT, &[9]);

    assert_eq!(compare(&left, &right, None).await.0, Some(ContentVerdict::Same));
}

#[tokio::test]
async fn one_differing_byte_at_the_start_middle_or_end_differs() {
    for at in [0, TEXT.len() / 2, TEXT.len() - 1] {
        let mut changed = TEXT.to_vec();
        changed[at] ^= 0x20;
        let left = side("/a", TEXT, &[5]);
        let right = side("/b", &changed, &[4]);

        let (verdict, reported) = compare(&left, &right, size()).await;

        assert_eq!(verdict, Some(ContentVerdict::Differs), "byte {at}");
        assert!(
            reported <= at as u64,
            "stops at the first difference ({at}: {reported})"
        );
    }
}

#[tokio::test]
async fn a_declared_length_other_than_the_expected_size_differs_without_reading() {
    let left = side("/a", TEXT, &[]);
    let right = ScriptedVolume::new()
        .file("/b", TEXT)
        .read(
            "/b",
            ReadScript {
                declares: Some(StreamLength::Known(TEXT.len() as u64 + 1)),
                ..ReadScript::default()
            },
        )
        .shared();

    let (verdict, reported) = compare(&left, &right, size()).await;

    assert_eq!(verdict, Some(ContentVerdict::Differs));
    assert_eq!(reported, 0);
    assert_eq!(left.seen.chunks_read.load(Ordering::SeqCst), 0);
    assert_eq!(right.seen.chunks_read.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn two_declared_lengths_that_disagree_differ_without_reading_when_no_size_was_expected() {
    let left = side("/a", TEXT, &[]);
    let right = side("/b", &TEXT[..10], &[]);

    let (verdict, _) = compare(&left, &right, None).await;

    assert_eq!(verdict, Some(ContentVerdict::Differs));
    assert_eq!(left.seen.chunks_read.load(Ordering::SeqCst), 0);
    assert_eq!(right.seen.chunks_read.load(Ordering::SeqCst), 0);
}

/// The file shrank after it was listed: it ends while the other still has bytes.
#[tokio::test]
async fn a_stream_that_ends_early_differs() {
    let left = side("/a", TEXT, &[8]);
    let right = ScriptedVolume::new()
        .file("/b", &TEXT[..10])
        .read(
            "/b",
            ReadScript {
                declares: Some(StreamLength::Unknown),
                chunks: vec![4],
                ..ReadScript::default()
            },
        )
        .shared();

    assert_eq!(compare(&left, &right, size()).await.0, Some(ContentVerdict::Differs));
}

/// Both reads stop at the same byte, short of the length both declared (a
/// backend capping its reads): what was compared matches, but the rest was
/// never read, so it can't vouch for the files.
#[tokio::test]
async fn two_streams_that_end_together_short_of_their_declared_length_are_unreadable() {
    let short = |at: &str| {
        ScriptedVolume::new()
            .file(at, &TEXT[..10])
            .read(
                at,
                ReadScript {
                    declares: Some(StreamLength::Known(TEXT.len() as u64)),
                    chunks: vec![4],
                    ..ReadScript::default()
                },
            )
            .shared()
    };

    assert_eq!(
        compare(&short("/a"), &short("/b"), size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Left))
    );
}

/// The same in turns: two windows that end together short of the size the
/// caller expected aren't "the same file".
#[tokio::test]
async fn two_turns_that_end_short_of_the_expected_size_are_unreadable() {
    let phone = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .file("/a", &TEXT[..10])
        .file("/b", &TEXT[..10])
        .shared();

    assert_eq!(
        compare(&phone, &phone, size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Left))
    );
    assert_eq!(compare(&phone, &phone, Some(10)).await.0, Some(ContentVerdict::Same));
}

#[tokio::test]
async fn a_side_that_cant_be_read_is_unreadable_never_differs() {
    let left = side("/a", TEXT, &[]);
    let missing = ScriptedVolume::new().shared();
    assert_eq!(
        compare(&left, &missing, size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Right))
    );

    let failing = ScriptedVolume::new()
        .file("/a", TEXT)
        .read(
            "/a",
            ReadScript {
                chunks: vec![10],
                fail_after: Some(20),
                ..ReadScript::default()
            },
        )
        .shared();
    let right = side("/b", TEXT, &[10]);
    let (verdict, reported) = compare(&failing, &right, size()).await;
    assert_eq!(verdict, Some(ContentVerdict::Unreadable(CompareSide::Left)));
    assert_eq!(reported, 20);
}

#[tokio::test(start_paused = true)]
async fn a_read_that_goes_silent_is_unreadable_after_the_stall_limit() {
    let left = side("/a", TEXT, &[]);
    let right = silent("/b");

    assert_eq!(
        compare(&left, &right, size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Right))
    );
}

#[tokio::test]
async fn two_files_expected_empty_are_the_same_without_opening_either() {
    let left = side("/a", b"", &[]);
    let right = side("/b", b"", &[]);

    assert_eq!(compare(&left, &right, Some(0)).await.0, Some(ContentVerdict::Same));
    assert_eq!(left.seen.streams_opened.load(Ordering::SeqCst), 0);
    assert_eq!(right.seen.streams_opened.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn cancel_answers_nothing() {
    let left = side("/a", TEXT, &[]);
    let right = silent("/b");
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    drop(runtime().spawn(async move {
        // allowed-test-sleep: the canceller's head start is the subject: the cancel must land mid-comparison (a silent stream never ends on its own)
        crate::rt::time::sleep(Duration::from_secs(1)).await;
        canceller.cancel();
    }));

    assert_eq!(compare_cancelling(&left, &right, size(), &cancel).await.0, None);
    assert_eq!(
        compare_cancelling(&left, &left, size(), &cancel).await.0,
        None,
        "already cancelled"
    );
}

/// Stopping at a difference lets go of both streams (MTP's session) rather than
/// leaving them for the drop.
#[tokio::test]
async fn a_comparison_that_stops_early_releases_both_streams() {
    let big = vec![7u8; 64 * 1024];
    let mut other = big.clone();
    other[0] = 8;
    let left = side("/a", &big, &[16]);
    let right = side("/b", &other, &[16]);

    assert_eq!(
        compare(&left, &right, Some(big.len() as u64)).await.0,
        Some(ContentVerdict::Differs)
    );
    crate::testing::wait_until_async(Duration::from_secs(5), "both streams released", || {
        left.seen.streams_released.load(Ordering::SeqCst) == 1
            && right.seen.streams_released.load(Ordering::SeqCst) == 1
    })
    .await;
}

// ---------------------------------------------------------------------------
// One pipe: the two sides read in turns
// ---------------------------------------------------------------------------

#[test]
fn a_single_pipe_volume_shares_its_pipe_with_itself_and_its_own_kind_only() {
    let phone: Arc<dyn Volume> = ScriptedVolume::new().single_pipe(BackendKind::Mtp).shared();
    let other_storage: Arc<dyn Volume> = ScriptedVolume::new().single_pipe(BackendKind::Mtp).shared();
    let disk: Arc<dyn Volume> = ScriptedVolume::new().shared();
    let other_disk: Arc<dyn Volume> = ScriptedVolume::new().shared();

    assert!(shares_one_pipe(&*phone, &*phone));
    assert!(shares_one_pipe(&*phone, &*other_storage));
    assert!(!shares_one_pipe(&*phone, &*disk), "a phone and the disk share no pipe");
    assert!(!shares_one_pipe(&*disk, &*other_disk), "neither is serial");
    assert!(!shares_one_pipe(&*disk, &*disk), "one disk reads two files at once");
}

/// Both sides on one phone: one positioned read at a time, never a stream.
#[tokio::test]
async fn two_files_on_one_phone_are_read_in_turns_one_read_at_a_time() {
    let big: Vec<u8> = (0..(9 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let phone = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .file("/a", &big)
        .file("/b", &big)
        .shared();

    let (verdict, reported) = compare(&phone, &phone, Some(big.len() as u64)).await;

    assert_eq!(verdict, Some(ContentVerdict::Same));
    assert_eq!(reported, big.len() as u64);
    assert_eq!(
        phone.seen.most_live.load(Ordering::SeqCst),
        1,
        "never two reads at once"
    );
    assert_eq!(
        phone.seen.streams_opened.load(Ordering::SeqCst),
        0,
        "no stream left open between turns"
    );
    let log = phone.range_log.lock().expect("the log").clone();
    let offsets: Vec<u64> = log.iter().map(|(offset, _)| *offset).collect();
    let window = 4 * 1024 * 1024;
    assert_eq!(
        offsets,
        [0, 0, window, window, 2 * window, 2 * window],
        "a window of each side, in turn"
    );
}

#[tokio::test]
async fn two_storages_of_one_phone_read_in_turns_and_find_a_difference() {
    let seen = Arc::new(Seen::default());
    let mut changed = TEXT.to_vec();
    changed[30] = b'!';
    let internal = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .sharing(&seen)
        .file("/a", TEXT)
        .shared();
    let card = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .sharing(&seen)
        .file("/b", &changed)
        .shared();

    assert_eq!(compare(&internal, &card, size()).await.0, Some(ContentVerdict::Differs));
    assert_eq!(seen.most_live.load(Ordering::SeqCst), 1);
}

/// A backend with no positioned read (an archive) reads each turn as a stream
/// from its offset, let go before the other side's turn.
#[tokio::test]
async fn turns_fall_back_to_a_stream_from_the_offset_and_let_it_go() {
    let big: Vec<u8> = (0..(5 * 1024 * 1024)).map(|i| (i % 13) as u8).collect();
    let archive = ScriptedVolume::new()
        .single_pipe(BackendKind::Archive)
        .without_ranges()
        .file("/a", &big)
        .file("/b", &big)
        .read(
            "/a",
            ReadScript {
                chunks: vec![1024 * 1024 + 7],
                ..ReadScript::default()
            },
        )
        .shared();

    let (verdict, reported) = compare(&archive, &archive, Some(big.len() as u64)).await;

    assert_eq!(verdict, Some(ContentVerdict::Same));
    assert_eq!(reported, big.len() as u64);
    assert_eq!(archive.seen.most_live.load(Ordering::SeqCst), 1);
    assert_eq!(archive.seen.live.load(Ordering::SeqCst), 0, "every stream let go");
}

#[tokio::test]
async fn a_turn_that_fails_is_unreadable_on_its_side() {
    let phone = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .file("/a", TEXT)
        .shared();

    assert_eq!(
        compare(&phone, &phone, size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Right))
    );
}

#[tokio::test]
async fn neither_a_positioned_read_nor_an_offset_stream_still_reads_a_small_file_in_one_turn() {
    let local_like = ScriptedVolume::new()
        .single_pipe(BackendKind::Local)
        .without_ranges()
        .without_offsets()
        .file("/a", TEXT)
        .file("/b", TEXT)
        .shared();

    assert_eq!(
        compare(&local_like, &local_like, size()).await.0,
        Some(ContentVerdict::Same)
    );
}

#[tokio::test(start_paused = true)]
async fn a_silent_turn_is_unreadable_after_the_stall_limit_and_cancel_stops_one() {
    let phone = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .file("/a", TEXT)
        .file("/b", TEXT)
        .read(
            "/b",
            ReadScript {
                silent: true,
                ..ReadScript::default()
            },
        )
        .shared();
    assert_eq!(
        compare(&phone, &phone, size()).await.0,
        Some(ContentVerdict::Unreadable(CompareSide::Right))
    );

    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    drop(runtime().spawn(async move {
        // allowed-test-sleep: the cancel must land while the silent turn is waited on
        crate::rt::time::sleep(Duration::from_secs(1)).await;
        canceller.cancel();
    }));
    assert_eq!(compare_cancelling(&phone, &phone, size(), &cancel).await.0, None);
}

#[tokio::test]
async fn a_phone_facing_the_disk_reads_both_at_once() {
    let phone = ScriptedVolume::new()
        .single_pipe(BackendKind::Mtp)
        .file("/a", TEXT)
        .shared();
    let disk = ScriptedVolume::new()
        .backend(BackendKind::Local)
        .file("/b", TEXT)
        .shared();

    assert_eq!(compare(&phone, &disk, size()).await.0, Some(ContentVerdict::Same));
    assert_eq!(
        phone.seen.range_reads.load(Ordering::SeqCst),
        0,
        "streamed, not in turns"
    );
    assert_eq!(phone.seen.streams_opened.load(Ordering::SeqCst), 1);
}
