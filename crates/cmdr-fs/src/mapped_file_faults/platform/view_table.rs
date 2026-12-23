//! The mapped views Windows can recover, and what happens to one whose file stops answering, free
//! of any platform call: the memory manager's half is behind [`ViewMemory`].
//!
//! An exception handler reads the table while other threads map and unmap, so there's no lock.
//! What keeps a slot still under a reader is its pin count: the handler pins, then looks at the
//! slot again, and [`ViewTable::remove`] closes the slot, then waits for the pins to go. So a
//! handler never touches the memory of a view that was already given back, even for a stray read
//! through a stale pointer.

use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering::SeqCst};

/// How much of a dead view one fault turns into zeros: the allocation granularity, so an 8 MiB
/// pack costs 128 faults rather than 2,048.
pub(in crate::mapped_file_faults) const ZEROS_PER_FAULT: usize = 64 * 1024;

/// How many page-ins may fail in a view that's zeros already. Each thread whose page-in failed just
/// before the swap ended brings one. More means the zeros themselves can't be read back (Windows can
/// write them to a paging file that then fails), and running that read again would never end.
const LATE_PAGE_INS: u32 = 4_096;

/// What the CPU reported about a read that faulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::mapped_file_faults) enum ReadFault {
    /// The page exists, and its file couldn't be read.
    PageIn,
    /// Nothing readable is at the address.
    NoAccess,
}

/// How far [`ViewMemory::swap_file_for_reservation`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::mapped_file_faults) enum Swap {
    /// The file is gone from the range, and the range is ours: reserved, with no memory in it.
    Reserved,
    /// Nothing changed.
    StillTheFile,
    /// The file is gone from the range, but the range couldn't be reserved for memory. It stays
    /// ours as a placeholder, so nobody else can take the addresses.
    Placeholder,
}

/// The memory calls a recovery makes, each safe in an exception handler: no allocation from the
/// heap, no lock, no logging.
pub(in crate::mapped_file_faults) trait ViewMemory {
    /// Takes the file out of a whole view and leaves the range reserved, without ever freeing the
    /// addresses in between.
    fn swap_file_for_reservation(&self, start: usize, len: usize) -> Swap;
    /// Puts readable zeros into part of a reserved range. Doing it twice is fine.
    fn commit_zeros(&self, start: usize, len: usize) -> bool;
    /// Runs before any reader can see new zeros.
    fn announce_zeros(&self);
    /// Gives the thread doing the swap a chance to finish it.
    fn yield_now(&self);
}

/// What's behind a view's addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::mapped_file_faults) enum Backing {
    File,
    /// One handler is taking the file out. Readers of the range fault until it's done, and retry.
    Swapping,
    /// Reserved memory, zeros wherever a read already landed.
    Zeros,
    /// Swapped out with nothing put in, so every read of it is a crash.
    Placeholder,
}

impl Backing {
    fn from_stored(value: u8) -> Self {
        match value {
            0 => Self::File,
            1 => Self::Swapping,
            2 => Self::Zeros,
            _ => Self::Placeholder,
        }
    }
}

const FREE: u8 = 0;
/// Being filled in or emptied. A reader passes it by.
const CLOSED: u8 = 1;
const LIVE: u8 = 2;

struct Slot {
    stage: AtomicU8,
    /// Handlers looking at this slot. While it's above zero, a live slot's fields don't change
    /// (but for `backing` and `late_page_ins`, which only a pinned handler moves).
    pins: AtomicU32,
    backing: AtomicU8,
    late_page_ins: AtomicU32,
    start: AtomicUsize,
    len: AtomicUsize,
    section: AtomicUsize,
}

impl Slot {
    const fn new() -> Self {
        Self {
            stage: AtomicU8::new(FREE),
            pins: AtomicU32::new(0),
            backing: AtomicU8::new(Backing::File as u8),
            late_page_ins: AtomicU32::new(0),
            start: AtomicUsize::new(0),
            len: AtomicUsize::new(0),
            section: AtomicUsize::new(0),
        }
    }

    fn is_live_around(&self, address: usize) -> bool {
        // Wrapping, so a slot read half-way through a change can't overflow. The pinned second look
        // is what counts.
        self.stage.load(SeqCst) == LIVE && address.wrapping_sub(self.start.load(SeqCst)) < self.len.load(SeqCst)
    }

    fn move_backing(&self, from: Backing, to: Backing) -> bool {
        self.backing
            .compare_exchange(from as u8, to as u8, SeqCst, SeqCst)
            .is_ok()
    }
}

/// A view taken out of the table, for its owner to free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::mapped_file_faults) struct RemovedView {
    pub(in crate::mapped_file_faults) backing: Backing,
    pub(in crate::mapped_file_faults) section: usize,
}

