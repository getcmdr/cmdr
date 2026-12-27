//! The server knobs: each answers what its backend answers, and a plain double
//! keeps answering as a local store.

use crate::testing::app_path_of_wire;
use std::future::Future;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::Arc;

use crate::app_path;
use crate::app_path::AppPath;
use crate::metadata::{CarriedMetadata, MetadataClasses};
use crate::volume::conformance::assert_copy_within_matches_what_is_offered;
use crate::volume::{
    InMemoryVolume, ServerCopyProgress, StreamLength, Volume, VolumeError, VolumeReadStream, WriteMode,
};

async fn read(volume: &InMemoryVolume, path: &AppPath) -> Vec<u8> {
    let mut stream = volume.open_read_stream(path).await.expect("the file is there");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("an in-memory read"));
    }
    bytes
}

#[test]
fn a_plain_double_answers_as_a_local_store() {
    let plain = InMemoryVolume::new("plain");
    assert!(!plain.supports_atomic_replace_rename());
    assert!(!plain.supports_copy_within());
    assert!(plain.operations_are_local());
    assert_eq!(plain.max_concurrent_ops(), 32);
}

#[tokio::test]
async fn a_plain_double_writes_through_a_stage() {
    let plain = InMemoryVolume::new("plain");
    assert!(!plain.write_is_single_shot(StreamLength::Known(3)).await);
}

#[tokio::test]
async fn an_atomic_replace_double_replaces_a_file_in_one_forced_rename() {
    let volume = InMemoryVolume::new("share").with_atomic_replace_rename();
    assert!(volume.supports_atomic_replace_rename());
    volume.create_file(app_path!("/notes.txt"), b"OLD").await.unwrap();
    volume.create_file(app_path!("/notes.tmp"), b"NEW BYTES").await.unwrap();

    volume
        .rename(app_path!("/notes.tmp"), app_path!("/notes.txt"), true)
        .await
        .expect("a forced rename replaces the file");

    assert_eq!(read(&volume, app_path!("/notes.txt")).await, b"NEW BYTES");
    assert!(!volume.exists(app_path!("/notes.tmp")).await);
}

#[tokio::test]
async fn a_copy_within_double_copies_on_its_server_and_says_so() {
    let volume = InMemoryVolume::new("share").with_copy_within();
    assert!(volume.supports_copy_within());
    volume.create_file(app_path!("/notes.txt"), b"the notes").await.unwrap();

    assert_copy_within_matches_what_is_offered(
        &volume,
        &app_path_of_wire("/notes.txt"),
        &app_path_of_wire("/copy.txt"),
    )
    .await;
    let copied = volume
        .copy_within(app_path!("/notes.txt"), app_path!("/copy.txt"), &|_, _| {
            ControlFlow::Continue(())
        })
        .await
        .expect("the server copies");

    assert_eq!(copied, 9);
    assert_eq!(read(&volume, app_path!("/copy.txt")).await, b"the notes");
    assert_eq!(
        read(&volume, app_path!("/notes.txt")).await,
        b"the notes",
        "the source stays"
    );
    assert_eq!(volume.server_copies(), 2, "the conformance copy and this one");
}

#[tokio::test]
async fn a_plain_double_refuses_a_copy_within_as_not_offered() {
    let plain = InMemoryVolume::new("plain");
    plain.create_file(app_path!("/notes.txt"), b"the notes").await.unwrap();
    assert_copy_within_matches_what_is_offered(&plain, &app_path_of_wire("/notes.txt"), &app_path_of_wire("/copy.txt"))
        .await;
    assert!(!plain.exists(app_path!("/copy.txt")).await);
    assert_eq!(plain.server_copies(), 0);
}

