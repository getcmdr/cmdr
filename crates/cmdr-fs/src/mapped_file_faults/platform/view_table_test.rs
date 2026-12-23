use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Barrier, Mutex};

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

/// Zeros are memory like any other: Windows can write them to the paging file, and fail to read them
/// back. Running that read again forever would hang the app where it used to crash.
#[test]
fn zeros_that_cant_be_read_back_end_in_the_crash_rather_than_in_a_loop() {
    let table = table_with_a_view();
    let memory = NotedMemory::new(Swap::Reserved);
    assert!(table.recover(START, ReadFault::PageIn, &memory));
    let tries = (0..1_000_000)
        .take_while(|_| table.recover(START, ReadFault::PageIn, &memory))
        .count();
    assert!(tries < 1_000_000);

    // The next view in the slot starts afresh.
    table.remove(START).expect("the view is there");
    assert!(table.add(START, LEN, SECTION));
    assert!(table.recover(START, ReadFault::PageIn, &memory));
    assert!(table.recover(START, ReadFault::PageIn, &memory));
}

/// Two views' memory, which notes a handler that touches either while its owner has it back.
#[derive(Default)]
struct OwnedMemory {
    // Relaxed throughout: the order has to come from the table.
    mapped: [AtomicBool; 2],
    touched_after_unmap: AtomicBool,
}

impl OwnedMemory {
    fn touch(&self, start: usize) {
        for _ in 0..3 {
            if !self.mapped[start / START - 1].load(Relaxed) {
                self.touched_after_unmap.store(true, Relaxed);
            }
            std::thread::yield_now();
        }
    }
}

impl ViewMemory for OwnedMemory {
    fn swap_file_for_reservation(&self, start: usize, _len: usize) -> Swap {
        self.touch(start);
        Swap::Reserved
    }

    fn commit_zeros(&self, start: usize, _len: usize) -> bool {
        self.touch(start);
        true
    }

    fn announce_zeros(&self) {}

    fn yield_now(&self) {
        std::thread::yield_now();
    }
}

/// Stray reads against a view that goes away meanwhile, on whatever CPU runs the suite: ARM64 on a
/// Mac, whose looser memory order is the one to worry about. Every thread's work is counted, and the
/// waits between rounds block, so a busy machine makes this slower and nothing else.
#[test]
fn no_handler_touches_a_view_its_owner_has_back() {
    const ROUNDS: usize = if cfg!(miri) { 20 } else { 500 };
    const READERS: usize = 3;
    let table: ViewTable<2> = ViewTable::new();
    let memory = OwnedMemory::default();
    let round_edge = Barrier::new(READERS + 1);
    let answered = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..READERS {
            scope.spawn(|| {
                for round in 0..ROUNDS {
                    round_edge.wait();
                    for turn in 0..10 {
                        let fault = [ReadFault::PageIn, ReadFault::NoAccess][turn % 2];
                        if table.recover(START * (1 + round % 2), fault, &memory) {
                            answered.fetch_add(1, Relaxed);
                        }
                    }
                    round_edge.wait();
                }
            });
        }
        for round in 0..ROUNDS {
            let view = round % 2;
            memory.mapped[view].store(true, Relaxed);
            assert!(table.add(START * (1 + view), LEN, SECTION));
            round_edge.wait();
            std::thread::yield_now();
            let removed = table.remove(START * (1 + view));
            memory.mapped[view].store(false, Relaxed);
            round_edge.wait();
            assert!(removed.is_some());
        }
    });
    assert!(answered.load(Relaxed) > 0, "the readers met a live view");
    assert!(!memory.touched_after_unmap.load(Relaxed));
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
