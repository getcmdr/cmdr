//! The recovery on real Windows memory. A child process stands in for the app where the point is
//! that it dies; `on_a_pulled_drive` detaches a virtual disk under a live view.

use std::ffi::c_void;
use std::fs::File;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use memmap2::{Mmap, MmapOptions};
use windows_sys::Win32::Foundation::{
    EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, GetLastError, HANDLE, NTSTATUS, SetLastError,
};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode};
use windows_sys::Win32::System::Memory::{
    MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualQuery,
};

use super::super::super::{generation, prepare};
use super::super::view_table::{ReadFault, ZEROS_PER_FAULT};
use super::{MEM_COMMIT, MEM_RELEASE, PLACEHOLDER_CALLS, PlaceholderCalls, ProcessMemory, VIEWS};
use crate::testing::TestDir;
use crate::testing::detachable_disk::DetachableDisk;

const FILE_BYTE: u8 = 0xA5;
const MAPPED_BYTES: usize = 8 * 1024 * 1024;

fn file_of(dir: &Path, len: usize) -> File {
    let path = dir.join(format!("mapped-{len}.bin"));
    std::fs::write(&path, vec![FILE_BYTE; len]).expect("write the file");
    File::open(path).expect("open it")
}

/// The way `gix` maps a pack.
fn map(file: &File) -> Mmap {
    // SAFETY: a file of this test's own, which nothing writes to while it's mapped.
    unsafe { MmapOptions::new().map(file) }.expect("map the file")
}

/// Whether the recovery knows the view, asked without changing it.
fn is_ours(map: &Mmap) -> bool {
    let asked = Asked::default();
    VIEWS.recover(map.as_ptr() as usize, ReadFault::PageIn, &asked);
    asked.0.load(Ordering::SeqCst)
}

/// A memory manager that notes it was asked and does nothing.
#[derive(Default)]
struct Asked(AtomicBool);

impl super::ViewMemory for Asked {
    fn swap_file_for_reservation(&self, _start: usize, _len: usize) -> super::Swap {
        self.0.store(true, Ordering::SeqCst);
        super::Swap::StillTheFile
    }
    fn commit_zeros(&self, _start: usize, _len: usize) -> bool {
        false
    }
    fn announce_zeros(&self) {}
    fn yield_now(&self) {}
}

/// What a page-in that failed at `address` does, with the drive still there.
fn lose_the_file_at(address: usize) -> bool {
    let calls = PLACEHOLDER_CALLS.get().expect("Windows 10 1803 or later");
    VIEWS.recover(address, ReadFault::PageIn, &ProcessMemory(calls))
}

