//! A same-volume merge that keeps both sides of a clash, when somebody else puts a file at the
//! new name before the rename: that file is theirs, and stays (#2484).
//!
//! On a server Cmdr holds no name with a file of its own, so whatever is there is theirs. On a
//! local disk it does, and only that empty file may go.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::move_same::move_within_same_volume_with_progress;
use super::rename_merge_test_support::make_state;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_local::LocalVolume;

/// A volume somebody else works on too.
struct Shared {
    inner: Arc<dyn Volume>,
    act: Act,
    acted: AtomicBool,
}

enum Act {
    /// A colleague puts a file with these bytes here, right after Cmdr found nothing at it.
    TakesTheFreeName(AppPathBuf, &'static [u8]),
    /// Another app saves into the empty file Cmdr holds this name with, the next time Cmdr looks at anything.
    SavesIntoTheHeldName(PathBuf),
}

impl Shared {
    fn over(inner: Arc<dyn Volume>, act: Act) -> Arc<Self> {
        let acted = AtomicBool::new(false);
        Arc::new(Self { inner, act, acted })
    }

    fn save_if_held(&self) {
        if let Act::SavesIntoTheHeldName(held) = &self.act
            && std::fs::symlink_metadata(held).is_ok_and(|held| held.len() == 0)
            && !self.acted.swap(true, Ordering::SeqCst)
        {
            std::fs::write(held, b"theirs").expect("the other app saves");
        }
    }
}

crate::forward_volume_methods!(impl Volume for Shared, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.save_if_held();
        self.inner.get_metadata(path)
    }

    fn exists<'a>(&'a self, path: &'a AppPath) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.save_if_held();
        Box::pin(async move {
            let there = self.inner.exists(path).await;
            if let Act::TakesTheFreeName(name, bytes) = &self.act
                && !there
                && *path == **name
                && !self.acted.swap(true, Ordering::SeqCst)
            {
                self.inner.create_file(path, bytes).await.expect("a colleague saves");
            }
            there
        })
    }
});

async fn move_keeping_both(
    volume: Arc<dyn Volume>,
    source: AppPathBuf,
    into: AppPathBuf,
) -> Result<(), WriteOperationError> {
    let engine = TestOperations::new();
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Rename,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    move_within_same_volume_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-held-name",
        &make_state(&engine),
        volume,
        &[source],
        &into,
        &config,
    )
    .await
    .map(|_| ())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_server_a_file_that_took_the_free_name_stays() {
    // An empty one too: on a server it can't be Cmdr's.
    for theirs in [b"theirs".as_slice(), b""] {
        let store: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Server"));
        for folder in [
            app_path!("/src"),
            app_path!("/src/album"),
            app_path!("/dst"),
            app_path!("/dst/album"),
        ] {
            store.create_directory(folder).await.unwrap();
        }
        store.create_file(app_path!("/src/album/x.txt"), b"mine").await.unwrap();
        store.create_file(app_path!("/dst/album/x.txt"), b"old").await.unwrap();
        let taken = app_path!("/dst/album/x (1).txt");
        let volume = Shared::over(Arc::clone(&store), Act::TakesTheFreeName(taken.to_owned(), theirs));

        let ended = move_keeping_both(
            Arc::clone(&volume) as _,
            app_path!("/src/album").to_owned(),
            app_path!("/dst").to_owned(),
        )
        .await;

        assert!(volume.acted.load(Ordering::SeqCst), "nobody took the name");
        let size = |path| {
            let store = Arc::clone(&store);
            async move { store.get_metadata(path).await.ok().and_then(|entry| entry.size) }
        };
        assert_eq!(
            size(taken).await,
            Some(theirs.len() as u64),
            "the colleague's file went: {ended:?}"
        );
        assert_eq!(size(app_path!("/dst/album/x.txt")).await, Some(3));
        assert_eq!(size(app_path!("/src/album/x.txt")).await, Some(4), "{ended:?}");
        assert!(
            matches!(ended, Err(WriteOperationError::DestinationExists { .. })),
            "{ended:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_local_disk_a_held_name_somebody_saved_into_stays() {
    for saves in [true, false] {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/album")).unwrap();
        std::fs::create_dir_all(root.join("dst/album")).unwrap();
        std::fs::write(root.join("src/album/x.txt"), b"mine").unwrap();
        std::fs::write(root.join("dst/album/x.txt"), b"old").unwrap();
        let held = root.join("dst/album/x (1).txt");
        let host = crate::host::testing::pane_order_host();
        let disk: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("V", root.to_path_buf(), host));
        let volume: Arc<dyn Volume> = match saves {
            true => Shared::over(disk, Act::SavesIntoTheHeldName(held.clone())),
            false => disk,
        };

        let ended = move_keeping_both(
            volume,
            app_path_of(&root.join("src/album")),
            app_path_of(&root.join("dst")),
        )
        .await;

        assert_eq!(std::fs::read(root.join("dst/album/x.txt")).unwrap(), b"old");
        if saves {
            assert_eq!(std::fs::read(&held).unwrap(), b"theirs", "{ended:?}");
            assert_eq!(
                std::fs::read(root.join("src/album/x.txt")).unwrap(),
                b"mine",
                "{ended:?}"
            );
            assert!(ended.is_err());
        } else {
            // Cmdr's own empty file still makes way.
            ended.expect("an ordinary Keep both finishes");
            assert_eq!(std::fs::read(&held).unwrap(), b"mine");
            assert!(!root.join("src/album").exists());
        }
    }
}
