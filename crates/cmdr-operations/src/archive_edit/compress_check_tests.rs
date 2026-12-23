//! The checks between a compress's count and its packing run off the shared threads, and Cancel
//! ends the operation without waiting for them (#2309).

use super::test_support::*;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_operation_log::types::OperationId;

/// The check is held by a blocking pool of one thread, which something else has: it's asked for
/// and can't answer. (The pool is where it belongs. On a shared thread it would answer here.)
#[test]
fn cancel_ends_a_compress_at_once_while_its_check_is_held() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let engine = TestOperations::new();
        let volume = Arc::new(InMemoryVolume::new("Share").with_lane_key(unique_lane_id()));
        volume
            .create_directory(&crate::testing::app_path_buf("/docs"))
            .await
            .expect("a folder");
        for name in ["a", "b", "c"] {
            let path = crate::testing::app_path_buf(&format!("/docs/{name}.txt"));
            volume.create_file(&path, b"notes").await.expect("a file");
        }
        let volume_id = unique_lane_id();
        engine
            .volumes()
            .register(&volume_id, Arc::clone(&volume) as Arc<dyn Volume>);

        let (release, held) = std::sync::mpsc::channel::<()>();
        let holding = tokio::task::spawn_blocking(move || held.recv());

        let events = Arc::new(CollectorEventSink::new());
        let started = engine
            .compress_start(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                Arc::clone(&volume) as Arc<dyn Volume>,
                vec![PathBuf::from("/docs")],
                PathBuf::from("/docs.zip"),
                volume_id,
                ConflictResolution::Overwrite,
                0,
                None,
                None,
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("start compress");
        wait_until_async(Duration::from_secs(20), "the whole folder to be counted", || {
            events
                .progress
                .lock_ignore_poison()
                .iter()
                .any(|event| event.files_done == 3)
        })
        .await;
        // Every worker is free, so nothing but the held check can be what's in the way.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert!(events.complete.lock_ignore_poison().is_empty());

        engine.cancel_write_operation(&OperationId::from_wire(started.operation_id), false);
        wait_until_async(Duration::from_secs(20), "the compress to end", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;

        assert!(!holding.is_finished(), "the check never got to run");
        assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
        assert!(events.errors.lock_ignore_poison().is_empty());
        let left = volume
            .list_directory(&crate::testing::app_path_buf("/"), None)
            .await
            .expect("list the share");
        let names: Vec<_> = left.iter().map(|entry| entry.name.wire().into_owned()).collect();
        assert_eq!(names, ["docs"], "nothing at the destination");
        drop(release);
    });
}

/// A check that was abandoned hears about it, so it needn't work on for nobody.
#[tokio::test]
async fn an_abandoned_job_is_told() {
    use super::edit_error::EditError;
    use super::fresh_openable::off_thread;

    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let (started, has_started) = tokio::sync::oneshot::channel();
    let (told, was_told) = tokio::sync::oneshot::channel();
    let runtime = tokio::runtime::Handle::current();
    let archive = crate::testing::app_path_buf("/docs.zip");
    let job = off_thread(&state, &archive, move |cancel| {
        let _ = started.send(());
        runtime.block_on(cancel.cancelled());
        let _ = told.send(());
    });
    let cancel = async {
        has_started.await.expect("the job started");
        state.backend_cancel.cancel();
    };
    let (ended, ()) = tokio::join!(job, cancel);
    assert!(matches!(ended, Err(EditError::Cancelled)));
    was_told.await.expect("the job heard the cancel");
}