fn state_of(address: usize) -> u32 {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `info` is a live local of the size passed; any address is a valid question.
    unsafe {
        VirtualQuery(
            address as *const c_void,
            &raw mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    info.State
}

#[test]
fn a_map_of_any_length_shows_its_file_and_gives_its_addresses_back() {
    prepare();
    let dir = TestDir::new("mapped_view_lengths");
    for len in [1, 4_095, 4_096, 4_097, 65_535, 65_536, 65_537, MAPPED_BYTES + 3] {
        let file = file_of(&dir, len);
        // SAFETY: as in `map`.
        let copy = unsafe { MmapOptions::new().map_copy_read_only(&file) }.expect("map the file");
        for map in [map(&file), copy] {
            assert!(is_ours(&map), "length {len}: the recovery made the view");
            assert_eq!(map.len(), len);
            assert!(map.iter().all(|byte| *byte == FILE_BYTE), "length {len}");
            let start = map.as_ptr() as usize;
            drop(map);
            assert_eq!(
                state_of(start),
                MEM_FREE,
                "length {len}: nothing is left at its address"
            );
        }
    }
}

#[test]
fn an_empty_file_still_maps_to_nothing() {
    prepare();
    let dir = TestDir::new("mapped_view_empty");
    assert!(map(&file_of(&dir, 0)).is_empty());
}

#[test]
fn a_view_that_lost_its_file_reads_as_zeros_to_its_end_and_moves_the_generation() {
    prepare();
    let dir = TestDir::new("mapped_view_lost");
    let map = map(&file_of(&dir, MAPPED_BYTES + 3));
    let start = map.as_ptr() as usize;
    let before = generation();
    assert!(lose_the_file_at(start + MAPPED_BYTES / 2));
    assert!(generation() > before);

    let after_the_swap = generation();
    // SAFETY: a plain write to this thread's own block.
    unsafe { SetLastError(1_234) };
    // SAFETY: inside the map.
    let first = unsafe { std::ptr::read_volatile(map.as_ptr()) };
    // SAFETY: a plain read of this thread's own block.
    let last_error = unsafe { GetLastError() };
    assert_eq!(first, 0);
    assert_eq!(last_error, 1_234, "the code the fault interrupted keeps its last error");
    assert!(generation() > after_the_swap, "each new batch of zeros counts");

    assert!(map.iter().all(|byte| *byte == 0));
    drop(map);
    assert_eq!(state_of(start), MEM_FREE);
}

/// The reason for placeholders: with a plain unmap, a stranger's allocation lands in the hole and the
/// readers see its bytes. Every thread's work is counted: with strangers running until told to stop,
/// this timed out beside other busy cells on CI's four cores (run 51400422375, 2026-12-23).
#[test]
fn readers_of_a_view_losing_its_file_never_see_another_threads_memory() {
    const STRANGER_BYTE: u8 = 0xEE;
    prepare();
    let dir = TestDir::new("mapped_view_race");
    let file = file_of(&dir, 16 * ZEROS_PER_FAULT);
    for _ in 0..100 {
        let map = map(&file);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..20 {
                        // SAFETY: a fresh allocation, written within its length and freed once.
                        unsafe {
                            let taken = VirtualAlloc(
                                std::ptr::null(),
                                ZEROS_PER_FAULT,
                                MEM_RESERVE | MEM_COMMIT,
                                PAGE_READWRITE,
                            );
                            assert!(!taken.is_null());
                            std::ptr::write_bytes(taken.cast::<u8>(), STRANGER_BYTE, ZEROS_PER_FAULT);
                            VirtualFree(taken, 0, MEM_RELEASE);
                        }
                    }
                });
            }
            for _ in 0..3 {
                scope.spawn(|| {
                    for offset in (0..map.len()).step_by(1_024) {
                        // SAFETY: inside the map.
                        let byte = unsafe { std::ptr::read_volatile(map.as_ptr().add(offset)) };
                        assert!(byte == FILE_BYTE || byte == 0, "someone else's byte: {byte:#x}");
                    }
                });
            }
            scope.spawn(|| assert!(lose_the_file_at(map.as_ptr() as usize + ZEROS_PER_FAULT)));
        });
        assert!(map.iter().all(|byte| *byte == 0));
    }
}

/// `gix` maps whole files, but the views are anyone's who maps through `memmap2`.
#[test]
fn a_map_of_part_of_a_file_shows_that_part() {
    prepare();
    let dir = TestDir::new("mapped_view_part");
    let path = dir.join("part.bin");
    let bytes: Vec<u8> = (0..3 * ZEROS_PER_FAULT).map(|at| (at / 1_000) as u8).collect();
    std::fs::write(&path, &bytes).expect("write the file");
    let file = File::open(&path).expect("open it");

    // SAFETY: as in `map`.
    let head = unsafe { MmapOptions::new().len(5_000).map(&file) }.expect("map its head");
    assert!(is_ours(&head));
    assert_eq!(head[..], bytes[..5_000]);
    assert!(lose_the_file_at(head.as_ptr() as usize + 4_999));
    assert!(head.iter().all(|byte| *byte == 0));

    for offset in [ZEROS_PER_FAULT, ZEROS_PER_FAULT + 7] {
        // SAFETY: as in `map`.
        let tail = unsafe { MmapOptions::new().offset(offset as u64).map(&file) }.expect("map its tail");
        assert!(!is_ours(&tail), "a view from the middle of a file is `memmap2`'s own");
        assert_eq!(tail[..], bytes[offset..]);
    }
}

