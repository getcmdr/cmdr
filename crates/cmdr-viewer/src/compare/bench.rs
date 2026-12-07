//! What a text compare costs at its caps (1,000,000 lines, ~46 MiB a side), stage by
//! stage and end to end through the `Viewer`. Readings and method:
//! `docs/notes/performance/compare-diff-speed.md`.
//!
//! Run with
//! `cargo nextest run -p cmdr-viewer --release --run-ignored only --no-capture compare_bench`.
//! It prints one table: the median of [`RUNS`] runs per stage, and the peak and retained
//! heap of the end-to-end open, read off a counting global allocator (the allocations'
//! own bytes, not an allocator's slack). The text comes from fixed seeds, so every run
//! reads the same bytes; each case's files are written fresh and read back warm from the
//! page cache.
//!
//! ❌ Don't run it beside another bench or a build: the stages are CPU-bound and two of
//! them use a second core, so on a loaded box the reading measures the load.

#![allow(
    clippy::print_stderr,
    reason = "Bench harness reports its own numbers via eprintln so `--no-capture` shows them"
)]

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::rt;
use cmdr_fs::testing::TestDir;

use super::diff::{LineDiff, LineKeyOptions, Op, diff_ids, line_ids};
use super::layout::{Diff, Layout};
use super::slider::slide;
use super::text::{ReadSide, decode_pair, read_bytes};
use super::{CompareAxis, CompareMode, CompareOpenWatch, CompareRequest, CompareSide, CompareView, DIFF_DEADLINE};
use crate::origin::SourceOrigin;
use crate::pending_open::PendingOpen;
use crate::source::OpenedFile;
use crate::testing::test_viewer;

const LINES: usize = 1_000_000;
const RUNS: usize = 5;

/// xorshift64*: deterministic, fast, and good enough to make lines look unrelated.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const WORDS: [&str; 32] = [
    "let", "value", "count", "index", "return", "self", "match", "items", "buffer", "result", "for", "while", "if",
    "else", "fn", "struct", "pub", "mut", "len", "push", "into", "from", "map", "filter", "next", "Some", "None", "Ok",
    "Err", "await", "use", "impl",
];

