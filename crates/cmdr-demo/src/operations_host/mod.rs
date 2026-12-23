//! The write engine's demo host: `cmdr-operations` and the operation log over
//! the page's one in-memory volume, answering the desktop's write, queue, and
//! undo commands by their Tauri names. The mirror of
//! `apps/desktop/src-tauri/src/operations_host/`: seams (`volumes.rs`,
//! `events.rs`), per-op sinks (`sinks.rs`), event names (`wire.rs`), and the
//! thin command layer the desktop keeps in `commands/` (`commands/` here).
//!
//! The volume models one device (`crate::commands::Demo::new` sets its options):
//! synthetic content, shared bandwidth, a breath every slice, live free space,
//! and pane patches. `DETAILS.md` § "Writes".

mod commands;
#[cfg(all(test, not(target_family = "wasm")))]
mod commands_test;
mod events;
#[cfg(test)]
mod golden_test;
mod sinks;
mod volumes;
pub(crate) mod wire;

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_collation::NameCollator;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_listing::Listings;
use cmdr_operation_log::OperationLog;
use cmdr_operations::host::{NameOrder, OperationIndex};
use cmdr_operations::{OperationEventSink, Operations};

use crate::events::EventSink;

/// The engine over the page's one volume, and where its events go.
#[derive(Clone)]
pub struct DemoOperations {
    engine: Operations,
    volume_id: String,
    volume: Arc<dyn Volume>,
    /// The registry the engine resolves volume ids through.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the golden replay registers more volumes")
    )]
    volumes: Arc<volumes::DemoVolumes>,
    sink: Arc<dyn EventSink>,
    log_db: Arc<LogDb>,
    /// The visitor's home folder, which a sent `~` names (the desktop's `expand_tilde`).
    home: Option<String>,
}

impl DemoOperations {
    /// The write engine over `volume` (filed under `volume_id`), on `volume_host`
    /// (which carries the panes), sorting names as `listings` does, sizing
    /// folders through `index`, journaling into a fresh operation log, and
    /// guarding `home` (the visitor's `/Users/you`) against delete and trash.
    #[allow(
        clippy::too_many_arguments,
        reason = "the host's seams, each its own value; a struct would only rename them"
    )]
    pub(crate) fn new(
        volume_id: String,
        volume: Arc<dyn Volume>,
        volume_host: VolumeHost,
        listings: &Listings,
        index: Arc<dyn OperationIndex>,
        sink: Arc<dyn EventSink>,
        home: Option<String>,
    ) -> Self {
        let volumes = Arc::new(volumes::DemoVolumes::new(volume_id.clone(), Arc::clone(&volume)));
        let registry = Arc::clone(&volumes);
        let events = Arc::new(events::DemoEngineEvents {
            sink: Arc::clone(&sink),
        });
        let log = OperationLog::detached();
        let log_db = Arc::new(LogDb {
            path: log_db_path(),
            #[cfg(not(target_family = "wasm"))]
            log: log.clone(),
        });
        // A log that can't open leaves the demo without undo, never without its
        // file operations (the app makes the same call).
        if let Err(e) = log.open(&log_db.path, &|_| None) {
            log::warn!(target: "operation_log", "the demo's operation log didn't open: {e}");
        }
        // As the app's `operation_log_host::start`. The inline writer builds a fresh
        // journal's indexes inside `open`, so this fires at once; the event keeps the
        // wire the app's.
        let ready_sink = Arc::clone(&sink);
        log.tree_backfills().when_indexes_settled(Box::new(move || {
            wire::emit(
                &*ready_sink,
                wire::OPERATION_LOG_TREE_INDEXES_SETTLED,
                &wire::OperationLogTreeIndexesSettled {},
            );
        }));
        let mut builder = Operations::builder(volumes, events)
            .volume_host(volume_host)
            .operation_log(log)
            .index(index)
            .name_order(Arc::new(PaneNameOrder {
                listings: listings.clone(),
            }));
        if let Some(home) = &home {
            // The guard compares typed sources with the typed home (the page has no disk).
            if let Ok(typed) = crate::invoke::demo_path(home) {
                builder = builder.home_folder_on_volume(typed);
            }
        }
        let home_text = home;
        let engine = builder.build();
        // Unpersisted on purpose: a page has nowhere to keep a ledger across
        // reloads, and an in-memory volume loses its leftovers with it.
        let _ = engine.claim_ledger(None);
        Self {
            engine,
            volume_id,
            volume,
            volumes: registry,
            sink,
            log_db,
            home: home_text,
        }
    }

    /// The engine itself, for a caller driving its entry points directly (the
    /// golden replay, the Multi-Rename host's apply).
    pub(crate) fn engine(&self) -> &Operations {
        &self.engine
    }

    /// The operation log's database.
    #[cfg(test)]
    pub(crate) fn log_db(&self) -> &std::path::Path {
        &self.log_db.path
    }

    /// Files another volume beside the page's.
    #[cfg(test)]
    pub(crate) fn register_volume(&self, volume_id: &str, volume: Arc<dyn Volume>) {
        self.volumes.register(volume_id, volume);
    }

    /// Whether [`Self::invoke`] answers `command`.
    pub fn handles(command: &str) -> bool {
        commands::handles(command)
    }

    /// Every command [`Self::invoke`] answers, by its Tauri name.
    pub fn commands() -> impl Iterator<Item = &'static str> {
        commands::names()
    }

    /// A fresh sink for one operation.
    pub(crate) fn op_sink(&self) -> Arc<dyn OperationEventSink> {
        Arc::new(sinks::DemoOperationSink {
            sink: Arc::clone(&self.sink),
            engine: self.engine.clone(),
        })
    }
}