/// Up to `N` views.
pub(in crate::mapped_file_faults) struct ViewTable<const N: usize> {
    slots: [Slot; N],
}

impl<const N: usize> ViewTable<N> {
    pub(in crate::mapped_file_faults) const fn new() -> Self {
        Self {
            slots: [const { Slot::new() }; N],
        }
    }

    /// Records a view just mapped at `start`, before anyone reads it. `section` is the owner's, handed
    /// back by [`remove`](Self::remove). `false` when every slot is taken.
    pub(in crate::mapped_file_faults) fn add(&self, start: usize, len: usize, section: usize) -> bool {
        let Some(slot) = self
            .slots
            .iter()
            .find(|slot| slot.stage.compare_exchange(FREE, CLOSED, SeqCst, SeqCst).is_ok())
        else {
            return false;
        };
        slot.backing.store(Backing::File as u8, SeqCst);
        slot.late_page_ins.store(0, SeqCst);
        slot.start.store(start, SeqCst);
        slot.len.store(len, SeqCst);
        slot.section.store(section, SeqCst);
        slot.stage.store(LIVE, SeqCst);
        true
    }

    /// Takes the view at `start` out, once no handler is working on it. Call it BEFORE freeing the
    /// addresses, never from an exception handler.
    pub(in crate::mapped_file_faults) fn remove(&self, start: usize) -> Option<RemovedView> {
        let slot = self
            .slots
            .iter()
            .find(|slot| slot.stage.load(SeqCst) == LIVE && slot.start.load(SeqCst) == start)?;
        slot.stage.store(CLOSED, SeqCst);
        while slot.pins.load(SeqCst) != 0 {
            std::thread::yield_now();
        }
        let removed = RemovedView {
            backing: Backing::from_stored(slot.backing.load(SeqCst)),
            section: slot.section.load(SeqCst),
        };
        slot.stage.store(FREE, SeqCst);
        Some(removed)
    }

    /// Answers a faulting read at `address`: `true` when it should run again, `false` when the fault
    /// isn't in a view of ours, or can't be helped, and must go on to be the crash it is.
    ///
    /// Safe in an exception handler, on any number of threads at once.
    pub(in crate::mapped_file_faults) fn recover(
        &self,
        address: usize,
        fault: ReadFault,
        memory: &impl ViewMemory,
    ) -> bool {
        self.slots
            .iter()
            .filter(|slot| slot.is_live_around(address))
            .find_map(|slot| {
                slot.pins.fetch_add(1, SeqCst);
                let answer = slot
                    .is_live_around(address)
                    .then(|| recover_in(slot, address, fault, memory));
                slot.pins.fetch_sub(1, SeqCst);
                answer
            })
            .unwrap_or(false)
    }
}

/// `slot` is pinned, live, and covers `address`.
fn recover_in(slot: &Slot, address: usize, fault: ReadFault, memory: &impl ViewMemory) -> bool {
    let start = slot.start.load(SeqCst);
    let len = slot.len.load(SeqCst);
    match Backing::from_stored(slot.backing.load(SeqCst)) {
        // A view of a file is readable from end to end, so this isn't a drive going away.
        Backing::File if fault == ReadFault::NoAccess => false,
        Backing::File => {
            if !slot.move_backing(Backing::File, Backing::Swapping) {
                return true;
            }
            // Before the swap: the other threads' reads of this view see zeros from here on.
            memory.announce_zeros();
            let (after, retry) = match memory.swap_file_for_reservation(start, len) {
                Swap::Reserved => (Backing::Zeros, true),
                Swap::StillTheFile => (Backing::File, false),
                Swap::Placeholder => (Backing::Placeholder, false),
            };
            // allowed-discarded-outcome: only the handler that moved it to `Swapping` moves it on
            let _ = slot.move_backing(Backing::Swapping, after);
            retry && zero_around(start, len, address, memory)
        }
        Backing::Swapping => {
            memory.yield_now();
            true
        }
        Backing::Zeros if fault == ReadFault::PageIn && slot.late_page_ins.fetch_add(1, SeqCst) >= LATE_PAGE_INS => {
            false
        }
        Backing::Zeros => {
            memory.announce_zeros();
            zero_around(start, len, address, memory)
        }
        Backing::Placeholder => false,
    }
}

fn zero_around(start: usize, len: usize, address: usize, memory: &impl ViewMemory) -> bool {
    let offset = (address - start) / ZEROS_PER_FAULT * ZEROS_PER_FAULT;
    memory.commit_zeros(start + offset, ZEROS_PER_FAULT.min(len - offset))
}

#[cfg(test)]
#[path = "view_table_test.rs"]
mod tests;
