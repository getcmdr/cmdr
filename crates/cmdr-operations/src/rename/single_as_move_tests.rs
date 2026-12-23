//! A single rename that runs as a move (an object store's folder or big file), meeting a name
//! that was taken after the check: a person is asked, and an agent is answered for, since nobody
//! may be there. `start_rename_as_move` is called straight, which is what a taken name between
//! the check and the move's start looks like.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::Initiator;

use super::as_move::start_rename_as_move;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::testing::TestOperations;

const WAIT: Duration = Duration::from_secs(6);
const STORE: &str = "single-as-move-store";

/// `/d` on a store that copies to rename: a folder `old` and a file `old.bin` to rename, and
/// `new` and `new.bin` taken by somebody else's.
async fn store() -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new(STORE)
        .with_space_info(10_000_000, 10_000_000)
        .with_whole_publish()
        .with_renames_by_copy();
    for folder in [app_path!("/d"), app_path!("/d/old"), app_path!("/d/new")] {
        volume.create_directory(folder).await.expect("seed");
    }
    for (file, content) in [
        (app_path!("/d/old/mine.txt"), "mine"),
        (app_path!("/d/new/theirs.txt"), "theirs"),
        (app_path!("/d/old.bin"), "mine"),
        (app_path!("/d/new.bin"), "theirs"),
    ] {
        volume.create_file(file, content.as_bytes()).await.expect("seed");
    }
    Arc::new(volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_rename_as_a_move_never_asks_and_never_merges() {
    for (from, to) in [
        (app_path!("/d/old"), app_path!("/d/new")),
        (app_path!("/d/old.bin"), app_path!("/d/new.bin")),
    ] {
        for initiator in [Initiator::Agent, Initiator::AiClient] {
            let sink = Arc::new(CollectorEventSink::new());
            let factory_sink = sink.clone();
            let engine = TestOperations::with(|builder| {
                builder.operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            });
            let volume = store().await;
            engine.volumes().register(STORE, Arc::clone(&volume) as Arc<dyn Volume>);

            start_rename_as_move(&engine, from, to, false, STORE, initiator)
                .await
                .expect("it starts");
            wait_until_async(WAIT, "the rename to settle with nobody answering", || {
                !sink.settled.lock_ignore_poison().is_empty()
            })
            .await;

            assert!(
                sink.conflicts.lock_ignore_poison().is_empty(),
                "{from:?} by {initiator:?}: nobody is asked"
            );
            for kept in [
                app_path!("/d/old/mine.txt"),
                app_path!("/d/new/theirs.txt"),
                app_path!("/d/old.bin"),
                app_path!("/d/new.bin"),
            ] {
                assert!(
                    volume.exists(kept).await,
                    "{from:?} by {initiator:?}: {kept:?} stays put"
                );
            }
            assert!(!volume.exists(app_path!("/d/new/mine.txt")).await, "nothing merged");
            let settled = sink.settled.lock_ignore_poison();
            let skipped = settled[0].skipped.as_ref().expect("a skip list");
            assert_eq!(skipped.total, 1, "{from:?}: the item that kept its name is named");
        }
    }
}
