//! The estimate a transfer runs on while it copies a file whose length shows
//! only at its end (a single `.gz`). `volume/DETAILS.md` § "A source of unknown
//! length" has the design; this is the arithmetic.
//!
//! Such a file's bytes can't fill a bar against a total nobody knows, so its
//! leaf reports two things ([`FileProgress`]): the bytes it has WRITTEN, which
//! the user sees as they are, and how far through its WORK it is, in what the
//! source can count (the compressed bytes its decode has consumed, once per pass
//! over them). The bar and the ETA run on the work; the size shown runs on the
//! bytes, with the file's own size extrapolated from the two.
//!
//! The ledger keeps every byte count it always kept, in bytes, and holds the
//! estimated leaves' work beside it in [`Estimates`], so a driver's own byte
//! tally (the serial driver's reseed, a bulk skip's credit) still adds up, and a
//! transfer with no such file is exactly what it was.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::types::SizeEstimate;

/// One file's progress, as its stream reports it to its leaf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileProgress {
    /// Bytes the destination has accepted for this file so far.
    pub(crate) written: u64,
    /// For a file of unknown length, what its progress is based on. `None` for
    /// a file of known length, whose bytes ARE its work.
    pub(crate) estimate: Option<FileEstimate>,
}

impl From<u64> for FileProgress {
    /// A file of known length, `written` bytes in.
    fn from(written: u64) -> Self {
        Self {
            written,
            estimate: None,
        }
    }
}

/// How far a file of unknown length is through its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileEstimate {
    /// Work done, in what the source can count: the stored bytes its decode has
    /// consumed, plus the whole of them for each pass already behind it.
    pub(crate) done: u64,
    /// The work whole: the stored bytes, once for each pass the copy makes.
    pub(crate) total: u64,
    /// The file's own size as well as anything can tell yet: extrapolated from
    /// how far its write is through the stored bytes, or exact once a measuring
    /// pass has counted it. `None` while there's nothing to base it on.
    pub(crate) size: Option<u64>,
}

/// What one leaf contributed to [`Estimates`], so it can take it back out.
/// Written under the ledger's lock, by the leaf's own task only.
// DEFAULT-OK: zero work is a leaf of known length, which is every leaf until it reports otherwise.
#[derive(Default)]
pub(super) struct LeafEstimate {
    /// The work the leaf registered (`0`: a file of known length).
    work: AtomicU64,
    /// Its size estimate, plus one (`0`: none yet).
    size_plus_one: AtomicU64,
}

impl LeafEstimate {
    fn is_registered(&self) -> bool {
        self.work.load(Ordering::Relaxed) > 0
    }

    fn size(&self) -> Option<u64> {
        self.size_plus_one.load(Ordering::Relaxed).checked_sub(1)
    }
}

/// The operation's estimated leaves, summed. Lives in the ledger's `Totals`, so
/// it's read and written under the same lock as the byte counts.
// DEFAULT-OK: zero of everything is a transfer before any file of unknown length is known of.
#[derive(Default)]
pub(super) struct Estimates {
    /// Files of unknown length the scan found that haven't settled yet
    /// (`Volume::unknown_length_files`).
    pending: usize,
    /// Leaves in flight that registered their work.
    started: usize,
    /// The work every estimated leaf registered: what the bar's total grows by.
    work: u64,
    /// Of the estimated leaves that LANDED: their work, and the bytes they wrote.
    landed_work: u64,
    landed_bytes: u64,
    /// The size estimates of the started leaves that have one.
    sizes: u64,
    /// Started leaves with no size estimate yet.
    sizeless: usize,
}

impl Estimates {
    /// The scan found `files` of unknown length: the transfer is an estimate
    /// from its first event.
    pub(super) fn expect(&mut self, files: usize) {
        self.pending = files;
    }

    /// Folds one report of `leaf` into the sums. Its first report registers
    /// its work, which grows the bar's total by exactly that much.
    pub(super) fn report(&mut self, leaf: &LeafEstimate, estimate: FileEstimate) {
        if !leaf.is_registered() {
            leaf.work.store(estimate.total.max(1), Ordering::Relaxed);
            self.work += estimate.total.max(1);
            self.started += 1;
            self.sizeless += 1;
        }
        match (leaf.size(), estimate.size) {
            (None, Some(size)) => {
                self.sizeless -= 1;
                self.sizes += size;
            }
            (Some(old), Some(size)) => self.sizes = self.sizes - old + size,
            (_, None) => return,
        }
        leaf.size_plus_one.store(
            estimate.size.map_or(0, |size| size.saturating_add(1)),
            Ordering::Relaxed,
        );
    }

    /// `leaf` settled: it LANDED having written `landed` bytes, or (`None`) it
    /// didn't. A leaf that didn't land keeps its work in the total, as a file
    /// of known length keeps its size there.
    pub(super) fn settle(&mut self, leaf: &LeafEstimate, landed: Option<u64>) {
        if !leaf.is_registered() {
            return;
        }
        self.started -= 1;
        self.pending = self.pending.saturating_sub(1);
        match leaf.size() {
            Some(size) => self.sizes -= size,
            None => self.sizeless -= 1,
        }
        if let Some(bytes) = landed {
            self.landed_work += leaf.work.load(Ordering::Relaxed);
            self.landed_bytes += bytes;
        }
    }

    /// The work the bar's total grows by.
    pub(super) fn work(&self) -> u64 {
        self.work
    }

    /// `bytes_done` on the work's terms: what landed estimated leaves wrote
    /// counts as the work they registered.
    pub(super) fn done_on_work(&self, bytes: u64) -> u64 {
        (bytes + self.landed_work).saturating_sub(self.landed_bytes)
    }

    /// What the event says about the sizes, or `None` for a transfer that
    /// never held a file of unknown length, whose `bytes_done` IS what it wrote.
    ///
    /// Once one has registered, every event carries it to the end: the bar's
    /// numbers are the work's from then on, so the bytes written have to ride
    /// beside them. It turns `exact` once every such file has settled.
    ///
    /// `known_total` is the scan's byte total, which counts every file of
    /// unknown length as nothing, and `written` the bytes written so far.
    pub(super) fn size_estimate(&self, known_total: u64, written: u64) -> Option<SizeEstimate> {
        if self.pending == 0 && self.started == 0 && self.work == 0 {
            return None;
        }
        let unstarted = self.pending.saturating_sub(self.started);
        let bytes_total = (unstarted == 0 && self.sizeless == 0)
            .then(|| known_total.saturating_add(self.landed_bytes + self.sizes).max(written));
        Some(SizeEstimate {
            bytes_written: written,
            bytes_total,
            exact: self.pending == 0 && self.started == 0,
        })
    }
}