/// `copy_within`'s contract: `to` is truncated if it exists, as a write's is.
#[tokio::test]
async fn a_copy_within_replaces_a_file_at_its_destination() {
    let volume = InMemoryVolume::new("share").with_copy_within();
    volume.create_file(app_path!("/notes.txt"), b"NEW").await.unwrap();
    volume
        .create_file(app_path!("/copy.txt"), b"a longer old file")
        .await
        .unwrap();

    volume
        .copy_within(app_path!("/notes.txt"), app_path!("/copy.txt"), &|_, _| {
            ControlFlow::Continue(())
        })
        .await
        .expect("the server copies over it");

    assert_eq!(read(&volume, app_path!("/copy.txt")).await, b"NEW");
}

#[tokio::test]
async fn a_copy_within_refuses_a_folder_and_a_missing_source() {
    let volume = InMemoryVolume::new("share").with_copy_within();
    volume.create_directory(app_path!("/album")).await.unwrap();
    let go_on = |_: u64, _: u64| ControlFlow::Continue(());

    assert!(matches!(
        volume
            .copy_within(app_path!("/album"), app_path!("/copy"), &go_on)
            .await,
        Err(VolumeError::IsADirectory(_))
    ));
    assert!(matches!(
        volume
            .copy_within(app_path!("/gone.txt"), app_path!("/copy.txt"), &go_on)
            .await,
        Err(VolumeError::NotFound(_))
    ));
    assert!(!volume.exists(app_path!("/copy")).await);
    assert!(!volume.exists(app_path!("/copy.txt")).await);
}

/// A cancel arrives as `Break`, and the copy leaves no partial behind.
#[tokio::test]
async fn a_cancelled_copy_within_leaves_its_destination_as_it_was() {
    let volume = InMemoryVolume::new("share").with_copy_within();
    volume.create_file(app_path!("/notes.txt"), b"NEW").await.unwrap();
    volume.create_file(app_path!("/kept.txt"), b"OLD").await.unwrap();
    let stop = |_: u64, _: u64| ControlFlow::Break(());

    let fresh = volume
        .copy_within(app_path!("/notes.txt"), app_path!("/copy.txt"), &stop)
        .await;
    let over = volume
        .copy_within(app_path!("/notes.txt"), app_path!("/kept.txt"), &stop)
        .await;

    assert!(matches!(fresh, Err(VolumeError::Cancelled(_))), "{fresh:?}");
    assert!(matches!(over, Err(VolumeError::Cancelled(_))), "{over:?}");
    assert!(!volume.exists(app_path!("/copy.txt")).await);
    assert_eq!(read(&volume, app_path!("/kept.txt")).await, b"OLD");
    assert_eq!(volume.server_copies(), 0);
}

struct Silent;

impl ServerCopyProgress for Silent {
    fn advanced(&self, _done: u64, _total: u64) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    fn checkpoint(&self) -> Pin<Box<dyn Future<Output = ControlFlow<()>> + Send + '_>> {
        Box::pin(async { ControlFlow::Continue(()) })
    }
}

/// The engine's one entry point copies from this very instance only: a copy
/// "on the server" of another volume's path copies the wrong file.
#[tokio::test]
async fn a_server_copy_runs_from_the_same_instance_only() {
    let volume = Arc::new(InMemoryVolume::new("share").with_copy_within());
    let other = InMemoryVolume::new("other share").with_copy_within();
    volume.create_file(app_path!("/notes.txt"), b"the notes").await.unwrap();
    other
        .create_file(app_path!("/notes.txt"), b"other notes")
        .await
        .unwrap();

    assert!(volume.may_copy_on_server_from(volume.as_ref()));
    assert!(!volume.may_copy_on_server_from(&other));
    let written = volume
        .copy_on_server(
            volume.as_ref(),
            app_path!("/notes.txt"),
            app_path!("/copy.txt"),
            WriteMode::CreateOrReplace,
            &Silent,
        )
        .await
        .expect("the server copies");
    let refused = volume
        .copy_on_server(
            &other,
            app_path!("/notes.txt"),
            app_path!("/other.txt"),
            WriteMode::CreateOrReplace,
            &Silent,
        )
        .await;

    assert_eq!(written.bytes, 9);
    assert!(matches!(refused, Err(VolumeError::NotSupported)), "{refused:?}");
    assert!(!volume.exists(app_path!("/other.txt")).await);
}

