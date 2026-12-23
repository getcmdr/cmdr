use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use super::{Backing, ReadFault, RemovedView, Swap, ViewMemory, ViewTable, ZEROS_PER_FAULT};

const START: usize = 0x20_0000;
const LEN: usize = 3 * ZEROS_PER_FAULT + 0x1000;
const SECTION: usize = 0x44;

/// A memory manager that notes what it was asked.
struct NotedMemory {
    swap: Swap,
    commits: bool,
    calls: Mutex<Vec<Call>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Announced,
    Swapped { start: usize, len: usize },
    Zeroed { start: usize, len: usize },
    Yielded,
}

impl NotedMemory {
    fn new(swap: Swap) -> Self {
        Self {
            swap,
            commits: true,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn note(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }

    fn taken(&self) -> Vec<Call> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
}

impl ViewMemory for NotedMemory {
    fn swap_file_for_reservation(&self, start: usize, len: usize) -> Swap {
        self.note(Call::Swapped { start, len });
        self.swap
    }

    fn commit_zeros(&self, start: usize, len: usize) -> bool {
        self.note(Call::Zeroed { start, len });
        self.commits
    }

    fn announce_zeros(&self) {
        self.note(Call::Announced);
    }

    fn yield_now(&self) {
        self.note(Call::Yielded);
    }
}

fn table_with_a_view() -> ViewTable<4> {
    let table = ViewTable::new();
    assert!(table.add(START, LEN, SECTION));
    table
}

#[test]
fn a_page_that_cant_be_read_becomes_zeros_and_is_announced_before_the_file_goes() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Reserved);
    assert!(table.recover(START + ZEROS_PER_FAULT + 5, ReadFault::PageIn, &memory));
    assert_eq!(
        memory.taken(),
        [
            Call::Announced,
            Call::Swapped { start: START, len: LEN },
            Call::Zeroed {
                start: START + ZEROS_PER_FAULT,
                len: ZEROS_PER_FAULT
            },
        ]
    );
}

#[test]
fn later_reads_of_a_recovered_view_add_zeros_up_to_its_end_and_no_further() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Reserved);
    assert!(table.recover(START, ReadFault::PageIn, &memory));
    memory.taken();
    assert!(table.recover(START + LEN - 1, ReadFault::NoAccess, &memory));
    assert_eq!(
        memory.taken(),
        [
            Call::Announced,
            Call::Zeroed {
                start: START + 3 * ZEROS_PER_FAULT,
                len: 0x1000
            },
        ]
    );
    // A thread whose page-in failed just before another one finished the swap.
    assert!(table.recover(START, ReadFault::PageIn, &memory));
}

#[test]
fn a_fault_outside_every_view_is_left_alone() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Reserved);
    for address in [0, 0x10, START - 1, START + LEN, usize::MAX] {
        assert!(!table.recover(address, ReadFault::PageIn, &memory), "{address:#x}");
        assert!(!table.recover(address, ReadFault::NoAccess, &memory), "{address:#x}");
    }
    assert_eq!(memory.taken(), []);
}

#[test]
fn an_access_violation_in_a_view_that_still_has_its_file_is_left_alone() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Reserved);
    assert!(!table.recover(START, ReadFault::NoAccess, &memory));
    assert_eq!(memory.taken(), []);
}

#[test]
fn a_view_windows_wont_let_go_of_crashes_and_can_still_be_unmapped_as_a_view() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::StillTheFile);
    assert!(!table.recover(START, ReadFault::PageIn, &memory));
    assert_eq!(
        table.remove(START),
        Some(RemovedView {
            backing: Backing::File,
            section: SECTION
        })
    );
}

#[test]
fn a_range_with_no_memory_for_it_crashes_and_is_freed_as_a_placeholder() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Placeholder);
    assert!(!table.recover(START, ReadFault::PageIn, &memory));
    assert!(!table.recover(START, ReadFault::NoAccess, &memory));
    assert_eq!(table.remove(START).map(|view| view.backing), Some(Backing::Placeholder));
}

#[test]
fn zeros_windows_has_no_memory_for_are_a_crash() {
    let table = table_with_a_view();
    let memory = NotedMemory {
        commits: false,
        ..NotedMemory::new(Swap::Reserved)
    };
    assert!(!table.recover(START, ReadFault::PageIn, &memory));
}

#[test]
fn a_removed_view_is_nobodys_and_its_slot_serves_the_next_one() {
    let table: ViewTable<1> = ViewTable::new();
    assert!(table.add(START, LEN, SECTION));
    assert!(!table.add(START * 2, LEN, SECTION), "one slot, one view");
    let memory = NotedMemory::new(Swap::Reserved);
    assert!(table.recover(START, ReadFault::PageIn, &memory));
    assert_eq!(table.remove(START).map(|view| view.backing), Some(Backing::Zeros));
    assert_eq!(table.remove(START), None);
    assert!(!table.recover(START, ReadFault::NoAccess, &memory));

    assert!(table.add(START, LEN, SECTION));
    assert!(
        !table.recover(START, ReadFault::NoAccess, &memory),
        "the new view has its file, whatever became of the old one"
    );
}

/// A swap that stops half-way until told, to look at the table from other threads meanwhile.
struct HeldSwap {
    started: AtomicBool,
    finish: AtomicBool,
    yields: AtomicUsize,
}

impl ViewMemory for HeldSwap {
    fn swap_file_for_reservation(&self, _start: usize, _len: usize) -> Swap {
        self.started.store(true, SeqCst);
        while !self.finish.load(SeqCst) {
            std::thread::yield_now();
        }
        Swap::Reserved
    }

    fn commit_zeros(&self, _start: usize, _len: usize) -> bool {
        true
    }

    fn announce_zeros(&self) {}

    fn yield_now(&self) {
        self.yields.fetch_add(1, SeqCst);
        std::thread::yield_now();
    }
}

#[test]
fn a_read_during_the_swap_tries_again_and_a_removal_waits_for_it() {
    let table = table_with_a_view();
    let memory = HeldSwap {
        started: AtomicBool::new(false),
        finish: AtomicBool::new(false),
        yields: AtomicUsize::new(0),
    };
    let removed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| assert!(table.recover(START, ReadFault::PageIn, &memory)));
        while !memory.started.load(SeqCst) {
            std::thread::yield_now();
        }
        // The addresses are a placeholder now, so another reader gets an access violation.
        assert!(table.recover(START + 9, ReadFault::NoAccess, &memory));
        assert!(table.recover(START + 9, ReadFault::PageIn, &memory));
        assert_eq!(memory.yields.load(SeqCst), 2);

        scope.spawn(|| {
            let view = table.remove(START).expect("the view is there");
            assert!(memory.finish.load(SeqCst), "never while a handler is working on it");
            assert_eq!(view.backing, Backing::Zeros);
            removed.store(true, SeqCst);
        });
        for _ in 0..1_000 {
            std::thread::yield_now();
        }
        assert!(!removed.load(SeqCst));
        memory.finish.store(true, SeqCst);
    });
    assert!(removed.load(SeqCst));
}
