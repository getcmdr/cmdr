//! What a comparison has to prove where a server gives no file ids: that "the copy" isn't the original,
//! reached another way.

use std::future::Future;
use std::pin::Pin;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_buf};
use cmdr_fs::file_identity::FileId;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, NodeIdentity, VolumeError};
use cmdr_operation_log::types::OperationId;

/// One connection to a server that numbers no file. Two of them can lead to one tree.
struct Connection {
    inner: Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for Connection, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn node_identity<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<NodeIdentity>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(None) })
    }
    fn reached_node<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        Box::pin(async { None })
    }
});

/// Whether `a.txt` on `source` and on `destination` compare as two files of the same bytes.
async fn are_the_same(source: &Arc<dyn Volume>, destination: &Arc<dyn Volume>) -> bool {
    let engine = TestOperations::new();
    let state = engine.new_state();
    let events = CollectorEventSink::new();
    let id = OperationId::from_wire("op-the-rest");
    let pair = InBoth {
        original: app_path_buf("/a.txt"),
        copy: app_path_buf("/a.txt"),
        size: 9,
        link_to: None,
    };
    let progress = ComparingProgress::new(&events, &state, &id, (1, pair.size));
    let compared = compare(&state, source, destination, &pair.original, &pair, &progress).await;
    assert!(!events.progress.lock_ignore_poison().is_empty());
    matches!(compared, Compared::Same { .. })
}

fn connect(server: &Arc<dyn Volume>) -> Arc<dyn Volume> {
    Arc::new(Connection {
        inner: Arc::clone(server),
    })
}

/// A server holding `a.txt`, dated so that a copy elsewhere can carry the same date.
async fn server(name: &str) -> Arc<dyn Volume> {
    let volume = InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000);
    let path = app_path_buf("/a.txt");
    volume.create_file(&path, b"the bytes").await.expect("a file");
    volume.set_modified_at(&path, Some(1_735_689_600));
    Arc::new(volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_file_by_two_routes_never_counts_as_two() {
    let share = server("share").await;
    let (one, other) = (connect(&share), connect(&share));

    assert!(!are_the_same(&one, &other).await, "❗ the copy IS the original");

    let left = share.list_directory(&app_path_buf("/"), None).await.expect("lists");
    assert_eq!(left.len(), 1, "no scratch file stays: {left:?}");
}

/// The control: the same bytes on another server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_bytes_on_two_servers_are_two_files() {
    let (source, destination) = (connect(&server("one").await), connect(&server("two").await));
    assert!(are_the_same(&source, &destination).await);
}
