//! Another program's data beside a file or folder (Windows' alternate data streams), which this
//! engine sends nowhere (#2321): a move deletes such an original only when the person was told, and
//! the completion counts what landed without it. The rule: `../../stream_losses.rs`.
//!
//! [`StreamDisk`] plays an NTFS disk, so the cells run on every OS. `on_ntfs` has the real one.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::metadata::{MetadataAsk, MetadataCaps, MetadataClasses};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::OperationId;

use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{LostMetadataClass, VolumeCopyConfig, WriteCompleteEvent};

/// A local disk that says it reports other programs' streams, as NTFS does.
struct StreamDisk {
    inner: Arc<LocalVolume>,
}

super::forward_volume_methods!(impl Volume for StreamDisk, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn metadata_caps(&self) -> MetadataCaps {
        let caps = self.inner.metadata_caps();
        MetadataCaps {
            reports: caps.reports | MetadataClasses::OTHER_STREAMS,
            ..caps
        }
    }
});

fn local(dir: &Path) -> Arc<LocalVolume> {
    Arc::new(LocalVolume::local_folder(
        "Disk",
        dir,
        crate::host::testing::pane_order_host(),
    ))
}

fn server() -> Arc<dyn Volume> {
    Arc::new(InMemoryVolume::new("Server").with_space_info(10_000_000, 10_000_000))
}

/// What each item says it holds, by its name: some hold streams, and one won't say.
fn pretended(item: &Path) -> io::Result<bool> {
    let name = item.file_name().unwrap_or_default().to_string_lossy();
    match name.contains("silent") {
        true => Err(io::ErrorKind::PermissionDenied.into()),
        false => Ok(name.contains("tagged")),
    }
}

async fn move_from(
    state: &Arc<WriteOperationState>,
    source: Arc<dyn Volume>,
    picks: &[AppPathBuf],
    server: &Arc<dyn Volume>,
    warned: bool,
) -> WriteCompleteEvent {
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        warned_of_lost_streams: warned,
        ..VolumeCopyConfig::default()
    };
    move_volumes_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op-other-streams"),
        state,
        source,
        picks,
        Arc::clone(server),
        app_path!("/"),
        &config,
    )
    .await
    .unwrap_or_else(|failure| panic!("the move succeeds, got {:?}", failure.error));
    let completions = events.complete.lock().expect("the completions");
    assert_eq!(completions.len(), 1, "one completion");
    completions[0].clone()
}

/// `work/` with files that hold streams, that don't, and one that can't say, a folder that holds
/// streams itself, and picks beside it.
fn fixture() -> TestDir {
    let dir = TestDir::new("other_streams");
    let work = dir.join("work");
    std::fs::create_dir_all(work.join("tagged folder")).expect("a tree");
    for name in ["tagged.txt", "silent.txt", "plain.txt", "tagged folder/plain.txt"] {
        std::fs::write(work.join(name), name).expect("a file");
    }
    for name in ["picked and tagged.txt", "picked.txt"] {
        std::fs::write(dir.join(name), name).expect("a file");
    }
    std::fs::create_dir(dir.join("tagged and empty")).expect("a folder");
    dir
}

const PICKS: [&str; 4] = ["work", "picked and tagged.txt", "picked.txt", "tagged and empty"];

