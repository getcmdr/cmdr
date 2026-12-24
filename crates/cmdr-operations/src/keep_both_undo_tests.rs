//! Undo of a copy or a move that kept both, where the number "Keep both" would take is another
//! incoming file's (#2397): the history names each file as it really landed, so the undo takes
//! back (or home) exactly those, and nothing the person had at a name nobody took.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

use super::event_sinks::CollectorEventSink;
use super::journal;
use super::named_leaf_undo_tests::UndoRig;
use super::types::{ConflictResolution, VolumeCopyConfig};
use super::{copy_volumes_with_progress, move_volumes_with_progress};

/// Clashes at the top level, inside a merged folder, and in a second folder that brings a number
/// the first one was given.
const INCOMING: [&str; 7] = [
    "/x/a.txt",
    "/x/a (1).txt",
    "/x/album/b.txt",
    "/x/album/b (1).txt",
    "/x/album/c.txt",
    "/y/album/c (1).txt",
    "/y/album/d.txt",
];
const PICKED: [&str; 4] = ["/x/a.txt", "/x/a (1).txt", "/x/album", "/y/album"];
const THERE: [&str; 4] = [
    "/dst/a.txt",
    "/dst/album/b.txt",
    "/dst/album/b (3).txt",
    "/dst/album/c.txt",
];

async fn volume_with(paths: &[&str], content: &str) -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new("v").with_space_info(1_000_000, 900_000);
    for path in paths {
        let path = AppPath::from_normalized(path).expect("a canonical path");
        let folder = path.parent().expect("a folder");
        volume.create_directory_all(folder).await.expect("its folder");
        let content = format!("{content} {}", path.wire());
        volume.create_file(path, content.as_bytes()).await.expect("a file");
    }
    Arc::new(volume)
}

/// Every file on `volume` with what's in it.
async fn files(volume: &InMemoryVolume) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![app_path!("/").to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in volume.list_directory(&folder, None).await.expect("lists") {
            if entry.is_directory {
                folders.push(entry.path.clone());
                continue;
            }
            let mut stream = volume.open_read_stream(&entry.path).await.expect("opens");
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next_chunk().await {
                bytes.extend(chunk.expect("a chunk"));
            }
            let content = String::from_utf8(bytes).expect("text");
            found.insert(entry.path.wire().into_owned(), content);
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_keep_both_takes_every_file_from_the_name_it_landed_under() {
    for moving in [false, true] {
        let rig = UndoRig::new();
        let source = volume_with(&INCOMING, "incoming").await;
        let dest = volume_with(&THERE, "theirs").await;
        rig.vm.register("src", Arc::clone(&source) as Arc<dyn Volume>);
        rig.vm.register("dst", Arc::clone(&dest) as Arc<dyn Volume>);
        let (source_before, dest_before) = (files(&source).await, files(&dest).await);
        let picked = crate::testing::app_path_bufs(PICKED);

        let op_id = "keep-both";
        let state = rig.engine.new_operation_state(Duration::ZERO);
        let state = Arc::new(state.with_journal_volumes("src".into(), "dst".into()));
        let kind = if moving { OpKind::Move } else { OpKind::Copy };
        journal::open_volume_op(
            state.scope(),
            &OperationId::from_wire(op_id),
            kind,
            Initiator::User,
            "src",
            Some("dst"),
            picked.len() as u64,
        );
        let events = Arc::new(CollectorEventSink::new());
        let (from, to) = (
            Arc::clone(&source) as Arc<dyn Volume>,
            Arc::clone(&dest) as Arc<dyn Volume>,
        );
        let into = app_path!("/dst");
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Rename,
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        };
        let done = if moving {
            move_volumes_with_progress(events, op_id, &state, from, &picked, to, into, &config).await
        } else {
            copy_volumes_with_progress(events, op_id, &state, from, &picked, to, into, &config).await
        };
        done.unwrap_or_else(|e| panic!("moving: {moving}: {:?}", e.error));
        journal::finalize_op(state.scope(), kind, ExecutionStatus::Done);
        let landed = files(&dest).await;
        assert_eq!(
            landed.len(),
            dest_before.len() + INCOMING.len(),
            "moving: {moving}: {landed:#?}"
        );
        assert_eq!(landed["/dst/a (1).txt"], "incoming /x/a (1).txt", "moving: {moving}");
        assert_eq!(landed["/dst/a (2).txt"], "incoming /x/a.txt", "moving: {moving}");

        let report = rig.undo(op_id).await;

        assert_eq!(report.skipped, 0, "moving: {moving}: {report:?}");
        assert_eq!(files(&dest).await, dest_before, "moving: {moving}");
        assert_eq!(files(&source).await, source_before, "moving: {moving}");
    }
}
