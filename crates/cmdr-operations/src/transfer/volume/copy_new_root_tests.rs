//! A copy whose root folder must be a new one (`WriteOperationState::root_must_be_new`), when
//! the server drops around that folder, or won't take a file in it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;

use cmdr_fs::app_path;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::InMemoryVolume;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::outage_slot::OutagePolicy;
use crate::testing::{TestOperations, app_path_of, app_paths_of};
use crate::transfer::outage_volume_test_support::OutageVolume;
use crate::transfer::volume::faulty_volume::{FaultyOp, FaultyVolume};
use crate::types::ConflictResolution;

async fn folder_to_copy() -> Arc<InMemoryVolume> {
    let source = Arc::new(InMemoryVolume::new("Source").with_space_info(1_000_000, 1_000_000));
    source.create_directory(app_path!("/photos")).await.expect("a folder");
    let file = app_path!("/photos/a.txt");
    source.create_file(file, b"a").await.expect("a file");
    source
}

fn overwriting() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

async fn copy_photos(
    engine: &TestOperations,
    id: &str,
    state: &Arc<WriteOperationState>,
    source: Arc<dyn Volume>,
    dest: Arc<dyn Volume>,
) -> Result<(), WriteFailure> {
    state.make_its_root_new();
    let op = engine.register_state(id, Arc::clone(state));
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        op.id(),
        state,
        source,
        &app_paths_of(&[PathBuf::from("/photos")]),
        dest,
        &app_path_of(Path::new("/")),
        &overwriting(),
    )
    .await
    .map(|_| ())
}

/// A source whose connection goes with the destination's, once, as it lists the folder the
/// copy has already made at `made`.
struct DropsOnceMade {
    inner: Arc<InMemoryVolume>,
    made: Arc<InMemoryVolume>,
    nas: Mutex<Option<Arc<OutageVolume>>>,
}

crate::forward_volume_methods!(impl Volume for DropsOnceMade, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    // One call at a time, so the folder is made before the listing starts.
    fn max_concurrent_ops(&self) -> usize {
        1
    }
    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if self.made.exists(app_path!("/photos")).await
                && let Some(nas) = self.nas.lock_ignore_poison().take()
            {
                nas.go_away();
                return Err(VolumeError::DeviceDisconnected("the network went away".into()));
            }
            self.inner.list_directory_as_source(path).await
        })
    }
});

/// The folder the copy made before the drop is the copy's own, ❌ not somebody else's: moving on
/// to "photos (1)" left an empty "photos" behind that no undo knew of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_made_before_a_drop_is_the_copys_own() {
    let engine = TestOperations::new();
    let landed = Arc::new(InMemoryVolume::new("Testnas").with_space_info(1_000_000, 1_000_000));
    let nas = OutageVolume::wrap(Arc::clone(&landed), "new-root-drop");
    let source = Arc::new(DropsOnceMade {
        inner: folder_to_copy().await,
        made: Arc::clone(&landed),
        nas: Mutex::new(Some(Arc::clone(&nas))),
    });
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_outage_policy(OutagePolicy {
                budget: Duration::from_secs(30),
                cadence: const { &[Duration::from_millis(10)] },
                poll_every: Duration::from_millis(5),
                attempt_timeout: Duration::from_secs(1),
            }),
    );
    let comes_back = {
        let (state, nas) = (Arc::clone(&state), Arc::clone(&nas));
        tokio::spawn(async move {
            wait_until_async(Duration::from_secs(10), "the copy to wait for the share", || {
                state.outage.waiting_for().is_some()
            })
            .await;
            nas.become_reachable();
        })
    };
    let copied = copy_photos(&engine, "new-root-drop", &state, source, nas).await;
    copied.expect("the share came back");
    comes_back.await.expect("the share dropped");

    assert!(landed.exists(app_path!("/photos/a.txt")).await);
    assert!(!landed.exists(app_path!("/photos (1)")).await);
}

/// The folder counted up from the name the tree was told, and a file in it still finds its row.
#[tokio::test]
async fn a_file_that_cant_land_under_a_counted_up_root_marks_its_row() {
    let engine = TestOperations::new();
    let dest = Arc::new(InMemoryVolume::new("Dest").with_space_info(1_000_000, 1_000_000));
    dest.create_directory(app_path!("/photos")).await.expect("a folder");
    let no_room = VolumeError::StorageFull { message: "full".into() };
    let full = FaultyVolume::wrapping(dest).failing_call(FaultyOp::WriteFromStream, 1, no_room);
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let copied = copy_photos(&engine, "new-root-row", &state, folder_to_copy().await, Arc::new(full)).await;
    let failure = copied.expect_err("the disk is full");

    let at = failure.error.item_path().expect("the file").to_owned();
    assert_eq!(at, "/photos (1)/a.txt");
    let tree = state.transfer_tree.get().expect("a tree");
    let named = tree.read(|model| model.node_at_failure(&at).map(|row| model.name(row).to_owned()));
    assert_eq!(named.flatten().as_deref(), Some("a.txt"));
}
