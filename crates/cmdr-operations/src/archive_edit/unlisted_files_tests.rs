//! Taking items out of an archive says how many files the archive still holds that no pane can
//! show (#2240): whoever deletes it after copying out everything they saw would lose those.

use super::test_support::*;
use cmdr_archive::test_fixtures::{build_raw_tar, build_zip, stored};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_fs::volume::host::VolumeHost;

/// What every archive here shows.
const SHOWN: &[(&str, &[u8])] = &[("docs/a.txt", b"a"), ("b.txt", b"b")];
/// What some also hold: a name leading out, and a file beneath a file.
const LEFT_OUT: &[(&str, &[u8])] = &[("docs/../up.txt", b"up"), ("b.txt/below.txt", b"below")];

struct Archive {
    dir: TestDir,
    path: PathBuf,
}

impl Archive {
    fn new(name: &str, left_out: &[(&str, &[u8])]) -> Self {
        let dir = TestDir::new("unlisted-files");
        let path = dir.join(name);
        let files: Vec<_> = SHOWN.iter().chain(left_out).copied().collect();
        let bytes = if name.ends_with(".zip") {
            build_zip(
                &files
                    .iter()
                    .map(|(name, data)| stored(*name, *data))
                    .collect::<Vec<_>>(),
            )
        } else {
            build_raw_tar(&files)
        };
        std::fs::write(&path, bytes).expect("write the archive");
        Self { dir, path }
    }

    fn volume(&self) -> Arc<dyn Volume> {
        let parent = InMemoryVolume::new("parent")
            .with_local_fs_access()
            .with_lane_key(unique_lane_id());
        let name = self.path.file_name().expect("a name").to_string_lossy();
        Arc::new(ArchiveVolume::new_at(
            Arc::new(parent),
            crate::testing::app_path_of(&self.path),
            format_for_name(&name).expect("a known name"),
            VolumeHost::detached(),
        ))
    }

    fn picked(&self, inner: &str) -> Vec<AppPathBuf> {
        crate::testing::app_paths_of([self.path.join(inner)])
    }
}

fn elsewhere() -> Arc<dyn Volume> {
    Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000))
}

async fn completion(events: &CollectorEventSink) -> WriteCompleteEvent {
    wait_until_async(Duration::from_secs(20), "the operation's end", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    let complete = events.complete.lock_ignore_poison().pop();
    complete.unwrap_or_else(|| panic!("it completed: {:?}", events.errors.lock_ignore_poison()))
}

/// Whichever item was picked: nobody can tell which folder a refused name belongs to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_out_says_how_many_files_the_archive_leaves_out() {
    for name in ["a.zip", "a.tar"] {
        for (left_out, want) in [(LEFT_OUT, 2), (&[][..], 0)] {
            for picked in ["docs", "b.txt"] {
                let engine = TestOperations::new();
                let archive = Archive::new(name, left_out);
                let events = Arc::new(CollectorEventSink::new());
                crate::copy_volumes_with_progress(
                    Arc::clone(&events) as Arc<dyn OperationEventSink>,
                    "copy-out",
                    &engine.new_state(),
                    archive.volume(),
                    &archive.picked(picked),
                    elsewhere(),
                    AppPath::from_normalized("/").expect("a canonical path"),
                    &crate::VolumeCopyConfig::default(),
                )
                .await
                .unwrap_or_else(|err| panic!("{name}, {picked}: {:?}", err.error));
                let complete = completion(&events).await;
                assert_eq!(complete.unlisted_in_archive, want, "{name}, {picked}");
                assert_eq!(complete.files_skipped, 0, "they're no skips: nobody picked them");
            }
        }
    }
}

/// A move rewrites the zip without what it moved. What it couldn't show stays, and it says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_says_so_too_and_the_zip_keeps_them() {
    for (left_out, want) in [(LEFT_OUT, 2), (&[][..], 0)] {
        let engine = TestOperations::new();
        let archive = Archive::new("a.zip", left_out);
        let events = Arc::new(CollectorEventSink::new());
        engine
            .route_archive_move_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                "root".to_string(),
                archive.volume(),
                crate::testing::app_paths_of(["docs", "b.txt"].map(|inner| archive.path.join(inner))),
                "dest".to_string(),
                elsewhere(),
                crate::testing::app_path_of(Path::new("/")),
                crate::VolumeCopyConfig::default(),
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("start the move");
        assert_eq!(completion(&events).await.unlisted_in_archive, want);
        assert_eq!(read_entry(&archive.path, "docs/a.txt"), None, "it moved");
        for (name, data) in left_out {
            assert_eq!(read_entry(&archive.path, name).as_deref(), Some(*data), "{name}");
        }
    }
}

/// Into another zip, the archive they came from is the one to keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_into_another_zip_says_what_its_source_leaves_out() {
    for (left_out, want) in [(LEFT_OUT, 2), (&[][..], 0)] {
        let engine = TestOperations::new();
        let archive = Archive::new("a.tar", left_out);
        let into = archive.dir.join("into.zip");
        write_multi_zip(&into, &[("keep.txt", b"keep")]);
        let events = Arc::new(CollectorEventSink::new());
        engine
            .route_archive_copy_into(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                archive.volume(),
                vec![archive.path.join("docs")],
                into.clone(),
                unique_lane_id(),
                ConflictResolution::Overwrite,
                0,
                false,
                None,
                None,
            )
            .await
            .expect("start the copy into the zip");
        assert_eq!(completion(&events).await.unlisted_in_archive, want);
        assert_eq!(read_entry(&into, "docs/a.txt").as_deref(), Some(b"a".as_slice()));
    }
}
