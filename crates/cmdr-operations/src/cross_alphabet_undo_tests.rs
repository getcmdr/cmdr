//! Undo of a copy or a move between two volumes that spell names differently (#1244),
//! through the real journal and the real rollback gate. Each row's two ends name an item in
//! their OWN volume's alphabet: the undo looks for the landed file at the destination and for
//! the original at the source, and a name in the other side's alphabet is there on neither.
//!
//! Both landings merge into a folder that already holds a bystander, so an undo that reached
//! past its own files would take it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

use super::event_sinks::CollectorEventSink;
use super::journal;
use super::named_leaf_undo_tests::UndoRig;
use super::types::VolumeCopyConfig;
use super::{copy_volumes_with_progress, move_volumes_with_progress};

const FOLDER: &str = "d\u{10FEFF}";
const DEEPER: &str = "e\u{10E800}";
const FILE: &str = "x\u{10FE80}\u{10EFFF}.txt";
const BYSTANDER: &str = "theirs\u{10FEFF}.txt";

fn volume(kind: BackendKind) -> Arc<InMemoryVolume> {
    Arc::new(
        InMemoryVolume::new("v")
            .with_space_info(1_000_000, 900_000)
            .with_backend_kind(kind)
            .with_own_alphabet_only(),
    )
}

/// `/`-joined native `names` under the root, as `volume` spells them.
fn at(volume: &InMemoryVolume, names: &[&str]) -> AppPathBuf {
    names.iter().fold(app_path!("/").to_owned(), |dir, text| {
        let name = AppNameBuf::from_native_text(text, volume.namer()).expect("a plain name");
        dir.join(&name).expect("joins")
    })
}

/// Every file on `volume`, its path as native text.
async fn files(volume: &InMemoryVolume) -> BTreeMap<String, Vec<u8>> {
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
            let text = entry.path.native_text_in(volume.namer()).expect("text").into_owned();
            found.insert(text, bytes);
        }
    }
    found
}

async fn plant(volume: &InMemoryVolume, names: &[&str], bytes: &[u8]) -> AppPathBuf {
    let path = at(volume, names);
    let folder: &AppPath = path.parent().expect("a folder");
    volume.create_directory_all(folder).await.expect("its folder");
    volume.create_file(&path, bytes).await.expect("a file");
    path
}

/// A folder of such names three levels deep, and enough loose files that the copy takes its
/// concurrent driver too: the undo removes (or puts back) every one, and only those.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_across_alphabets_finds_every_item_and_only_those() {
    for (from, to) in [
        (BackendKind::Sftp, BackendKind::Smb),
        (BackendKind::Smb, BackendKind::Sftp),
    ] {
        for moving in [false, true] {
            for loose in [0, 3] {
                let what = format!("{from:?} to {to:?}, moving: {moving}, {loose} loose files");
                let rig = UndoRig::new();
                let (source, dest) = (volume(from), volume(to));
                rig.vm.register("src", Arc::clone(&source) as Arc<dyn Volume>);
                rig.vm.register("dst", Arc::clone(&dest) as Arc<dyn Volume>);
                plant(&source, &["src", FOLDER, FILE], b"top").await;
                plant(&source, &["src", FOLDER, DEEPER, FILE], b"deep").await;
                let mut sources = vec![at(&source, &["src", FOLDER])];
                for index in 0..loose {
                    sources.push(plant(&source, &["src", &format!("{index}{FILE}")], b"loose").await);
                }
                plant(&dest, &["dst", FOLDER, BYSTANDER], b"theirs").await;
                let (source_before, dest_before) = (files(&source).await, files(&dest).await);

                let op_id = "cross-alphabet";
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
                    sources.len() as u64,
                );
                let events = Arc::new(CollectorEventSink::new());
                let (from_volume, to_volume) = (
                    Arc::clone(&source) as Arc<dyn Volume>,
                    Arc::clone(&dest) as Arc<dyn Volume>,
                );
                let into = app_path!("/dst");
                let config = VolumeCopyConfig {
                    progress_interval_ms: 0,
                    ..VolumeCopyConfig::default()
                };
                let done = if moving {
                    move_volumes_with_progress(events, op_id, &state, from_volume, &sources, to_volume, into, &config)
                        .await
                } else {
                    copy_volumes_with_progress(events, op_id, &state, from_volume, &sources, to_volume, into, &config)
                        .await
                };
                done.unwrap_or_else(|e| panic!("{what}: {:?}", e.error));
                journal::finalize_op_recorded(state.scope(), kind, ExecutionStatus::Done, &state.endings);
                assert_eq!(files(&dest).await.len(), dest_before.len() + 2 + loose, "{what}");
                assert_eq!(files(&source).await.is_empty(), moving, "{what}");

                let report = rig.undo(op_id).await;

                assert_eq!(report.skipped, 0, "{what}: {report:?}");
                assert_eq!(files(&dest).await, dest_before, "{what}");
                assert_eq!(files(&source).await, source_before, "{what}");
            }
        }
    }
}
