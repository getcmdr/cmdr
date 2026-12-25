//! That a whole compress ends without waiting for its check: `compress_too_big_tests.rs`.

use super::*;
use crate::testing::TestOperations;

/// An abandoned job hears about it, so it needn't work on for nobody.
#[tokio::test]
async fn an_abandoned_job_is_told() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(std::time::Duration::ZERO));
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
