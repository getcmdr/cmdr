//! A rig for the sync cells: in-memory volumes registered under ids of their own in
//! the app's volume manager, a session store on the test's runtime, and a collecting
//! emitter.

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_sync::model::{CompareOptions, SyncMode};
use cmdr_sync::presets::SyncLocation;

use super::error::SyncError;
use super::session::{Emit, SyncSessions, resolve_sides};
use super::wire::{SyncEvent, SyncReady};
use crate::ignore_poison::IgnorePoison;
use crate::settings::SyncSettings;

/// An in-memory disk under an id of its own, with its folders and files made by path.
pub(crate) struct Disk {
    pub id: String,
    pub volume: Arc<InMemoryVolume>,
}

impl Disk {
    /// A fresh volume, registered in the app's volume manager. It lists a missing
    /// folder as a disk does (`NotFound`), not as an empty one.
    pub(crate) fn new(tag: &str) -> Self {
        Self::of(tag, InMemoryVolume::new(tag).with_held_folders_only())
    }

    /// `volume`, given room and a lane of its own, registered under a fresh id.
    pub(crate) fn of(tag: &str, volume: InMemoryVolume) -> Self {
        let id = format!("sync-test-{tag}-{}", uuid::Uuid::new_v4());
        let volume = Arc::new(volume.with_space_info(10_000_000, 9_000_000).with_lane_key(&id));
        crate::file_system::volume::manager::get_volume_manager().register(
            &cmdr_fs::testing::test_volume_id(&id),
            Arc::clone(&volume) as Arc<dyn Volume>,
        );
        Self { id, volume }
    }

    /// A folder at `path`, its parents made.
    pub(crate) async fn dir(&self, path: &str) {
        self.volume.create_directory_all(&app(path)).await.expect("a folder");
    }

    /// A file at `path` holding `bytes`, dated `mtime` seconds, its parents made.
    pub(crate) async fn file(&self, path: &str, bytes: &[u8], mtime: u64) {
        if let Some((parent, _)) = path.rsplit_once('/')
            && !parent.is_empty()
        {
            self.dir(parent).await;
        }
        self.volume
            .import_file_at(&app(path), bytes.to_vec(), Some(mtime))
            .await
            .expect("a file");
    }

    /// The file's bytes, or `None` when nothing's there.
    pub(crate) async fn read(&self, path: &str) -> Option<Vec<u8>> {
        let mut stream = self.volume.open_read_stream(&app(path)).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk.ok()?);
        }
        Some(bytes)
    }

    /// Whether anything is at `path`.
    pub(crate) async fn has(&self, path: &str) -> bool {
        self.volume.get_metadata(&app(path)).await.is_ok()
    }

    /// The folder at `path` as a sync location.
    pub(crate) fn at(&self, path: &str) -> SyncLocation {
        SyncLocation {
            volume_id: self.id.clone(),
            path: path.to_string(),
        }
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        crate::file_system::volume::manager::get_volume_manager().unregister(&self.id);
    }
}

/// `text` as an app path.
pub(crate) fn app(text: &str) -> AppPathBuf {
    crate::commands::wire_path::read_on_volume(text).expect("an app path")
}

/// The events a session sent.
#[derive(Default)]
pub(crate) struct Heard(Mutex<Vec<SyncEvent>>);

impl Heard {
    pub(crate) fn emit(self: &Arc<Self>) -> Emit {
        let heard = Arc::clone(self);
        Arc::new(move |event| heard.0.lock_ignore_poison().push(event))
    }

    pub(crate) fn sync_events(&self) -> Vec<SyncEvent> {
        self.0.lock_ignore_poison().clone()
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "a test runs on tokio's runtime; the app hands the store Tauri's"
)]
pub(crate) fn store() -> SyncSessions {
    SyncSessions::new(tokio::runtime::Handle::current(), 16)
}

/// A session over `left` and `right`, and its first answer.
pub(crate) async fn opened(
    sessions: &SyncSessions,
    left: SyncLocation,
    right: SyncLocation,
    mode: SyncMode,
    options: CompareOptions,
) -> (String, Result<SyncReady, SyncError>) {
    opened_as(sessions, left, right, mode, options, None).await
}

/// [`opened`], under the proposal a dialog carries (`None` for a person's own).
pub(crate) async fn opened_as(
    sessions: &SyncSessions,
    left: SyncLocation,
    right: SyncLocation,
    mode: SyncMode,
    options: CompareOptions,
    proposal: Option<&str>,
) -> (String, Result<SyncReady, SyncError>) {
    let heard = Arc::new(Heard::default());
    let (left, right) = resolve_sides(&left, &right).await.expect("both sides resolve");
    let id = sessions.open(left, right, mode, options, proposal, heard.emit());
    let ready = sessions.wait_ready(&id, SyncSettings::default()).await;
    (id, ready)
}

/// The default options, hidden entries included where a cell asks.
pub(crate) fn options() -> CompareOptions {
    CompareOptions::default()
}

/// The session's comparison generation, as its rows answer it.
pub(crate) fn generation(sessions: &SyncSessions, id: &str) -> u32 {
    sessions.rows(id, 0, 0).expect("the rows").generation
}