/// 5 GiB, past what 32 bits count, and more than anyone would want zeroed at once.
#[test]
fn a_huge_view_that_lost_its_file_takes_memory_only_where_its_read() {
    const LEN: u64 = 5 << 30;
    prepare();
    let dir = TestDir::new("mapped_view_huge");
    let path = dir.join("huge.bin");
    let file = File::create(&path).expect("make the file");
    // Sparse, so it takes no room on the disk.
    let sparse = Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(&path)
        .output()
        .expect("run fsutil");
    assert!(sparse.status.success(), "{}", String::from_utf8_lossy(&sparse.stdout));
    file.set_len(LEN).expect("grow it");
    drop(file);

    let map = map(&File::open(&path).expect("open it"));
    assert!(is_ours(&map));
    let last = map.as_ptr() as usize + map.len() - 1;
    assert!(lose_the_file_at(last));
    // SAFETY: the map's last byte.
    assert_eq!(unsafe { std::ptr::read_volatile(last as *const u8) }, 0);
    assert_eq!(state_of(last), MEM_COMMIT);
    for untouched in [map.as_ptr() as usize, last - 2 * ZEROS_PER_FAULT] {
        assert_eq!(state_of(untouched), MEM_RESERVE);
    }
}

#[test]
fn a_view_past_the_last_slot_still_maps_and_a_freed_slot_serves_again() {
    prepare();
    let dir = TestDir::new("mapped_view_slots");
    let file = file_of(&dir, 1);
    let mut maps: Vec<Mmap> = (0..4_096).map(|_| map(&file)).collect();
    assert!(maps.iter().all(is_ours));
    let extra = map(&file);
    assert!(!is_ours(&extra), "no slot was left");
    assert_eq!(extra[..], [FILE_BYTE]);
    maps.pop();
    assert!(is_ours(&map(&file)));
}

// ── A swap that stops half-way ───────────────────────────────────────

unsafe extern "system" fn no_unmap(_process: HANDLE, _view: *mut c_void, _flags: u32) -> i32 {
    0
}

unsafe extern "system" fn no_reservation(
    _process: HANDLE,
    _start: *const c_void,
    _len: usize,
    _kind: u32,
    _protection: u32,
    _parameters: *mut c_void,
    _parameter_count: u32,
) -> *mut c_void {
    std::ptr::null_mut()
}

#[test]
fn a_view_windows_keeps_or_cant_replace_is_a_crash_and_still_gives_its_addresses_back() {
    prepare();
    let real = PLACEHOLDER_CALLS.get().expect("Windows 10 1803 or later");
    let dir = TestDir::new("mapped_view_half_swapped");
    let file = file_of(&dir, 2 * ZEROS_PER_FAULT + 1);
    let stuck = PlaceholderCalls {
        unmap_view_of_file2: no_unmap,
        ..*real
    };
    let no_room = PlaceholderCalls {
        virtual_alloc2: no_reservation,
        ..*real
    };

    let map_kept = map(&file);
    let start = map_kept.as_ptr() as usize;
    assert!(!VIEWS.recover(start, ReadFault::PageIn, &ProcessMemory(&stuck)));
    assert!(
        map_kept.iter().all(|byte| *byte == FILE_BYTE),
        "it's the file's view still"
    );
    drop(map_kept);
    assert_eq!(state_of(start), MEM_FREE);

    let map_gone = map(&file);
    let start = map_gone.as_ptr() as usize;
    assert!(!VIEWS.recover(start, ReadFault::PageIn, &ProcessMemory(&no_room)));
    assert_eq!(state_of(start), MEM_RESERVE, "nobody else can take the addresses");
    assert!(!lose_the_file_at(start), "and no later fault there is answered");
    drop(map_gone);
    assert_eq!(state_of(start), MEM_FREE);
}

