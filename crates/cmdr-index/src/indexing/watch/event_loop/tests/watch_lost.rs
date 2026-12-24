//! How the live loop ends when its watcher's channel closes (a stop, or a watch the
//! OS ended on its own, #1363), or when its watcher dropped events (#1460).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;

use super::*;
use crate::indexing::hold::{HoldKind, VolumeWork};
use crate::indexing::reconcile::reconciler::EventReconciler;
use crate::indexing::watch::branches::{self, WatchScope};
use crate::indexing::writer::IndexWriter;

/// What the watcher under the loop does before the loop ends.
#[derive(Clone, Copy)]
enum WatcherFate {
    /// Its owner stops it: the channel closes with the ended flag down.
    Stopped,
    /// The OS ends the watch: the ended flag goes up, then the channel closes.
    Ended,
    /// Its bridge drops events and raises the overflow flag; the channel stays open.
    Overflowed,
}

/// Run a live loop over a watcher that meets `fate`, and return how the loop ended.
async fn end_of_a_loop(volume_id: &VolumeId, fate: WatcherFate) -> LiveLoopEnd {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("live-loop.db");
    IndexStore::open(&db_path).expect("open store");
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).expect("spawn writer");
    let (watcher, watched) = tokio::sync::mpsc::unbounded_channel();
    let volume = VolumeWork::for_test(volume_id);
    let reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        volume.child(HoldKind::LiveLoop),
    );
    let ended = Arc::new(AtomicBool::new(false));
    let overflow = Arc::new(AtomicBool::new(false));

    let live = crate::indexing::host::runtime::spawn(run_live_event_loop(
        watched,
        reconciler,
        writer.clone(),
        crate::NoopEventSink::shared(),
        LiveConfig {
            volume_id: volume_id.clone(),
            space: IndexPathSpace::root(),
            watcher_overflow: Some(Arc::clone(&overflow)),
            watch_ended: Some(Arc::clone(&ended)),
            scope: WatchScope::WholeVolume(branches::live_for(volume_id)),
            history_check: None,
        },
    ));
    let end = match fate {
        WatcherFate::Stopped | WatcherFate::Ended => {
            // The order a backend keeps: the flag goes up, THEN its sender drops.
            ended.store(matches!(fate, WatcherFate::Ended), Ordering::Release);
            drop(watcher);
            live.await.expect("the loop ends once its watcher's channel closes")
        }
        WatcherFate::Overflowed => {
            // The sender stays alive: a bridge that dropped events keeps running, so
            // only the loop's own flush tick can notice and end it.
            overflow.store(true, Ordering::Relaxed);
            let end = live.await.expect("the loop ends once it sees the overflow flag");
            drop(watcher);
            end
        }
    };
    drop(volume);
    writer.shutdown();
    end
}

/// #1363: a watch that died closed the channel the way a stop does, so the loop ended
/// owing nothing and the drive's index read live for the rest of the session.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_the_os_ended_asks_its_owner_for_a_re_arm() {
    assert!(matches!(
        end_of_a_loop(&test_volume_id("live-loop-test-watch-lost"), WatcherFate::Ended).await,
        LiveLoopEnd::WatchLost { .. }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_that_was_stopped_leaves_nothing_owed() {
    assert_eq!(
        end_of_a_loop(&test_volume_id("live-loop-test-watch-stopped"), WatcherFate::Stopped).await,
        LiveLoopEnd::Stopped
    );
}

/// #1460 / #1129: an overflow announced a rescan, then ended the loop as a stop, so no
/// rescan ran and the drive's index stopped following the disk for the session.
#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_that_dropped_events_asks_its_owner_for_a_rescan() {
    assert_eq!(
        end_of_a_loop(
            &test_volume_id("live-loop-test-watch-overflowed"),
            WatcherFate::Overflowed
        )
        .await,
        LiveLoopEnd::WatcherOverflow
    );
}