/// A code-shaped line, ~48 bytes on average with its `\n`, appended to `out`: blanks and
/// closing braces repeat (as in real code), the rest are almost always unique.
fn code_line(rng: &mut Rng, out: &mut Vec<u8>) {
    let roll = rng.below(100);
    let indent = 4 * rng.below(4) as usize;
    if roll >= 10 {
        out.resize(out.len() + indent, b' ');
    }
    if (10..18).contains(&roll) {
        out.push(b'}');
    } else if roll >= 18 {
        for _ in 0..5 + rng.below(8) {
            out.extend_from_slice(WORDS[rng.below(WORDS.len() as u64) as usize].as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(format!("n{};", rng.below(1_000_000)).as_bytes());
    }
    out.push(b'\n');
}

/// A ~48-byte line from a tiny alphabet, so no line is unique and patience has no anchor.
fn repetitive_line(rng: &mut Rng, out: &mut Vec<u8>) {
    const SET: [&str; 6] = [
        "        // ====================================",
        "        } else if retries > LIMIT { continue; }",
        "        // ------------------------------------",
        "        return Err(Error::Unexpected(\"what\"));",
        "        let value = compute(&buffer, index)?;",
        "    } // the end of the block for the call",
    ];
    out.extend_from_slice(SET[rng.below(SET.len() as u64) as usize].as_bytes());
    out.push(b'\n');
}

type LineFn = fn(&mut Rng, &mut Vec<u8>);

#[derive(Clone, Copy)]
enum Case {
    Identical,
    /// This many lines in a thousand replaced, scattered.
    Scattered(u64),
    AllDifferent,
    /// 100,000 lines cut from 20% in and pasted back at 70%.
    BlockMoved,
    /// Six distinct lines over and over (no line unique, so patience has no anchor), this
    /// many in a thousand replaced.
    Repetitive(u64),
}

impl Case {
    fn name(self) -> String {
        match self {
            Self::Identical => "identical".into(),
            Self::Scattered(per_mille) => format!("{}% changed", per_mille as f64 / 10.0),
            Self::AllDifferent => "100% different".into(),
            Self::BlockMoved => "block moved".into(),
            Self::Repetitive(per_mille) => format!("repetitive, {}% changed", per_mille as f64 / 10.0),
        }
    }

    /// Both sides' bytes, built in two big buffers (no allocation per line).
    fn sides(self) -> (Vec<u8>, Vec<u8>) {
        let mut rng = Rng(0x00C0_FFEE_D15C_0123);
        let mut edits = Rng(0x0BAD_5EED_0000_0042);
        let line: LineFn = if matches!(self, Self::Repetitive(_)) {
            repetitive_line
        } else {
            code_line
        };
        let mut left = Vec::with_capacity(LINES * 52);
        let mut starts = Vec::with_capacity(LINES + 1);
        for _ in 0..LINES {
            starts.push(left.len());
            line(&mut rng, &mut left);
        }
        starts.push(left.len());
        let at = |index: usize| &left[starts[index]..starts[index + 1]];
        let mut right = Vec::with_capacity(LINES * 52);
        match self {
            Self::Identical => right.extend_from_slice(&left),
            Self::Scattered(per_mille) => scatter(&mut right, LINES, at, per_mille, &mut edits, code_line),
            Self::Repetitive(per_mille) => scatter(&mut right, LINES, at, per_mille, &mut edits, repetitive_line),
            Self::AllDifferent => (0..LINES).for_each(|_| code_line(&mut edits, &mut right)),
            Self::BlockMoved => {
                let (cut, len) = (LINES / 5, LINES / 10);
                let paste = LINES * 7 / 10;
                let order = (0..cut)
                    .chain(cut + len..paste)
                    .chain(cut..cut + len)
                    .chain(paste..LINES);
                order.for_each(|index| right.extend_from_slice(at(index)));
            }
        }
        (left, right)
    }
}

fn scatter<'a>(
    out: &mut Vec<u8>,
    lines: usize,
    left: impl Fn(usize) -> &'a [u8],
    per_mille: u64,
    rng: &mut Rng,
    line: LineFn,
) {
    for index in 0..lines {
        if rng.below(1000) < per_mille {
            line(rng, out);
        } else {
            out.extend_from_slice(left(index));
        }
    }
}

fn write_side(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    assert!(
        bytes.len() as u64 <= super::TEXT_COMPARE_MAX_BYTES,
        "{name} is over the size cap"
    );
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("writes the side");
    path
}

/// `System`, plus the live heap bytes and their peak since [`HeapTracker::start`]. A
/// binary has one global allocator, so this one serves the whole `cmdr-viewer` test
/// binary; nextest runs each test in its own process, and the cost is two relaxed
/// atomics per call.
struct HeapTracker;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: HeapTracker = HeapTracker;

impl HeapTracker {
    /// The live bytes now, which also restarts the peak from here.
    fn start() -> usize {
        let live = LIVE.load(Ordering::SeqCst);
        PEAK.store(live, Ordering::SeqCst);
        live
    }

    fn grew(size: usize) {
        let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
        PEAK.fetch_max(live, Ordering::Relaxed);
    }
}

// SAFETY: every method forwards its arguments unchanged to `System`, whose `GlobalAlloc`
// impl is sound; the added work is relaxed atomics, which never allocate and so can't
// re-enter the allocator.
unsafe impl GlobalAlloc for HeapTracker {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        Self::grew(layout.size());
        // SAFETY: `layout` is our caller's, forwarded untouched.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: AllocLayout) -> *mut u8 {
        Self::grew(layout.size());
        // SAFETY: `layout` is our caller's, forwarded untouched.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: AllocLayout, new_size: usize) -> *mut u8 {
        match new_size.checked_sub(layout.size()) {
            Some(more) => Self::grew(more),
            None => _ = LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed),
        }
        // SAFETY: `ptr`, `layout`, and `new_size` are our caller's, forwarded untouched.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: AllocLayout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` and `layout` are our caller's, forwarded untouched.
        unsafe { System.dealloc(ptr, layout) }
    }
}

const MIB: usize = 1024 * 1024;

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

fn ms(duration: Duration) -> String {
    format!("{:.0}", duration.as_secs_f64() * 1000.0)
}

fn view(ignore_whitespace: bool) -> CompareView {
    CompareView {
        ignore_whitespace,
        ignore_line_endings: false,
        show_all: false,
        expanded_folds: Vec::new(),
    }
}

struct Reading {
    left_mib: f64,
    read: Duration,
    keys: Duration,
    diff: Duration,
    slide: Duration,
    pair: Duration,
    layout: Duration,
    end_to_end: Duration,
    page: Duration,
    ops: usize,
    changed_lines: usize,
    peak_mib: usize,
    retained_mib: usize,
}

fn changed_lines(ops: &[Op]) -> usize {
    ops.iter()
        .map(|op| match *op {
            Op::Equal { .. } => 0,
            Op::Removed { len, .. } | Op::Added { len, .. } => len,
            Op::Replaced {
                left_len, right_len, ..
            } => left_len + right_len,
        })
        .sum()
}

