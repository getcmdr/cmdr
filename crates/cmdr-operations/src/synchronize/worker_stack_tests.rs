//! What a transfer costs the stack of the tokio worker it runs on: 2 MiB, on every platform.
//!
//! An `async fn` keeps the future it awaits inside its own, and an unoptimized build copies it
//! through each frame on the way, so one more field or call deep in the copy pipeline grows every
//! frame above it. An overflow aborts the app. `transfer/volume/DETAILS.md` § "A copy fits a
//! worker's stack".

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;
use tokio::runtime::Handle;

use super::replacement_test_support::{Shape, Swap, World};
use super::test_support::{Rig, in_memory};
use crate::delete::delete_volume_files_with_progress_inner;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::volume::{
    copy_volumes_with_progress, move_volumes_with_progress, move_within_same_volume_with_progress,
};
use crate::types::{VolumeCopyConfig, WriteOperationConfig};

/// The largest future a transfer's body may be, in bytes, in this unoptimized build.
///
/// ❌ Don't raise it: box the big call that body awaits, so `work(a, b).await` becomes
/// `Box::pin(work(a, b)).await`.
const TRANSFER_FUTURE_MAX: usize = 8 * 1024;

/// Half a worker's stack: what the engine may use on doubles that need next to none. The other
/// half is for a real backend's own calls below it.
const HALF_A_WORKERS_STACK: usize = 1024 * 1024;

#[test]
fn every_transfers_future_stays_small() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(CollectorEventSink::new());
    let volume: Arc<dyn Volume> = Arc::new(in_memory("Test"));
    let root = AppPath::from_normalized("/").expect("a canonical path");
    let config = VolumeCopyConfig::default();
    let delete_config = WriteOperationConfig::default();
    let share = || Arc::clone(&volume);

    let sizes = [
        (
            "copy_volumes_with_progress",
            size_of_val(&copy_volumes_with_progress(
                events.clone(),
                "op",
                &state,
                share(),
                &[],
                share(),
                root,
                &config,
            )),
        ),
        (
            "move_volumes_with_progress",
            size_of_val(&move_volumes_with_progress(
                events.clone(),
                "op",
                &state,
                share(),
                &[],
                share(),
                root,
                &config,
            )),
        ),
        (
            "move_within_same_volume_with_progress",
            size_of_val(&move_within_same_volume_with_progress(
                events.clone(),
                "op",
                &state,
                share(),
                &[],
                root,
                &config,
            )),
        ),
        (
            "delete_volume_files_with_progress_inner",
            size_of_val(&delete_volume_files_with_progress_inner(
                share(),
                "test",
                &*events,
                "op",
                &state,
                &[],
                &delete_config,
            )),
        ),
    ];

    let too_big: Vec<_> = sizes.iter().filter(|(_, bytes)| *bytes > TRANSFER_FUTURE_MAX).collect();
    assert!(
        too_big.is_empty(),
        "these futures are over the {TRANSFER_FUTURE_MAX}-byte cap (name, bytes): {too_big:?}. \
         Box the big call each awaits, and don't raise the cap (all of them: {sizes:?})"
    );
}

/// `rig` with an engine that spawns its operations here, ❌ not on the shared fallback runtime,
/// whose workers have a whole stack.
fn put_the_engine_on_this_runtime(rig: &mut Rig) {
    let host = VolumeHost::builder().runtime(Handle::current()).build();
    let log = rig.log.log().clone();
    rig.engine = TestOperations::with(|builder| builder.operation_log(log).volume_host(host));
    rig.engine.volumes().register(rig.left_id, Arc::clone(&rig.left));
    rig.engine.volumes().register(rig.right_id, Arc::clone(&rig.right));
}

/// The deepest route to a copy: a mirror that sets an old entry aside and copies the new one in.
/// An overflow aborts the test binary.
#[test]
fn a_mirrors_replacement_fits_half_a_workers_stack() {
    for shape in [Shape::FolderForAFile, Shape::FileForAFolder] {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(HALF_A_WORKERS_STACK)
            .enable_all()
            .build()
            .expect("the runtime starts");
        let run = runtime.spawn(async move {
            let mut swap = Swap::new(World::Server, shape).await;
            put_the_engine_on_this_runtime(&mut swap.rig);
            let (events, _) = swap.rig.run(swap.steps.clone()).await;
            assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{shape:?}");
            swap.assert_new_is_there(&format!("{shape:?}")).await;
        });
        runtime.block_on(run).expect("the mirror's task ends without a panic");
    }
}