#[tokio::test]
async fn a_single_shot_double_says_so_for_a_known_length_only() {
    let volume = InMemoryVolume::new("share").with_single_shot_writes();
    assert!(volume.write_is_single_shot(StreamLength::Known(3)).await);
    assert!(!volume.write_is_single_shot(StreamLength::Unknown).await);
}

/// One chunk, then the read fails: a source that went away mid-file.
struct CutShort {
    chunk: Option<Vec<u8>>,
    total: u64,
}

impl VolumeReadStream for CutShort {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            Some(match self.chunk.take() {
                Some(chunk) => Ok(chunk),
                None => Err(VolumeError::IoError {
                    message: "the source went away".into(),
                    raw_os_error: None,
                }),
            })
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(self.total)
    }

    fn bytes_read(&self) -> u64 {
        0
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn metadata(&self, _wanted: MetadataClasses) -> CarriedMetadata {
        CarriedMetadata::default()
    }
}

/// ❗ A single-shot write opens nothing until its source has drained, so a source
/// that fails leaves nothing, even on a double that keeps a failed write's partial
/// (a disk's).
#[tokio::test]
async fn a_failed_single_shot_write_leaves_nothing_at_the_name() {
    let volume = InMemoryVolume::new("share")
        .with_single_shot_writes()
        .with_continuable_writes();
    let written = volume
        .write_from_stream(
            app_path!("/notes.txt"),
            WriteMode::CreateNew,
            StreamLength::Known(6),
            Box::new(CutShort {
                chunk: Some(b"NEW".to_vec()),
                total: 6,
            }),
            &|_| ControlFlow::Continue(()),
        )
        .await;

    assert!(matches!(written, Err(VolumeError::IoError { .. })), "{written:?}");
    assert!(!volume.exists(app_path!("/notes.txt")).await);
}

#[test]
fn a_remote_window_double_bounds_its_peer_at_its_window() {
    let phone = InMemoryVolume::new("phone").with_remote_window(1);
    let share = InMemoryVolume::new("share").with_remote_window(10);
    assert!(!phone.operations_are_local());
    assert_eq!(phone.max_concurrent_ops(), 1);
    assert!(!share.operations_are_local());
    assert_eq!(share.max_concurrent_ops(), 10);
}

#[test]
#[should_panic(expected = "a transport carries at least one operation")]
fn a_remote_window_of_zero_is_refused() {
    let _ = InMemoryVolume::new("share").with_remote_window(0);
}

#[tokio::test]
async fn an_object_store_double_renames_a_file_by_copy_then_delete() {
    let bucket = InMemoryVolume::new("bucket").with_object_store_renames();
    bucket.create_file(app_path!("/notes.txt"), b"NOTES").await.unwrap();
    bucket.create_directory(app_path!("/album")).await.unwrap();

    assert!(bucket.renames_can_copy());
    assert_eq!(
        bucket.rename_work(app_path!("/notes.txt")).await.unwrap(),
        crate::volume::RenameWork::OneCall
    );
    assert_eq!(
        bucket.rename_work(app_path!("/album")).await.unwrap(),
        crate::volume::RenameWork::CopyThenDelete
    );
    bucket
        .rename(app_path!("/notes.txt"), app_path!("/album/notes.txt"), false)
        .await
        .expect("a small object renames in one call");
    assert_eq!(read(&bucket, app_path!("/album/notes.txt")).await, b"NOTES");
    assert!(!bucket.exists(app_path!("/notes.txt")).await);
}