fn measure(case: Case, ignore_whitespace: bool) -> Reading {
    let dir = TestDir::new("compare_bench");
    let (left_path, right_path, left_mib) = {
        let (left, right) = case.sides();
        let left_mib = left.len() as f64 / MIB as f64;
        (
            write_side(&dir, "left.txt", &left),
            write_side(&dir, "right.txt", &right),
            left_mib,
        )
    };
    let left_opened = SourceOrigin::Local(left_path.clone()).open().expect("opens left");
    let right_opened = SourceOrigin::Local(right_path.clone()).open().expect("opens right");
    let options = LineKeyOptions {
        ignore_whitespace,
        ignore_line_endings: false,
    };
    let mut pairing = Vec::new();
    let (mut read, mut keys, mut diff, mut slid, mut layout, mut end_to_end, mut page) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    // End to end first, before the stage runs leave allocator slack behind.
    let request = CompareRequest {
        window_label: String::new(),
        left_path: cmdr_fs::testing::app_path_of_native(&left_path),
        left_volume_id: "root".into(),
        right_path: cmdr_fs::testing::app_path_of_native(&right_path),
        right_volume_id: "root".into(),
        mode: CompareMode::Auto,
        view: view(ignore_whitespace),
    };
    let viewer = test_viewer();
    let (mut peak_mib, mut retained_mib) = (0, 0);
    for _ in 0..RUNS {
        let before = HeapTracker::start();
        let start = rt::now();
        let opened = viewer
            .open_compare_for_window(&request, &PendingOpen::new(), &CompareOpenWatch::new())
            .expect("opens the compare");
        end_to_end.push(rt::since(start));
        peak_mib = peak_mib.max((PEAK.load(Ordering::SeqCst) - before) / MIB);
        retained_mib = retained_mib.max(LIVE.load(Ordering::SeqCst).saturating_sub(before) / MIB);
        // The first page the window shows at the first change: 1,000 rows of each side, marks included.
        let id = &opened.session_id;
        let start = rt::now();
        let at = viewer
            .find_compare_change(id, CompareAxis::Left, 0, true, false)
            .expect("finds")
            .map_or((0, 0), |target| (target.left_row, target.right_row));
        viewer.compare_lines(id, CompareSide::Left, at.0, 1000).expect("lines");
        viewer.compare_lines(id, CompareSide::Right, at.1, 1000).expect("lines");
        page.push(rt::since(start));
        viewer.close_session(&opened.session_id).expect("closes");
    }
    let mut ops = Vec::new();
    for _ in 0..RUNS {
        let start = rt::now();
        let read_one = |side, opened: &OpenedFile| ReadSide {
            side,
            size: opened.total_bytes,
            bytes: read_bytes(opened, side, &|| false, &mut |_| {}).expect("reads"),
        };
        let (left, right) = decode_pair(
            read_one(CompareSide::Left, &left_opened),
            read_one(CompareSide::Right, &right_opened),
        )
        .expect("decodes");
        read.push(rt::since(start));

        let start = rt::now();
        let ids = line_ids(&left, &right, options);
        keys.push(rt::since(start));

        let start = rt::now();
        let raw = diff_ids(&ids, DIFF_DEADLINE, &|| false).expect("nothing stops it").ops;
        diff.push(rt::since(start));

        let start = rt::now();
        ops = slide(raw, &left, &right, options);
        slid.push(rt::since(start));

        let owned = ops.clone();
        let start = rt::now();
        let paired = Diff::new(
            &left,
            &right,
            LineDiff {
                ops: owned,
                coarse: false,
            },
        );
        pairing.push(rt::since(start));

        let start = rt::now();
        let built = Layout::build(&left, &right, &paired, &view(ignore_whitespace));
        layout.push(rt::since(start));
        drop(built);
    }

    Reading {
        left_mib,
        read: median(read),
        keys: median(keys),
        diff: median(diff),
        slide: median(slid),
        pair: median(pairing),
        layout: median(layout),
        end_to_end: median(end_to_end),
        page: median(page),
        changed_lines: changed_lines(&ops),
        ops: ops.len(),
        peak_mib,
        retained_mib,
    }
}

#[test]
#[ignore = "bench: run with --release, see the module doc"]
fn compare_bench_at_the_caps() {
    // (case, ignore whitespace)
    let cases = [
        (Case::Identical, false),
        (Case::Scattered(10), false),
        (Case::Scattered(10), true),
        (Case::Scattered(100), false),
        (Case::AllDifferent, false),
        (Case::BlockMoved, false),
        (Case::Repetitive(10), false),
        (Case::Repetitive(100), false),
        (Case::Repetitive(500), false),
    ];
    eprintln!();
    eprintln!(
        "| case | left (MiB) | read+decode, both (ms) | keys (ms) | diff (ms) | slide (ms) | pair (ms) | layout (ms) | end to end (ms) | first page (ms) | ops | changed lines | peak heap (MiB) | retained heap (MiB) |"
    );
    eprintln!("| --- | --: | --: | --: | --: | --: | --: | --: | --: | --: | --: | --: | --: | --: |");
    for (case, ignore_whitespace) in cases {
        let r = measure(case, ignore_whitespace);
        let name = if ignore_whitespace {
            format!("{}, ignoring whitespace", case.name())
        } else {
            case.name()
        };
        eprintln!(
            "| {} | {:.1} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            name,
            r.left_mib,
            ms(r.read),
            ms(r.keys),
            ms(r.diff),
            ms(r.slide),
            ms(r.pair),
            ms(r.layout),
            ms(r.end_to_end),
            ms(r.page),
            r.ops,
            r.changed_lines,
            r.peak_mib,
            r.retained_mib
        );
    }
}
