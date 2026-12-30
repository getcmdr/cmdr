//! Copies out of a disk image: it's compared with its own checksums before anything lands,
//! a damaged one gives nothing, and one on a server says it wasn't checked.

#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use super::tests::make_state;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::forward_volume_methods;
use crate::state::StopRequest;
use crate::testing::TestOperations;
#[cfg(target_os = "macos")]
use cmdr_archive::test_fixtures::DISK_IMAGE_APFS;
use cmdr_archive::test_fixtures::DISK_IMAGE_HFS;
use cmdr_archive::{ArchiveFormat, ArchiveVolume, format_for_name};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppNameBuf, PathArithmetic};
use cmdr_fs::archive_format::DiskImageKind;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{Answering, DiskImageFault, InMemoryVolume, SourceCheckProgress};

/// `image` on this machine, opened.
fn near(dir: &TestDir, image: &[u8]) -> (PathBuf, Arc<dyn Volume>) {
    let path = dir.join("app.dmg");
    std::fs::write(&path, image).expect("write the image");
    let parent = InMemoryVolume::new("Parent").with_local_fs_access();
    let volume = opened(Arc::new(parent), &crate::testing::app_path_of(&path));
    (path, volume)
}

fn opened(parent: Arc<dyn Volume>, at: &AppPath) -> Arc<dyn Volume> {
    Arc::new(ArchiveVolume::new_at(
        parent,
        at.to_owned(),
        // A sparse image has a name of its own, which no format goes by.
        format_for_name(&at.wire()).unwrap_or(ArchiveFormat::DiskImage(DiskImageKind::Dmg)),
        VolumeHost::detached(),
    ))
}

fn inside(image: &AppPath, name: &str) -> AppPathBuf {
    let name = AppNameBuf::from_native_os(name.as_ref()).expect("a name");
    image.join(&name).expect("a path")
}

fn dest() -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000))
}

async fn copy(
    events: &Arc<CollectorEventSink>,
    state: &Arc<WriteOperationState>,
    source: &Arc<dyn Volume>,
    names: &[&str],
    dest: Arc<dyn Volume>,
) -> Result<(), WriteFailure> {
    let picked: Vec<AppPathBuf> = names.iter().map(|name| inside(source.root(), name)).collect();
    copy_volumes_with_progress(
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        &OperationId::from_wire("disk-image-op"),
        state,
        Arc::clone(source),
        &picked,
        dest,
        app_path!("/"),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await
}

async fn landed(dest: &InMemoryVolume) -> Vec<String> {
    let listed = dest.list_directory(app_path!("/"), None).await.expect("lists");
    listed.into_iter().map(|entry| entry.name.wire().into_owned()).collect()
}

fn unchecked(events: &CollectorEventSink) -> bool {
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one completion");
    complete[0].source_unchecked
}

/// Here the image was checked, so nothing is said; on a server it wasn't, so that's said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_copy_from_far_away_says_the_image_wasnt_checked() {
    let engine = TestOperations::new();
    let dir = TestDir::new("copy-out-of-dmg");
    let (_, local) = near(&dir, DISK_IMAGE_HFS);
    let server = Arc::new(InMemoryVolume::new("server"));
    server
        .create_file(app_path!("/app.dmg"), DISK_IMAGE_HFS)
        .await
        .expect("load the image");
    let remote = opened(server, app_path!("/app.dmg"));
    for (source, want) in [(local, false), (remote, true)] {
        let events = Arc::new(CollectorEventSink::new());
        let dest = dest();
        copy(
            &events,
            &make_state(&engine),
            &source,
            &["hello.txt", "Folder"],
            dest.clone(),
        )
        .await
        .unwrap_or_else(|failure| panic!("copies: {:?}", failure.error));
        assert_eq!(landed(&dest).await, ["Folder", "hello.txt"]);
        assert_eq!(unchecked(&events), want);
    }
}