fn picks(volume: &dyn Volume, names: &[&str]) -> Vec<AppPathBuf> {
    names
        .iter()
        .map(|name| crate::testing::under_root(volume, name))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_with_another_programs_data_goes_to_a_server_only_after_a_warning() {
    for warned in [false, true] {
        let dir = fixture();
        let disk: Arc<dyn Volume> = Arc::new(StreamDisk { inner: local(&dir) });
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        state.destination_streams.pretend_for_test(pretended);
        let server = server();

        let done = move_from(&state, Arc::clone(&disk), &picks(&*disk, &PICKS), &server, warned).await;

        for arrived in [
            "/work/tagged.txt",
            "/work/silent.txt",
            "/work/plain.txt",
            "/work/tagged folder/plain.txt",
            "/picked and tagged.txt",
            "/picked.txt",
            "/tagged and empty",
        ] {
            let there = server.exists(&crate::testing::app_path_buf(arrived)).await;
            assert!(there, "warned: {warned}, must arrive: {arrived}");
        }
        for gone in ["work/plain.txt", "work/tagged folder/plain.txt", "picked.txt"] {
            assert!(!dir.join(gone).exists(), "warned: {warned}, must go: {gone}");
        }
        for would_lose in [
            "work/tagged.txt",
            "work/silent.txt",
            "work/tagged folder",
            "picked and tagged.txt",
            "tagged and empty",
        ] {
            assert_eq!(dir.join(would_lose).exists(), !warned, "warned: {warned}, {would_lose}");
        }
        let left = done.appeared_during_move.map(|left| {
            let others = left.item_count + left.changed_count + left.unproven_count + left.not_held_count;
            assert_eq!(others, 0, "nothing else kept them");
            (left.streams_kept_count, left.folder_count)
        });
        // `work` stays for what's in it, so it isn't counted beside it.
        let kept = (!warned).then_some((5, 3));
        assert_eq!(left, kept, "warned: {warned}");
        // The same record every other kept original is on: 6 files landed.
        let moved = if warned { 6 } else { 1 };
        assert_eq!(state.endings.moved(), moved, "warned: {warned}");
    }
}

/// Whether each pick reads as gone goes by the same answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_original_reports_that_it_still_stands() {
    let dir = fixture();
    let disk: Arc<dyn Volume> = Arc::new(StreamDisk { inner: local(&dir) });
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    state.destination_streams.pretend_for_test(pretended);
    let events = Arc::new(CollectorEventSink::new());
    let picked = picks(&*disk, &["picked and tagged.txt", "picked.txt"]);
    move_volumes_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op-other-streams-said"),
        &state,
        disk,
        &picked,
        server(),
        app_path!("/"),
        &VolumeCopyConfig::default(),
    )
    .await
    .unwrap_or_else(|failure| panic!("the move succeeds, got {:?}", failure.error));
    let said = events.source_items_done.lock().expect("the verdicts").clone();
    let gone = |name: &str| {
        let last = said.iter().rev().find(|item| item.source_path.ends_with(name));
        last.expect("a verdict").source_removed
    };
    assert!(!gone("/picked and tagged.txt"));
    assert!(gone("/picked.txt"));
}

static ASKED: AtomicUsize = AtomicUsize::new(0);

fn counted(_item: &Path) -> io::Result<bool> {
    ASKED.fetch_add(1, Ordering::SeqCst);
    Ok(true)
}

/// macOS and Linux have no such streams, so their disks report none: a move asks no original, and a
/// copy's open asks its file nothing new.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_off_a_mac_or_linux_disk_asks_no_original_for_streams() {
    let dir = fixture();
    let disk: Arc<dyn Volume> = local(&dir);
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    state.destination_streams.pretend_for_test(counted);
    let server = server();
    let ask = MetadataAsk::for_copy(disk.metadata_caps(), MetadataCaps::NONE);
    assert!(!ask.mentions(MetadataClasses::OTHER_STREAMS));

    let done = move_from(&state, Arc::clone(&disk), &picks(&*disk, &PICKS), &server, false).await;

    assert_eq!(ASKED.load(Ordering::SeqCst), 0, "questions asked");
    assert!(done.appeared_during_move.is_none());
    assert!(!dir.join("work").exists() && !dir.join("tagged and empty").exists());
}

/// How many items the completion says landed without another program's streams.
fn lost_streams(done: &WriteCompleteEvent) -> u32 {
    let classes = done.metadata_left_behind.iter().flat_map(|left| &left.classes);
    classes
        .filter(|lost| lost.class == LostMetadataClass::AlternateStreams)
        .map(|lost| lost.item_count)
        .sum()
}

/// The real streams.
#[cfg(target_os = "windows")] // NTFS' alternate data streams; no other OS has them.
mod on_ntfs {
    use super::*;

    const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

    fn write_stream(item: &Path, name: &str) {
        let mut stream = item.as_os_str().to_owned();
        stream.push(":");
        stream.push(name);
        std::fs::write(stream, "another app's data").expect("a named stream");
    }