#[tokio::test]
async fn an_object_store_double_leaves_a_folder_rename_to_the_engine() {
    let bucket = InMemoryVolume::new("bucket").with_object_store_renames();
    bucket.create_directory(app_path!("/album")).await.unwrap();
    let renamed = bucket.rename(app_path!("/album"), app_path!("/photos"), false).await;
    assert!(matches!(renamed, Err(VolumeError::NotSupported)), "{renamed:?}");
    assert!(bucket.exists(app_path!("/album")).await);
}

#[tokio::test]
async fn an_object_store_double_whose_delete_fails_keeps_both_copies() {
    let bucket = InMemoryVolume::new("bucket")
        .with_object_store_renames()
        .with_delete_failing();
    bucket.create_file(app_path!("/notes.txt"), b"NOTES").await.unwrap();
    let renamed = bucket
        .rename(app_path!("/notes.txt"), app_path!("/moved.txt"), false)
        .await;
    assert!(matches!(renamed, Err(VolumeError::IoError { .. })), "{renamed:?}");
    assert_eq!(read(&bucket, app_path!("/moved.txt")).await, b"NOTES");
    assert_eq!(read(&bucket, app_path!("/notes.txt")).await, b"NOTES");
}

#[tokio::test]
async fn an_object_store_double_refuses_a_taken_name_unless_forced() {
    let bucket = InMemoryVolume::new("bucket").with_object_store_renames();
    bucket.create_file(app_path!("/a.txt"), b"A").await.unwrap();
    bucket.create_file(app_path!("/b.txt"), b"B").await.unwrap();
    let refused = bucket.rename(app_path!("/a.txt"), app_path!("/b.txt"), false).await;
    assert!(matches!(refused, Err(VolumeError::AlreadyExists(_))), "{refused:?}");
    bucket
        .rename(app_path!("/a.txt"), app_path!("/b.txt"), true)
        .await
        .expect("a forced copy replaces the object");
    assert_eq!(read(&bucket, app_path!("/b.txt")).await, b"A");
    assert!(!bucket.exists(app_path!("/a.txt")).await);
}

/// The bytes before `at` stay, the stream's go from `at` on, and a cancel
/// leaves the file as it was.
#[tokio::test]
async fn a_write_at_offset_double_overwrites_the_tail_and_keeps_the_head() {
    let volume = InMemoryVolume::new("share").with_write_at_offset();
    assert!(volume.supports_write_at_offset());
    assert!(!InMemoryVolume::new("plain").supports_write_at_offset());
    volume
        .create_file(app_path!("/a.zip.tmp"), b"HEAD-old-tail")
        .await
        .unwrap();
    let source = InMemoryVolume::new("source");
    source.create_file(app_path!("/tail"), b"new tail!").await.unwrap();

    let stream = source.open_read_stream(app_path!("/tail")).await.unwrap();
    let written = volume
        .write_at_offset(app_path!("/a.zip.tmp"), 4, stream, &|_| ControlFlow::Continue(()))
        .await
        .expect("the write lands");

    assert_eq!(written, 9);
    assert_eq!(read(&volume, app_path!("/a.zip.tmp")).await, b"HEADnew tail!");
    assert_eq!(volume.bytes_written_at_offset(), 9);

    let stream = source.open_read_stream(app_path!("/tail")).await.unwrap();
    let cancelled = volume
        .write_at_offset(app_path!("/a.zip.tmp"), 0, stream, &|_| ControlFlow::Break(()))
        .await;
    assert!(matches!(cancelled, Err(VolumeError::Cancelled(_))), "got {cancelled:?}");
    assert_eq!(read(&volume, app_path!("/a.zip.tmp")).await, b"HEADnew tail!");

    let stream = source.open_read_stream(app_path!("/tail")).await.unwrap();
    let plain = InMemoryVolume::new("plain");
    let refused = plain
        .write_at_offset(app_path!("/x"), 0, stream, &|_| ControlFlow::Continue(()))
        .await;
    assert!(matches!(refused, Err(VolumeError::NotSupported)));
}