/// A view going away under a handler that's working on it: whichever wins, the addresses come back,
/// freed the way that fits what's there.
#[test]
fn a_view_unmapped_while_other_threads_lose_its_file_leaves_nothing_behind() {
    const ROUNDS: usize = 200;
    const HANDLERS: usize = 3;
    prepare();
    let dir = TestDir::new("mapped_view_unmap_race");
    let file = file_of(&dir, ZEROS_PER_FAULT);
    let target = AtomicUsize::new(0);
    let round_edge = Barrier::new(HANDLERS + 1);
    let lost = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..HANDLERS {
            scope.spawn(|| {
                for _ in 0..ROUNDS {
                    round_edge.wait();
                    for _ in 0..20 {
                        if lose_the_file_at(target.load(Ordering::SeqCst)) {
                            lost.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    round_edge.wait();
                }
            });
        }
        for _ in 0..ROUNDS {
            let map = map(&file);
            let start = map.as_ptr() as usize;
            target.store(start, Ordering::SeqCst);
            round_edge.wait();
            std::thread::yield_now();
            drop(map);
            // The handlers go on asking about the address, which is this thread's own memory now.
            // SAFETY: a fresh reservation where the view was, freed once below.
            let taken = unsafe { VirtualAlloc(start as *const c_void, ZEROS_PER_FAULT, MEM_RESERVE, PAGE_READWRITE) };
            round_edge.wait();
            let state = state_of(start);
            // SAFETY: the reservation above, or null, which it refuses.
            unsafe { VirtualFree(taken, 0, MEM_RELEASE) };
            assert!(!taken.is_null(), "the view left something at its address");
            assert_eq!(state, MEM_RESERVE, "a handler put memory in someone else's range");
        }
    });
    assert!(lost.load(Ordering::SeqCst) > 0, "the handlers met a live view");
}

// ── What stays a crash ───────────────────────────────────────────────

const CHILD_KIND_ENV: &str = "CMDR_TEST_MAPPED_FAULT_CHILD";
const CHILD_FILE_ENV: &str = "CMDR_TEST_MAPPED_FAULT_FILE";
const CHILD_TEST_PATH: &str = "mapped_file_faults::platform::imp::tests::crashing_child";
const READY_LINE: &str = "cmdr-test-mapped-fault-child-ready";

/// The half that dies. Does nothing unless a test below launched it.
#[test]
#[ignore = "the child half of the crash tests below, which launch it"]
fn crashing_child() {
    let (Ok(kind), Some(file)) = (std::env::var(CHILD_KIND_ENV), std::env::var_os(CHILD_FILE_ENV)) else {
        return;
    };
    // Nobody is there to close Windows Error Reporting's dialog.
    // SAFETY: a plain process-wide flag setter.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let file = File::open(file).expect("open the file");
    // Before `prepare`, a map is `memmap2`'s own view, which the recovery knows nothing about.
    let ordinary = map(&file);
    prepare();
    let recoverable = map(&file);
    match kind.as_str() {
        "write_to_a_recoverable_view" => {
            // SAFETY: none: writing to a read-only view is the crash under test.
            unsafe { std::ptr::write_volatile(recoverable.as_ptr().cast_mut(), 1) };
        }
        "write_to_a_recovered_view" => {
            assert!(lose_the_file_at(recoverable.as_ptr() as usize));
            // SAFETY: none: as above, with zeros in the file's place.
            unsafe { std::ptr::write_volatile(recoverable.as_ptr().cast_mut(), 1) };
        }
        "read_nowhere" => {
            // SAFETY: none: reading address 0x10 is the crash under test.
            unsafe { std::ptr::read_volatile(std::ptr::without_provenance::<u8>(0x10)) };
        }
        "read_an_ordinary_view_of_a_pulled_drive" => {
            let mut out = std::io::stdout();
            writeln!(out, "{READY_LINE}").expect("tell the parent");
            out.flush().expect("flush");
            std::io::stdin()
                .lock()
                .read_line(&mut String::new())
                .expect("wait for the drive to go");
            std::hint::black_box(ordinary.iter().map(|byte| u64::from(*byte)).sum::<u64>());
        }
        other => panic!("unknown crash {other}"),
    }
    std::process::exit(0);
}

