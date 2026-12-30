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
//! `transfer/move_op/both_places.rs`. This is what they share, with `comparing_progress.rs`.
//! `DETAILS.md` § "Files in both places".

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;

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