    /// `work/` with a stream of its own, holding `tagged.txt` (a named stream), `web.txt` (the
    /// download mark alone), `finder.txt` (a Finder tag alone), and `plain.txt`.
    fn on_disk() -> (TestDir, Arc<dyn Volume>, Vec<AppPathBuf>) {
        let dir = TestDir::new("other_streams_ntfs");
        let work = dir.join("work");
        std::fs::create_dir(&work).expect("a folder");
        for name in ["tagged.txt", "web.txt", "finder.txt", "plain.txt"] {
            std::fs::write(work.join(name), name).expect("a file");
        }
        write_stream(&work, "folder-notes");
        write_stream(&work.join("tagged.txt"), "extra");
        write_stream(&work.join("web.txt"), "Zone.Identifier");
        cmdr_fs::metadata::set_xattr_at(&work.join("finder.txt"), TAGS.as_ref(), b"red").expect("a tag");
        let disk: Arc<dyn Volume> = local(&dir);
        let picked = picks(&*disk, &["work"]);
        (dir, disk, picked)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_to_a_server_counts_the_file_and_the_folder_that_lost_streams() {
        let (dir, disk, picked) = on_disk();
        let engine = TestOperations::new();
        let events = Arc::new(CollectorEventSink::new());
        copy_volumes_with_progress(
            Arc::clone(&events) as _,
            &OperationId::from_wire("op-ntfs-copy"),
            &Arc::new(engine.new_operation_state(Duration::ZERO)),
            disk,
            &picked,
            server(),
            app_path!("/"),
            &VolumeCopyConfig::default(),
        )
        .await
        .unwrap_or_else(|failure| panic!("the copy succeeds, got {:?}", failure.error));
        let done = events.complete.lock().expect("the completions")[0].clone();
        assert_eq!(lost_streams(&done), 2);
        assert!(dir.join("work").join("tagged.txt").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_with_only_a_download_mark_or_a_tag_says_nothing() {
        let (dir, disk, _) = on_disk();
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let picked = picks(&*disk, &["work/web.txt", "work/finder.txt", "work/plain.txt"]);
        let done = move_from(&state, disk, &picked, &server(), false).await;
        assert_eq!(lost_streams(&done), 0);
        assert!(done.appeared_during_move.is_none());
        for gone in ["web.txt", "finder.txt", "plain.txt"] {
            assert!(!dir.join("work").join(gone).exists(), "must go: {gone}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unwarned_move_to_a_server_keeps_the_originals_that_hold_streams() {
        let (dir, disk, picked) = on_disk();
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let done = move_from(&state, disk, &picked, &server(), false).await;
        let work = dir.join("work");
        assert!(work.join("tagged.txt").exists());
        for gone in ["web.txt", "finder.txt", "plain.txt"] {
            assert!(!work.join(gone).exists(), "must go: {gone}");
        }
        assert_eq!(
            done.appeared_during_move.as_ref().map(|left| left.streams_kept_count),
            Some(1)
        );
        assert_eq!(lost_streams(&done), 0, "nobody lost any");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_warned_move_to_a_server_takes_them_and_counts_what_was_lost() {
        let (dir, disk, picked) = on_disk();
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let done = move_from(&state, disk, &picked, &server(), true).await;
        assert!(!dir.join("work").exists());
        assert!(done.appeared_during_move.is_none());
        assert_eq!(lost_streams(&done), 2);
    }
}

/// The count and what stays, off a source that reports streams and one completion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_counts_a_file_and_a_folder_with_another_programs_data() {
    let caps = MetadataCaps {
        reports: MetadataClasses::OTHER_STREAMS,
        ..MetadataCaps::NONE
    };
    let source = Arc::new(InMemoryVolume::new("Source").with_metadata_caps(caps));
    let holding = || cmdr_fs::metadata::CarriedMetadata {
        other_streams: true,
        ..Default::default()
    };
    source.create_directory(app_path!("/work")).await.expect("a folder");
    for file in ["/work/tagged.txt", "/work/plain.txt"] {
        let file = crate::testing::app_path_buf(file);
        source.create_file(&file, b"x").await.expect("a file");
    }
    source.set_carried_metadata(app_path!("/work"), holding());
    source.set_carried_metadata(app_path!("/work/tagged.txt"), holding());
    let engine = TestOperations::new();
    let events = Arc::new(CollectorEventSink::new());
    copy_volumes_with_progress(
        Arc::clone(&events) as _,
        &OperationId::from_wire("op-count"),
        &Arc::new(engine.new_operation_state(Duration::ZERO)),
        source,
        &[crate::testing::app_path_buf("/work")],
        server(),
        app_path!("/"),
        &VolumeCopyConfig::default(),
    )
    .await
    .unwrap_or_else(|failure| panic!("the copy succeeds, got {:?}", failure.error));
    let done = events.complete.lock().expect("the completions")[0].clone();
    assert_eq!(lost_streams(&done), 2);
}
