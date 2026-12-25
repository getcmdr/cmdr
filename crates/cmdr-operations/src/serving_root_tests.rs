//! #1905: a write named at one of a share's roots (`//server/share/`) while another serves it
//! (`Z:/`). Both spell the same files, so the write reaches them, and never takes one file for two.

use std::sync::Arc;
use std::time::Duration;

use super::event_sinks::CollectorEventSink;
use super::testing::TestOperations;
use super::types::{ConflictResolution, VolumeCopyConfig, WriteOperationConfig};
use super::{OperationEventSink, RenameTarget};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_fs::volume::{InMemoryVolume, Volume, smb_volume_id};
use cmdr_operation_log::types::Initiator;

/// The share's active root and its other one, which on Windows are a letter and the UNC root. This
/// host's own spelling elsewhere, where the engine holds no Windows path.
#[cfg(windows)]
const ROOTS: (&str, &str) = ("Z:", "//testnas.local/public");
#[cfg(not(windows))]
const ROOTS: (&str, &str) = ("/mnt/z", "/mnt/unc/public");
const LIVE: &str = ROOTS.0;
const OTHER: &str = ROOTS.1;
const BYTES: &[u8] = b"the only copy";

fn at(text: &str) -> AppPathBuf {
    AppPathBuf::from_wire(text).expect("an app path")
}

/// A share served at `Z:/`, holding `docs/a.txt`, also known at its UNC root.
struct Share {
    engine: TestOperations,
    id: String,
    volume: Arc<InMemoryVolume>,
    events: Arc<CollectorEventSink>,
}

impl Share {
    async fn new() -> Self {
        let engine = TestOperations::new();
        let id = smb_volume_id("testnas.local", 445, "public").to_string();
        let volume = Arc::new(
            InMemoryVolume::new("public")
                .with_root(format!("{LIVE}/"))
                .with_lane_key(id.clone()),
        );
        volume
            .create_directory(&at(&format!("{LIVE}/docs")))
            .await
            .expect("docs");
        volume
            .create_file(&at(&format!("{LIVE}/docs/a.txt")), BYTES)
            .await
            .expect("a.txt");
        engine.volumes().register(&id, Arc::clone(&volume) as Arc<dyn Volume>);
        engine.volumes().reach_share_at(
            &id,
            RootMove {
                live: format!("{LIVE}/"),
                earlier: vec![format!("{OTHER}/")],
            },
        );
        let events = Arc::new(CollectorEventSink::new());
        let share = Self {
            engine,
            id,
            volume,
            events,
        };
        assert_eq!(
            share.bytes_at("docs/a.txt").await.as_deref(),
            Some(BYTES),
            "precondition"
        );
        share
    }

    fn sink(&self) -> Arc<dyn OperationEventSink> {
        Arc::clone(&self.events) as _
    }

    async fn settled(&self) {
        wait_until_async(Duration::from_secs(10), "the operation to settle", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    async fn bytes_at(&self, below: &str) -> Option<Vec<u8>> {
        let mut stream = self
            .volume
            .open_read_stream(&at(&format!("{LIVE}/{below}")))
            .await
            .ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk.expect("reads"));
        }
        Some(bytes)
    }

    async fn moves(&self, source: &str, dest: &str) -> bool {
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        };
        let started = self
            .engine
            .start_volume_move(
                self.sink(),
                self.id.clone(),
                vec![at(source)],
                self.id.clone(),
                dest.to_string(),
                config,
                Initiator::User,
                None,
            )
            .await;
        if started.is_ok() {
            self.settled().await;
        }
        started.is_ok()
    }
}

/// ❗ It read as already gone: the delete said it was done and the file stayed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_named_at_the_other_root_deletes_the_file() {
    let share = Share::new().await;
    share
        .engine
        .delete_files_start(
            share.sink(),
            vec![at(&format!("{OTHER}/docs/a.txt"))],
            WriteOperationConfig::default(),
            Some(share.id.clone()),
            Initiator::User,
            None,
        )
        .await
        .expect("starts");
    share.settled().await;
    let already_gone = share.events.complete.lock_ignore_poison()[0].already_gone.clone();
    assert_eq!(already_gone, None);
    assert_eq!(share.bytes_at("docs/a.txt").await, None);
}

/// ❗ The file must outlive a move onto itself, whichever end is spelled at which root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_onto_itself_under_the_other_root_keeps_the_file() {
    for (source, dest) in [
        (format!("{OTHER}/docs/a.txt"), format!("{LIVE}/docs")),
        (format!("{LIVE}/docs/a.txt"), format!("{OTHER}/docs")),
        (format!("{OTHER}/docs/a.txt"), format!("{OTHER}/docs")),
        (format!("{OTHER}/docs/a.txt"), "/docs".to_string()),
    ] {
        let share = Share::new().await;
        assert!(share.moves(&source, &dest).await, "{source} to {dest} starts");
        assert!(
            share.events.errors.lock_ignore_poison().is_empty(),
            "{source} to {dest}"
        );
        assert_eq!(
            share.bytes_at("docs/a.txt").await.as_deref(),
            Some(BYTES),
            "{source} to {dest}"
        );
    }
}

/// ❗ Nor may a folder go into itself through the other root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_never_moves_into_itself_under_the_other_root() {
    let share = Share::new().await;
    share
        .moves(&format!("{OTHER}/docs"), &format!("{LIVE}/docs/inner"))
        .await;
    assert_eq!(share.bytes_at("docs/a.txt").await.as_deref(), Some(BYTES));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_between_the_two_roots_lands() {
    let share = Share::new().await;
    assert!(
        share
            .moves(&format!("{LIVE}/docs/a.txt"), &format!("{OTHER}/other"))
            .await
    );
    assert_eq!(share.bytes_at("other/a.txt").await.as_deref(), Some(BYTES));
    assert_eq!(share.bytes_at("docs/a.txt").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_and_a_new_folder_named_at_the_other_root_land() {
    let share = Share::new().await;
    let from = at(&format!("{OTHER}/docs/a.txt"));
    share
        .engine
        .rename_managed(
            from,
            RenameTarget::edited_name("b.txt"),
            false,
            share.id.clone(),
            Initiator::User,
        )
        .await
        .expect("renames");
    assert_eq!(share.bytes_at("docs/b.txt").await.as_deref(), Some(BYTES));
    share
        .engine
        .create_directory_managed(
            Some(share.id.clone()),
            at(&format!("{OTHER}/docs")),
            "new".into(),
            Initiator::User,
        )
        .await
        .expect("creates");
    assert!(share.volume.exists(&at(&format!("{LIVE}/docs/new"))).await);
}

/// The host's rebase of a disk (a stick back on another letter) is for tabs and undos: a start
/// takes such a volume's paths as sent.
#[tokio::test]
async fn any_other_volumes_paths_stay_as_sent() {
    let engine = TestOperations::new();
    let roots = RootMove {
        live: format!("{LIVE}/"),
        earlier: vec![format!("{OTHER}/")],
    };
    engine.volumes().move_root("vol-stick", roots);
    let sent = at(&format!("{OTHER}/a"));
    assert_eq!(engine.serving_root("vol-stick").await.place(sent.clone()), sent);
}