/// `DISK_IMAGE_HFS` with a byte wrong that its listing doesn't notice.
async fn spoiled(dir: &TestDir) -> Arc<dyn Volume> {
    for at in (0..DISK_IMAGE_HFS.len()).step_by(DISK_IMAGE_HFS.len() / 100) {
        let mut image = DISK_IMAGE_HFS.to_vec();
        image[at] ^= 0x10;
        let (_, volume) = near(dir, &image);
        if volume.list_directory(volume.root(), None).await.is_ok()
            && volume.check_before_copying_out(&|_| {}).await.is_err()
        {
            // A fresh volume, whose image nobody checked yet.
            return near(dir, &image).1;
        }
    }
    panic!("no byte the listing doesn't notice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_lands_out_of_a_damaged_image() {
    let engine = TestOperations::new();
    let dir = TestDir::new("copy-out-of-damaged-dmg");
    let source = spoiled(&dir).await;
    let events = Arc::new(CollectorEventSink::new());
    let dest = dest();
    let failure = copy(
        &events,
        &make_state(&engine),
        &source,
        &["hello.txt", "Folder"],
        dest.clone(),
    )
    .await
    .expect_err("refused");
    assert!(
        matches!(
            &failure.error,
            WriteOperationError::DiskImage {
                fault: DiskImageFault::Damaged,
                ..
            }
        ),
        "{:?}",
        failure.error
    );
    assert!(
        failure.error.is_expected_refusal(),
        "no report about somebody's download"
    );
    assert!(landed(&dest).await.is_empty());
    assert!(events.complete.lock_ignore_poison().is_empty());
}

/// A source whose check reports once and then goes on until it's dropped.
struct EndlessCheck {
    inner: Arc<dyn Volume>,
    dropped: Arc<AtomicBool>,
}

struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

forward_volume_methods!(impl Volume for EndlessCheck, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn check_before_copying_out<'a>(
        &'a self,
        on_progress: &'a (dyn Fn(SourceCheckProgress) + Sync),
    ) -> Answering<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            let _held = SetOnDrop(Arc::clone(&self.dropped));
            on_progress(SourceCheckProgress { done_bytes: 3, total_bytes: 10 });
            std::future::pending().await
        })
    }
});

/// The check has a phase of its own, and Cancel ends it with nothing copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_shows_how_far_it_is_and_stops_on_cancel() {
    let engine = TestOperations::new();
    let source = Arc::new(InMemoryVolume::new("source"));
    source.create_file(app_path!("/a.txt"), b"a").await.expect("a file");
    let dropped = Arc::new(AtomicBool::new(false));
    let source: Arc<dyn Volume> = Arc::new(EndlessCheck {
        inner: source,
        dropped: Arc::clone(&dropped),
    });
    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine);
    let dest = dest();
    let running = {
        let (events, state, dest) = (Arc::clone(&events), Arc::clone(&state), dest.clone());
        tokio::spawn(async move { copy(&events, &state, &source, &["a.txt"], dest).await })
    };
    let checking = |event: &WriteProgressEvent| {
        event.phase == WriteOperationPhase::CheckingSource && (event.bytes_done, event.bytes_total) == (3, 10)
    };
    cmdr_fs::testing::wait_until_async(Duration::from_secs(60), "the check's progress", || {
        events.progress.lock_ignore_poison().iter().any(checking)
    })
    .await;
    state.request_stop(StopRequest::KeepPartials).expect("still running");
    state.backend_cancel.cancel();
    let ended = running.await.expect("no panic");
    assert!(
        matches!(&ended, Err(failure) if matches!(failure.error, WriteOperationError::Cancelled { .. })),
        "{ended:?}"
    );
    assert!(dropped.load(Ordering::SeqCst), "the check stopped too");
    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    assert!(landed(&dest).await.is_empty());
}

/// Links as links, the executable bit, attributes, and the image's quarantine mark on all of it.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_keeps_links_modes_attributes_and_the_quarantine_mark() {
    use cmdr_fs::testing::metadata_fixture::{QUARANTINE_VALUE, QUARANTINE_XATTR, set_xattr};
    use cmdr_local::LocalPosixVolume;
    use std::os::unix::fs::PermissionsExt;

    let engine = TestOperations::new();
    for image in [DISK_IMAGE_HFS, DISK_IMAGE_APFS] {
        let dir = TestDir::new("copy-out-of-dmg-whole");
        let (path, source) = near(&dir, image);
        set_xattr(&path, QUARANTINE_XATTR, QUARANTINE_VALUE);
        let out = TestDir::new("copy-out-of-dmg-dest");
        let dest: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Dest",
            out.to_str().expect("a text path"),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        copy(
            &events,
            &make_state(&engine),
            &source,
            &["hello.txt", "Folder", "link", "escape"],
            dest,
        )
        .await
        .unwrap_or_else(|failure| panic!("copies: {:?}", failure.error));

        let hello = out.join("hello.txt");
        let mode = std::fs::metadata(&hello).expect("landed").permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(xattr::get(&hello, "com.example.note").expect("reads").is_some());
        let target = |name: &str| std::fs::read_link(out.join(name)).expect("a link");
        assert_eq!(target("link"), Path::new("hello.txt"));
        assert_eq!(target("escape"), Path::new("../../outside"), "text, followed by nobody");
        for name in ["hello.txt", "Folder", "Folder/inner.txt", "Folder/big.txt"] {
            assert_eq!(
                xattr::get(out.join(name), QUARANTINE_XATTR).expect("reads").as_deref(),
                Some(QUARANTINE_VALUE),
                "{name}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[path = "copy_disk_image_real_image_tests.rs"]
mod real_image;
