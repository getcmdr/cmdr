//! What a stopped move left in both places, which "Move the rest" (or a Retry) finishes: the original
//! goes once the two files were compared, whole, and are the same (#261, David's decision).
//!
//! ❗ **Only a file the stopped move brought itself** (`brought_before.rs`), at the place it landed. Its
//! original goes when all of this holds, and any doubt keeps both, still "already there":
//!
//! 1. Both are plain files with a size and a date, and a cloud provider has the bytes of neither.
//! 2. They're two files: not one node (a hard link too), and not one folder by two routes.
//! 3. Every byte matches, read in this run, and on this computer's disks what they wear does too.
//! 4. The copy is on its drive, not only in this computer's memory.
//! 5. Neither changed since right before the comparison, asked again right before the delete.
//!
//! Each engine does it by its own ways to read and delete: `transfer/volume/both_places.rs` and
//! `transfer/move_op/both_places.rs`. This is what they share. `DETAILS.md` § "Files in both places".

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use crate::event_sinks::OperationEventSink;
use crate::rt::Instant;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

/// One file in both places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InBoth<P> {
    pub(crate) original: P,
    /// Where the stopped move put its copy, under another name than the original's too.
    pub(crate) copy: P,
    pub(crate) size: u64,
}

/// How finishing one of them ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Finished {
    /// The original is gone, so the file is moved.
    Moved,
    /// Both stay.
    BothStay,
    /// The operation stopped first, and both stay.
    Stopped,
}

/// The pairs a volume move's clash resolver met, for the end of the move.
// DEFAULT-OK: nothing met yet, and only a move that removes its originals asks for them.
#[derive(Debug, Default)]
pub(crate) struct BothPlaces {
    finishes: AtomicBool,
    met: Mutex<Vec<InBoth<AppPathBuf>>>,
}

impl BothPlaces {
    /// This operation removes its originals once they're copied, so it finishes these too.
    pub(crate) fn finish_from_here(&self) {
        self.finishes.store(true, Ordering::Relaxed);
    }

    /// Notes one for later. A copy, whose originals stay anyway, drops it.
    pub(crate) fn note(&self, original: &AppPath, copy: &AppPath, size: u64) {
        if self.finishes.load(Ordering::Relaxed) {
            self.met.lock_ignore_poison().push(InBoth {
                original: original.to_owned(),
                copy: copy.to_owned(),
                size,
            });
        }
    }

    /// Whether any is `source` or in it.
    pub(crate) fn any_in(&self, source: &AppPath) -> bool {
        let met = self.met.lock_ignore_poison();
        met.iter().any(|pair| pair.original.starts_with(source))
    }

    /// Takes all that are left.
    pub(crate) fn take_all(&self) -> Vec<InBoth<AppPathBuf>> {
        std::mem::take(&mut *self.met.lock_ignore_poison())
    }

    /// Takes the ones that are `source` or in it.
    pub(crate) fn take_in(&self, source: &AppPath) -> Vec<InBoth<AppPathBuf>> {
        let mut met = self.met.lock_ignore_poison();
        let (these, others) = std::mem::take(&mut *met)
            .into_iter()
            .partition(|pair| pair.original.starts_with(source));
        *met = others;
        these
    }
}

/// What a move says while it compares: its own stage, "Comparing the files in both places…", in bytes,
/// so a big file on a slow server moves the bar too.
pub(crate) struct ComparingProgress<'a> {
    events: &'a dyn OperationEventSink,
    state: &'a Arc<WriteOperationState>,
    operation_id: &'a OperationId,
    files_total: usize,
    bytes_total: u64,
    at: Mutex<At>,
}

/// How far it is.
struct At {
    files: usize,
    /// Of the files it's through with.
    bytes: u64,
    /// Of the one it's reading.
    in_hand: u64,
    size: u64,
    name: Option<String>,
    last_emit: Option<Instant>,
}

impl<'a> ComparingProgress<'a> {
    /// `files_total` and `bytes_total`: all there is to compare. Says nothing before the first file.
    pub(crate) fn new(
        events: &'a dyn OperationEventSink,
        state: &'a Arc<WriteOperationState>,
        operation_id: &'a OperationId,
        (files_total, bytes_total): (usize, u64),
    ) -> Self {
        Self {
            events,
            state,
            operation_id,
            files_total,
            bytes_total,
            at: Mutex::new(At {
                files: 0,
                bytes: 0,
                in_hand: 0,
                size: 0,
                name: None,
                last_emit: None,
            }),
        }
    }

    /// The comparison of a file called `name`, of `size` bytes, starts, from its first byte.
    pub(crate) fn begin(&self, name: Option<String>, size: u64) {
        let mut at = self.at.lock_ignore_poison();
        (at.name, at.size, at.in_hand) = (name, size, 0);
        self.emit(&mut at, false);
    }

    /// `run` more bytes of it are compared.
    pub(crate) fn compared(&self, run: u64) {
        let mut at = self.at.lock_ignore_poison();
        at.in_hand = (at.in_hand + run).min(at.size);
        self.emit(&mut at, false);
    }

    /// It's through with a file of `size` bytes, however much of it had to be read.
    pub(crate) fn end(&self, size: u64) {
        let mut at = self.at.lock_ignore_poison();
        at.files += 1;
        at.bytes += size;
        at.in_hand = 0;
        let is_last = at.files == self.files_total;
        self.emit(&mut at, is_last);
    }

    /// One tick, throttled unless it's the first or `must_send`.
    fn emit(&self, at: &mut At, must_send: bool) {
        let is_early = |last| crate::rt::since(last) < self.state.progress_interval;
        if !must_send && at.last_emit.is_some_and(is_early) {
            return;
        }
        at.last_emit = Some(crate::rt::now());
        let event = WriteProgressEvent::new(
            self.operation_id,
            WriteOperationType::Move,
            WriteOperationPhase::ComparingBoth,
            at.name.clone(),
            at.files,
            self.files_total,
            at.bytes + at.in_hand,
            self.bytes_total,
        );
        self.state.scope().status().update(
            self.operation_id,
            event.phase,
            event.current_file.clone(),
            event.files_done,
            event.files_total,
            event.bytes_done,
            event.bytes_total,
        );
        self.state.emit_progress_via_sink(self.events, event);
    }
}

/// The copy at native `path` is on its drive, with its name, however the run that brought it ended: until
/// then the bytes just compared may be in this computer's memory alone. Blocking.
///
/// # Errors
///
/// The drive's own. A drive that has no such sync to offer is no error, as for every copy.
pub(crate) fn sync_copy(path: &std::path::Path) -> std::io::Result<()> {
    use cmdr_fs::durable;
    let or_unsupported = |synced: std::io::Result<()>| match synced {
        Err(e) if !durable::is_sync_unsupported(&e) => Err(e),
        _ => Ok(()),
    };
    if let Some(folder) = path.parent() {
        or_unsupported(durable::open_dir_to_sync(folder).and_then(|folder| durable::sync_dir_to_drive(&folder)))?;
    }
    let file = durable::open_to_sync(path)?;
    or_unsupported(durable::sync_to_drive(&file))?;
    or_unsupported(durable::device_barrier(&file))
}
