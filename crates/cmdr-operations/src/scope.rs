//! What one operation reaches its engine through: [`OpScope`].
//!
//! Built by the engine when the operation is (a managed op's rides on its
//! `WriteOperationState`, an instant op's is built beside `run_instant`), so
//! code deep inside an operation asks its scope for the host's seams, the status
//! cache, and its own journal, never a process-wide slot. A scope holds parts of
//! the engine, never the engine itself: the engine's registry holds the states
//! that hold the scopes, so a scope holding the engine would be a cycle.
//!
//! ❌ A missing scope never falls back to a detached log or another engine's:
//! that silently drops undo rows.

use cmdr_fs::volume::{VolumeId, root_volume_id_ref};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use cmdr_operation_log::types::OperationId;
use cmdr_operation_log::writer::OpenOperation;
use cmdr_operation_log::{JobNote, OpJournal, OperationLog};

use super::EngineStores;
use super::host::EngineHost;
use super::status_cache::StatusCache;

/// One operation's handle on its engine: the host's seams, the status cache,
/// the engine's stores, and the operation's journal once it opened.
pub(crate) struct OpScope {
    host: Arc<EngineHost>,
    status: Arc<StatusCache>,
    stores: Arc<EngineStores>,
    operation_log: OperationLog,
    /// Set once, when the operation opens its journal row. Unset for an
    /// operation that never opened one (a queued op cancelled before it ran, a
    /// direct-call test), whose record points then journal nothing.
    journal: OnceLock<OpJournal>,
    /// What the operation's queue row says, noted in its journal as that opens: set once, when it
    /// joins the queue. Unset for one the queue never lists.
    job: OnceLock<JobNote>,
    /// The log has it as waiting, until it opens its journal or leaves the queue.
    noted_waiting: AtomicBool,
    /// Whether this operation's rows record which node each item landed as,
    /// decided once from the destination's filesystem
    /// ([`Self::records_landed_nodes`]).
    landed_nodes: OnceLock<bool>,
    /// The two volumes a LOCAL-engine transfer runs between, each id with its
    /// root, set once by a both-local transfer between two volumes
    /// ([`Self::journal_local_sides`]); unset, every end is the local disk's `root`.
    local_sides: OnceLock<[(VolumeId, PathBuf); 2]>,
    /// Holds this operation's next safe-overwrite between its two renames,
    /// once its test arms it.
    #[cfg(test)]
    aside_park: super::overwrite::aside_park::AsideParkSlot,
    /// Runs before each one-step replace of a local landing (`overwrite.rs`).
    #[cfg(test)]
    replace_hook: super::overwrite::aside_park::ReplaceHook,
    /// Which local renames get no answer (`unanswered_rename.rs`).
    #[cfg(test)]
    lost_answers: super::unanswered_rename::lost::LostAnswers,
    /// The error this operation's local link creation answers instead of
    /// making the link, once its test arms it: a drive that holds no links, or a
    /// folder that refuses the write.
    #[cfg(test)]
    link_refusal: std::sync::Mutex<Option<fn() -> std::io::Error>>,
}

impl OpScope {
    pub(super) fn new(
        host: Arc<EngineHost>,
        status: Arc<StatusCache>,
        stores: Arc<EngineStores>,
        operation_log: OperationLog,
    ) -> Self {
        Self {
            host,
            status,
            stores,
            operation_log,
            journal: OnceLock::new(),
            job: OnceLock::new(),
            noted_waiting: AtomicBool::new(false),
            landed_nodes: OnceLock::new(),
            local_sides: OnceLock::new(),
            #[cfg(test)]
            aside_park: Default::default(),
            #[cfg(test)]
            replace_hook: Default::default(),
            #[cfg(test)]
            lost_answers: Default::default(),
            #[cfg(test)]
            link_refusal: Default::default(),
        }
    }

    /// A fresh scope on the same engine, with no journal opened yet: what one
    /// part of a compound operation journals through as an operation of its
    /// own (`state/child.rs`). It notes the whole's job: a person started one.
    pub(super) fn sibling(&self) -> Self {
        let sibling = Self::new(
            Arc::clone(&self.host),
            Arc::clone(&self.status),
            Arc::clone(&self.stores),
            self.operation_log.clone(),
        );
        if let Some(job) = self.job.get() {
            sibling.note_job(job.clone());
        }
        sibling
    }

    /// Hear what the operation's queue row says, before its journal opens. A second call keeps the first.
    pub(super) fn note_job(&self, job: JobNote) {
        let _ = self.job.set(job);
    }

    /// The operation waits, for its turn or for its scan: it has no row in the log yet, so what a crash
    /// would keep from ever starting is noted beside them (`interrupted_jobs.rs`). A log that's off notes
    /// nothing.
    pub(super) fn note_waiting(&self) {
        if self.operation_log.would_journal()
            && let (Some(job), Some(writer)) = (self.job.get(), self.operation_log.writer())
        {
            self.noted_waiting.store(true, Ordering::SeqCst);
            writer.note_job(&job.run, job.clone());
        }
    }

    /// The operation left the queue. One that began has a row, whose note ended the waiting.
    pub(super) fn left_the_queue(&self) {
        if self.noted_waiting.swap(false, Ordering::SeqCst)
            && let Some(job) = self.job.get()
        {
            self.note_stopped(&job.run);
        }
    }

    /// Somebody stopped `operation_id`, or quit over it: a crash before it wound down is no news to
    /// them (`interrupted_jobs.rs`). ❗ By id, not by this scope's journal: a synchronize run opens none.
    pub(super) fn note_stopped(&self, operation_id: &OperationId) {
        if let Some(writer) = self.operation_log.writer() {
            writer.note_stopped(operation_id);
        }
    }