fn launch(kind: &str, file: &Path) -> Child {
    Command::new(std::env::current_exe().expect("this test binary"))
        .args([
            "--exact",
            CHILD_TEST_PATH,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_KIND_ENV, kind)
        .env(CHILD_FILE_ENV, file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("launch the child")
}

fn assert_dies_of(kind: &str, code: NTSTATUS) {
    let dir = TestDir::new("mapped_view_crash");
    file_of(&dir, ZEROS_PER_FAULT);
    let output = launch(kind, &dir.join(format!("mapped-{ZEROS_PER_FAULT}.bin")))
        .wait_with_output()
        .expect("the child ends");
    assert_eq!(
        output.status.code(),
        Some(code),
        "{kind}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn a_write_to_a_recoverable_view_is_still_a_crash() {
    assert_dies_of("write_to_a_recoverable_view", EXCEPTION_ACCESS_VIOLATION);
    assert_dies_of("write_to_a_recovered_view", EXCEPTION_ACCESS_VIOLATION);
}

#[test]
fn a_read_of_no_memory_at_all_is_still_a_crash() {
    assert_dies_of("read_nowhere", EXCEPTION_ACCESS_VIOLATION);
}

// ── A drive that goes away ───────────────────────────────────────────

mod on_a_pulled_drive {
    use super::*;

    fn mapped_file_on(disk: &DetachableDisk) -> std::path::PathBuf {
        let path = disk.root().join("mapped.bin");
        std::fs::write(&path, vec![FILE_BYTE; MAPPED_BYTES]).expect("write the file");
        disk.forget_cached(&path);
        path
    }

    #[test]
    fn a_map_reads_as_zeros_and_moves_the_generation() {
        let Some(mut disk) = DetachableDisk::attach_or_skip() else {
            return;
        };
        prepare();
        let map = map(&File::open(mapped_file_on(&disk)).expect("open it"));
        assert!(is_ours(&map));
        let before = generation();

        disk.pull();

        // Without the recovery, the first of these reads that needs the disk ends the process.
        let nonzero = map.iter().filter(|byte| **byte != 0).count();
        assert!(generation() > before, "the drive went, and the generation says so");
        assert_eq!(
            nonzero, 0,
            "nothing had read the file yet, so all of it was on the disk"
        );
        // Why a watch goes back to before the map was made (`cmdr-git`'s `fault_guard.rs`).
        let zeroed = generation();
        assert!(map.iter().all(|byte| *byte == 0));
        assert_eq!(generation(), zeroed, "reading the same zeros again moves nothing");
        let start = map.as_ptr() as usize;
        drop(map);
        assert_eq!(state_of(start), MEM_FREE);
    }

    /// `gix` reads a pack from many threads, and they all meet the dead page at once.
    #[test]
    fn many_threads_on_one_page_all_read_zeros() {
        const THREADS: usize = 32;
        let Some(mut disk) = DetachableDisk::attach_or_skip() else {
            return;
        };
        prepare();
        let map = map(&File::open(mapped_file_on(&disk)).expect("open it"));
        disk.pull();

        let together = Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    together.wait();
                    assert!(map.iter().all(|byte| *byte == 0));
                    assert!(generation() > 0, "no thread finishes before the zeros were announced");
                });
            }
        });
    }

    #[test]
    fn a_view_the_recovery_didnt_make_is_still_a_crash() {
        let Some(mut disk) = DetachableDisk::attach_or_skip() else {
            return;
        };
        let mut child = launch("read_an_ordinary_view_of_a_pulled_drive", &mapped_file_on(&disk));
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        assert!(
            lines.any(|line| line.expect("read the child").contains(READY_LINE)),
            "the child ended before it was ready"
        );
        disk.pull();
        drop(child.stdin.take());
        let status = child.wait().expect("the child ends");
        assert_eq!(status.code(), Some(EXCEPTION_IN_PAGE_ERROR));
    }
}
