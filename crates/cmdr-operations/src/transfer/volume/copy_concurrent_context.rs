//! What every stage of the concurrent driver works from ([`ConcurrentCopy`]): the caller's
//! volumes, policy, shared counters, and rollback ledgers. The stages are `copy_concurrent.rs`
//! (the window), `copy_concurrent_source.rs`, `copy_concurrent_task.rs`, and
//! `copy_concurrent_settle.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::Duration;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::state::WriteOperationState;
use super::super::super::types::VolumeCopyConfig;
use super::super::dest_name_index::DestNameIndex;
use super::super::transfer_driver::LeafProgressLedger;
use super::super::transfer_probe::OperationProbe;
use super::copy::CopyCells;
use super::preflight::SourceHint;
use crate::rt::Instant;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

/// Everything the concurrent driver needs from its caller.
///
/// The `Arc` fields are clones of `copy_volumes_with_progress`'s own shared
/// counters and ledgers, so the caller keeps reading and unwrapping them after
/// the driver returns.
pub(super) struct ConcurrentCopy<'a> {
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) operation_id: &'a str,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) source_volume: Arc<dyn Volume>,
    pub(super) source_paths: &'a [AppPathBuf],
    pub(super) dest_volume: Arc<dyn Volume>,
    pub(super) dest_path: &'a AppPath,
    pub(super) config: &'a VolumeCopyConfig,
    /// Window width, from `transfer_concurrency`.
    pub(super) concurrency: usize,
    /// The operation's file-copy window, the same width as `concurrency` and
    /// shared with every merge walker under it. A top-level FILE task takes a
    /// permit for its own write, and a DIRECTORY task's leaves take theirs, so
    /// the operation never has more than `concurrency` files in flight no matter
    /// how the batch is shaped. ❌ Never a second, per-walker width: `W` sources
    /// × `W` leaves is `W²` files on one connection.
    pub(super) file_window: super::merge_ctx::FileWindow,
    /// The destination directory was created by THIS operation (Phase 0.5), so
    /// nothing the user already had can be inside it and every pre-check is a
    /// guaranteed miss.
    pub(super) dest_dir_is_ours: bool,
    /// The one destination listing Phase 0.6 already paid for, indexed for name
    /// lookups. `None` ⇒ probe per file.
    pub(super) dest_index: &'a Option<DestNameIndex>,
    pub(super) pre_skip_paths: &'a HashSet<AppPathBuf>,
    pub(super) source_hints: &'a HashMap<AppPathBuf, SourceHint>,
    pub(super) progress_interval: Duration,
    /// Real (source, dest) volume ids for the operation-log journal. `None` for
    /// the both-local shortcut and in tests that install no journal.
    pub(super) journal_volumes: &'a Option<(String, String)>,
    pub(super) op_probe: &'a Option<Arc<OperationProbe>>,
    pub(super) leaf_ledger: Arc<LeafProgressLedger>,
    pub(super) files_skipped_atomic: Arc<AtomicUsize>,
    pub(super) bytes_skipped_atomic: Arc<AtomicU64>,
    pub(super) last_progress_mutex: Arc<std::sync::Mutex<Instant>>,
    pub(super) cells: CopyCells,
}