    /// Everything the engine reaches its host through.
    pub(crate) fn host(&self) -> &EngineHost {
        &self.host
    }

    /// The same host, shared, for work that outlives this call (a listener,
    /// a background loop), which holds it weakly.
    pub(super) fn host_arc(&self) -> &Arc<EngineHost> {
        &self.host
    }

    /// The engine's status cache.
    pub(super) fn status(&self) -> &StatusCache {
        &self.status
    }

    /// The engine's stores: previews, the in-flight ledger, outages, probes.
    pub(super) fn stores(&self) -> &EngineStores {
        &self.stores
    }

    /// Opens this operation's journal row, deciding once whether it's journaled.
    /// A second open keeps the first: an operation has one row.
    pub(super) fn open_journal(&self, open: OpenOperation) {
        let mut opened_now = false;
        let op_id = open.op_id.clone();
        self.journal.get_or_init(|| {
            opened_now = true;
            self.operation_log.journal_open(open)
        });
        if !opened_now {
            log::warn!(target: "operation_log", "an operation opened its journal twice; keeping the first");
            return;
        }
        if let (Some(job), true) = (self.job.get(), self.journal().is_some_and(OpJournal::is_recording))
            && let Some(writer) = self.operation_log.writer()
        {
            writer.note_job(&op_id, job.clone());
            self.noted_waiting.store(false, Ordering::SeqCst);
        }
    }

    /// Journal this local-engine transfer's rows under the volumes it runs between,
    /// `source` and `destination` (each an id and its root): a both-local transfer
    /// between two volumes (a Mac and its USB drive, Windows' `C:` and `D:`) runs on
    /// the local engine, and a row must name a volume that reaches it. On Windows
    /// `root` is the system drive alone, so a `D:` row under it is a path no undo can
    /// reach (#1351). Call it before the journal opens; a second call keeps the first.
    pub(super) fn journal_local_sides(&self, source: (&VolumeId, &Path), destination: (&VolumeId, &Path)) {
        let _ = self.local_sides.set([
            (source.0.to_owned(), source.1.to_path_buf()),
            (destination.0.to_owned(), destination.1.to_path_buf()),
        ]);
    }

    /// The volume ids a local-engine row's two ends journal under. ONE volume when
    /// one side's root holds both ends: the source's first, so a Mac's `root` (`/`)
    /// keeps naming every row it always named, and a same-disk rename stays one
    /// volume's rename for its undo. Otherwise each end under its own side (a copy
    /// from `C:` to `D:`). With no sides, both are `root`.
    pub(super) fn local_ids_for(&self, source: &Path, dest: Option<&Path>) -> (&VolumeId, &VolumeId) {
        let Some([(source_id, source_root), (dest_id, dest_root)]) = self.local_sides.get() else {
            return (root_volume_id_ref(), root_volume_id_ref());
        };
        let holds_both = |root: &Path| source.starts_with(root) && dest.is_none_or(|d| d.starts_with(root));
        if holds_both(source_root) {
            (source_id, source_id)
        } else if holds_both(dest_root) {
            (dest_id, dest_id)
        } else {
            (source_id, dest_id)
        }
    }

    /// The volume ids this operation's journal header names: the two sides' ids,
    /// or `root` for both with none.
    pub(super) fn local_header_ids(&self) -> (&VolumeId, &VolumeId) {
        match self.local_sides.get() {
            Some([(source_id, _), (dest_id, _)]) => (source_id, dest_id),
            None => (root_volume_id_ref(), root_volume_id_ref()),
        }
    }

    /// This operation's journal, once it opened one.
    pub(super) fn journal(&self) -> Option<&OpJournal> {
        self.journal.get()
    }

    /// Whether this operation's rows record which node each item landed as.
    /// `destination_keeps_nodes` answers for the destination's filesystem and is
    /// asked at most once per operation, and never for one that journals nothing:
    /// an operation has one destination, and the answer can cost a `statfs`.
    pub(super) fn records_landed_nodes(&self, destination_keeps_nodes: impl FnOnce() -> bool) -> bool {
        self.journal().is_some() && *self.landed_nodes.get_or_init(destination_keeps_nodes)
    }

    /// The test seam that parks this operation's next safe-overwrite with the
    /// original set aside.
    #[cfg(test)]
    pub(crate) fn aside_park(&self) -> &super::overwrite::aside_park::AsideParkSlot {
        &self.aside_park
    }

    /// The test seam at this operation's one-step replaces.
    #[cfg(test)]
    pub(crate) fn replace_hook(&self) -> &super::overwrite::aside_park::ReplaceHook {
        &self.replace_hook
    }

    /// The test seam that loses the answer to this operation's local renames.
    #[cfg(test)]
    pub(crate) fn lost_answers(&self) -> &super::unanswered_rename::lost::LostAnswers {
        &self.lost_answers
    }

    /// The test seam that makes every local link this operation creates refuse
    /// with `error()`, the answer the link's `symlink(2)` would have given.
    #[cfg(test)]
    pub(crate) fn refuse_links(&self, error: fn() -> std::io::Error) {
        *cmdr_fs::ignore_poison::IgnorePoison::lock_ignore_poison(&self.link_refusal) = Some(error);
    }

    /// The refusal [`Self::refuse_links`] armed, if any.
    #[cfg(test)]
    pub(crate) fn link_refusal(&self) -> Option<std::io::Error> {
        cmdr_fs::ignore_poison::IgnorePoison::lock_ignore_poison(&self.link_refusal).map(|error| error())
    }
}