/// The panes' collator, asked per call as the desktop's `AppNameOrder` does.
struct PaneNameOrder {
    listings: Listings,
}

impl NameOrder for PaneNameOrder {
    fn collator(&self) -> Arc<NameCollator> {
        self.listings.collator()
    }
}

/// The operation log's database. Natively it's a scratch file, removed (with its
/// WAL and shared-memory files) once the last clone of its host is gone; the
/// browser's is in memory and needs nothing.
struct LogDb {
    path: PathBuf,
    #[cfg(not(target_family = "wasm"))]
    log: OperationLog,
}

#[cfg(not(target_family = "wasm"))]
impl Drop for LogDb {
    fn drop(&mut self) {
        // The writer first: until its thread closes the database, SQLite can write
        // the files back, and Windows refuses to delete an open one.
        if let Some(writer) = self.log.writer() {
            writer.shutdown();
        }
        remove_log_files(&self.path);
    }
}

/// Removes the database at `path` with the two files SQLite keeps beside it.
#[cfg(not(target_family = "wasm"))]
fn remove_log_files(path: &std::path::Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        // Absent is the usual case; anything else surfaces when an engine opens it.
        let _ = std::fs::remove_file(file);
    }
}

/// Where the demo's operation log lives: a path on SQLite's in-memory VFS in the
/// browser (gone on reload, like the volume), a scratch file natively (tests).
/// Numbered per engine, so two in one module (the golden replay's wasm tests)
/// never share a journal.
///
/// Natively the name carries the process id, and the OS reuses those: a scratch
/// file a killed test run left days ago under the same id would open as this engine's
/// journal, history and all. So a stale one (with its WAL and shared-memory
/// files) goes before the engine opens it, and every engine starts empty, as it
/// does in the browser.
fn log_db_path() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    #[cfg(target_family = "wasm")]
    {
        PathBuf::from(format!(
            "/demo/operation-log-{}.db",
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let path = std::env::temp_dir().join(format!(
            "cmdr-demo-operation-log-{}-{}.db",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        remove_log_files(&path);
        path
    }
}
