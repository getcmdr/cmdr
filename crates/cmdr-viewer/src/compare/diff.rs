//! The diff engine: the one file that names `similar`. Everything above it speaks our
//! own [`Op`], so swapping the engine touches nothing else.
//!
//! Lines are diffed by key, and the key is ours: a line's text (spaces and tabs dropped
//! under "ignore whitespace") plus how it ended (CRLF and LF one ending under "ignore line
//! endings"; a missing final break always its own).
//!
//! The pipeline, sized for the caps (1,000,000 lines a side): the common head and tail
//! are matched by comparing keys directly, so they're never hashed; the lines between are
//! hashed on both sides at once and interned to dense `u32` ids; patience anchors (ids
//! once on each side) are found by counting into arrays and a longest increasing
//! subsequence; and only the gaps between anchors go to `similar`'s Myers, under the
//! deadline. Measured: `docs/notes/performance/compare-diff-speed.md`.

use std::collections::HashMap;
use std::collections::hash_map::{Entry, RandomState};
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};
use std::ops::Range;
use std::time::Duration;

use cmdr_fs::rt::{self, Instant};
use similar::algorithms::{Capture, Compact, DiffHook, NoFinishHook, Replace, myers};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use super::slider::slide;
use super::text::TextSide;
use super::{DIFF_DEADLINE, LineEnding};
use crate::worker;

/// One stretch of a diff, by index into each side's sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Equal {
        left: usize,
        right: usize,
        len: usize,
    },
    /// Only on the left.
    Removed {
        left: usize,
        len: usize,
    },
    /// Only on the right.
    Added {
        right: usize,
        len: usize,
    },
    /// A run of left items that became a run of right items.
    Replaced {
        left: usize,
        left_len: usize,
        right: usize,
        right_len: usize,
    },
}

/// What two lines may differ in and still count as equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LineKeyOptions {
    pub ignore_whitespace: bool,
    pub ignore_line_endings: bool,
}

/// Diffs two sides line by line (patience, which keeps unique lines such as function
/// headers anchored), under [`DIFF_DEADLINE`]: past it the engine settles for a coarser
/// diff that is still a valid edit script. Each ambiguous insert or delete then slides to
/// its natural boundary (`slider.rs`).
pub(crate) fn diff_lines(left: &TextSide, right: &TextSide, options: LineKeyOptions) -> Vec<Op> {
    diff_lines_within(left, right, options, DIFF_DEADLINE)
}

pub(crate) fn diff_lines_within(
    left: &TextSide,
    right: &TextSide,
    options: LineKeyOptions,
    deadline: Duration,
) -> Vec<Op> {
    let ops = diff_ids(&line_ids(left, right, options), deadline);
    slide(ops, left, right, options)
}

/// Diffs two token sequences (the inline word diff) under `deadline`.
pub(crate) fn diff_tokens<T: Hash + Eq>(left: &[T], right: &[T], deadline: Duration) -> Vec<Op> {
    diff_slices(left, right, Algorithm::Myers, deadline)
}

fn diff_slices<T: Hash + Eq>(left: &[T], right: &[T], algorithm: Algorithm, deadline: Duration) -> Vec<Op> {
    capture_diff_slices_deadline(algorithm, left, right, Some(rt::now() + deadline))
        .into_iter()
        .map(op_of)
        .collect()
}

fn op_of(op: DiffOp) -> Op {
    match op {
        DiffOp::Equal {
            old_index,
            new_index,
            len,
        } => Op::Equal {
            left: old_index,
            right: new_index,
            len,
        },
        DiffOp::Delete { old_index, old_len, .. } => Op::Removed {
            left: old_index,
            len: old_len,
        },
        DiffOp::Insert { new_index, new_len, .. } => Op::Added {
            right: new_index,
            len: new_len,
        },
        DiffOp::Replace {
            old_index,
            old_len,
            new_index,
            new_len,
        } => Op::Replaced {
            left: old_index,
            left_len: old_len,
            right: new_index,
            right_len: new_len,
        },
    }
}

/// Two sides as line ids: the common head and tail by length, and the lines between
/// them, each as the dense id of its key (equal keys, equal ids).
pub(super) struct LineIds {
    prefix: usize,
    suffix: usize,
    left: Vec<u32>,
    right: Vec<u32>,
    /// How many distinct keys the middles hold: every id is below it.
    distinct: usize,
}

/// Keys both sides' lines: matches the common head and tail key by key, then hashes the
/// middles (both sides at once) and interns them.
pub(super) fn line_ids(left: &TextSide, right: &TextSide, options: LineKeyOptions) -> LineIds {
    let same = |l: usize, r: usize| {
        let (a, b) = (Key::of(left, l, options), Key::of(right, r, options));
        a.ending == b.ending && same_text(a.text, b.text, options)
    };
    let shorter = left.len().min(right.len());
    let prefix = (0..shorter).take_while(|&i| same(i, i)).count();
    let suffix = (0..shorter - prefix)
        .take_while(|&k| same(left.len() - 1 - k, right.len() - 1 - k))
        .count();
    let left_middle = prefix..left.len() - suffix;
    let right_middle = prefix..right.len() - suffix;

    // Randomly keyed per diff: a file crafted to collide can't make the table slow.
    let state = RandomState::new();
    let (left_hashes, right_hashes) = worker::both(
        || hashes(left, left_middle.clone(), options, &state),
        || hashes(right, right_middle.clone(), options, &state),
    );
    let mut interner = Interner::new([left, right], options, left_middle.len());
    let left_ids = interner.intern(Side::Left, left_middle, &left_hashes);
    let right_ids = interner.intern(Side::Right, right_middle, &right_hashes);
    LineIds {
        prefix,
        suffix,
        left: left_ids,
        right: right_ids,
        distinct: interner.reps.len(),
    }
}

/// One line's key: its text, and how it ended as the options see it.
struct Key<'a> {
    text: &'a [u8],
    ending: u8,
}

impl<'a> Key<'a> {
    fn of(side: &'a TextSide, index: usize, options: LineKeyOptions) -> Self {
        // A missing final line break stays a difference either way: the option is about
        // CRLF against LF, and a file that ends mid-line really does differ.
        let ending = match (side.ending(index), options.ignore_line_endings) {
            (LineEnding::Lf, _) | (LineEnding::CrLf, true) => 1,
            (LineEnding::CrLf, false) => 2,
            (LineEnding::None, _) => 3,
        };
        Self {
            text: side.line_bytes(index),
            ending,
        }
    }
}

/// Whether lines `a` and `b` of one side are one key under `options` (the slider's
/// comparison: a block may slide over a line only onto a line with its key).
pub(super) fn same_key(side: &TextSide, a: usize, b: usize, options: LineKeyOptions) -> bool {
    let (x, y) = (Key::of(side, a, options), Key::of(side, b, options));
    x.ending == y.ending && same_text(x.text, y.text, options)
}

/// Whether two lines' texts are one key. Spaces and tabs are ASCII, so dropping their
/// bytes never splits a UTF-8 character.
fn same_text(a: &[u8], b: &[u8], options: LineKeyOptions) -> bool {
    if a == b {
        return true;
    }
    options.ignore_whitespace && kept_bytes(a).eq(kept_bytes(b))
}

/// `text` without its spaces and tabs, as the runs between them.
fn kept_runs(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|byte| matches!(byte, b' ' | b'\t'))
        .filter(|run| !run.is_empty())
}

fn kept_bytes(text: &[u8]) -> impl Iterator<Item = &u8> {
    kept_runs(text).flatten()
}

/// Each line's key hash, for `lines` of `side`.
fn hashes(side: &TextSide, lines: Range<usize>, options: LineKeyOptions, state: &RandomState) -> Vec<u64> {
    let mut kept = Vec::new();
    lines
        .map(|index| {
            let key = Key::of(side, index, options);
            let text = if options.ignore_whitespace && memchr::memchr2(b' ', b'\t', key.text).is_some() {
                kept.clear();
                kept_runs(key.text).for_each(|run| kept.extend_from_slice(run));
                &kept[..]
            } else {
                key.text
            };
            state.hash_one((text, key.ending))
        })
        .collect()
}

/// A key's hash is already a hash: the table uses it as is.
#[derive(Default)]
struct PreHashed(u64);

impl Hasher for PreHashed {
    fn finish(&self) -> u64 {
        self.0
    }

    /// Never called (the table's keys are `u64`s), but a hasher must take bytes.
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    fn write_u64(&mut self, hash: u64) {
        self.0 = hash;
    }
}

const NO_ID: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(super) enum Side {
    Left = 0,
    Right = 1,
}

/// Hands out dense ids by key, in the order keys first appear (the left side first), so
/// the ids don't depend on the hash. Keyed by hash: equal hashes with different keys
/// (vanishingly rare with 64 bits, but possible) chain through `next`.
pub(super) struct Interner<'a> {
    sides: [&'a TextSide; 2],
    options: LineKeyOptions,
    by_hash: HashMap<u64, u32, BuildHasherDefault<PreHashed>>,
    /// Each id's first line: its side and index.
    reps: Vec<(Side, u32)>,
    /// The next id with the same hash, or [`NO_ID`].
    next: Vec<u32>,
}

impl<'a> Interner<'a> {
    pub(super) fn new(sides: [&'a TextSide; 2], options: LineKeyOptions, capacity: usize) -> Self {
        Self {
            sides,
            options,
            by_hash: HashMap::with_capacity_and_hasher(capacity, BuildHasherDefault::default()),
            reps: Vec::with_capacity(capacity),
            next: Vec::with_capacity(capacity),
        }
    }

    fn intern(&mut self, side: Side, lines: Range<usize>, hashes: &[u64]) -> Vec<u32> {
        lines
            .zip(hashes)
            .map(|(index, &hash)| self.id(side, index, hash))
            .collect()
    }

    /// Line `index` of `side`'s id, given its key's `hash`.
    pub(super) fn id(&mut self, side: Side, index: usize, hash: u64) -> u32 {
        let fresh = self.reps.len() as u32;
        let mut id = match self.by_hash.entry(hash) {
            Entry::Vacant(slot) => {
                slot.insert(fresh);
                return self.push(side, index, NO_ID);
            }
            Entry::Occupied(slot) => *slot.get(),
        };
        loop {
            if self.same(self.reps[id as usize], (side, index)) {
                return id;
            }
            match self.next[id as usize] {
                NO_ID => break,
                next => id = next,
            }
        }
        self.next[id as usize] = fresh;
        self.push(side, index, NO_ID)
    }

    fn push(&mut self, side: Side, index: usize, next: u32) -> u32 {
        self.reps.push((side, index as u32));
        self.next.push(next);
        self.reps.len() as u32 - 1
    }

    fn same(&self, a: (Side, u32), b: (Side, usize)) -> bool {
        let a = Key::of(self.sides[a.0 as usize], a.1 as usize, self.options);
        let b = Key::of(self.sides[b.0 as usize], b.1, self.options);
        a.ending == b.ending && same_text(a.text, b.text, self.options)
    }
}

/// Diffs [`line_ids`]' answer: the head and tail equal, the middles by patience.
pub(super) fn diff_ids(ids: &LineIds, deadline: Duration) -> Vec<Op> {
    let deadline = rt::now() + deadline;
    let mut ops = Vec::new();
    let mut push = |op: Op| match (ops.last_mut(), op) {
        (Some(Op::Equal { len, .. }), Op::Equal { len: more, .. }) => *len += more,
        _ => ops.push(op),
    };
    let (prefix, suffix) = (ids.prefix, ids.suffix);
    if prefix > 0 {
        push(Op::Equal {
            left: 0,
            right: 0,
            len: prefix,
        });
    }
    for op in patience(&ids.left, &ids.right, ids.distinct, deadline) {
        push(shifted(op_of(op), prefix));
    }
    if suffix > 0 {
        push(Op::Equal {
            left: prefix + ids.left.len(),
            right: prefix + ids.right.len(),
            len: suffix,
        });
    }
    ops
}

fn shifted(op: Op, by: usize) -> Op {
    match op {
        Op::Equal { left, right, len } => Op::Equal {
            left: left + by,
            right: right + by,
            len,
        },
        Op::Removed { left, len } => Op::Removed { left: left + by, len },
        Op::Added { right, len } => Op::Added { right: right + by, len },
        Op::Replaced {
            left,
            left_len,
            right,
            right_len,
        } => Op::Replaced {
            left: left + by,
            left_len,
            right: right + by,
            right_len,
        },
    }
}

/// Patience over interned lines: the anchors (ids once on each side, in an order both
/// sides agree on) are kept equal, and each gap between them goes to Myers under the
/// deadline, through the same compacting hook `similar`'s own patience feeds.
///
/// Decision: our own anchor step rather than `similar`'s `Algorithm::Patience`. Its
/// anchor step hashes every line again and runs Myers over the unique lines, which on
/// 1,000,000 lines cost 0.5–1.9 s; with dense ids the counts are array reads and the
/// anchors a longest increasing subsequence, O(n log n) whatever the edit.
fn patience(left: &[u32], right: &[u32], distinct: usize, deadline: Instant) -> Vec<DiffOp> {
    let mut hook = Compact::new(Replace::new(Capture::new()), left, right);
    let mut gaps = NoFinishHook::new(&mut hook);
    let (mut l, mut r) = (0, 0);
    for (anchor_left, anchor_right, len) in anchor_runs(left, right, distinct) {
        myers_gap(&mut gaps, left, l..anchor_left, right, r..anchor_right, deadline);
        let Ok(()) = gaps.equal(anchor_left, anchor_right, len);
        (l, r) = (anchor_left + len, anchor_right + len);
    }
    myers_gap(&mut gaps, left, l..left.len(), right, r..right.len(), deadline);
    let Ok(()) = hook.finish();
    hook.into_inner().into_inner().into_ops()
}

fn myers_gap<D: DiffHook<Error = std::convert::Infallible>>(
    hook: &mut D,
    left: &[u32],
    left_range: Range<usize>,
    right: &[u32],
    right_range: Range<usize>,
    deadline: Instant,
) {
    if left_range.is_empty() && right_range.is_empty() {
        return;
    }
    let Ok(()) = myers::diff_deadline(hook, left, left_range, right, right_range, Some(deadline));
}

/// The anchors as runs `(left, right, len)`: the longest chain of ids that occur once on
/// each side and keep their order, consecutive anchors merged.
fn anchor_runs(left: &[u32], right: &[u32], distinct: usize) -> Vec<(usize, usize, usize)> {
    // Per id: how often each side has it (0, 1, or 2 for "more"), and where the right has it.
    let mut left_count = vec![0u8; distinct];
    let mut right_count = vec![0u8; distinct];
    let mut right_at = vec![0u32; distinct];
    for (index, &id) in right.iter().enumerate() {
        let count = &mut right_count[id as usize];
        *count = (*count + 1).min(2);
        right_at[id as usize] = index as u32;
    }
    for &id in left {
        let count = &mut left_count[id as usize];
        *count = (*count + 1).min(2);
    }
    let candidates: Vec<(u32, u32)> = left
        .iter()
        .enumerate()
        .filter(|&(_, &id)| left_count[id as usize] == 1 && right_count[id as usize] == 1)
        .map(|(index, &id)| (index as u32, right_at[id as usize]))
        .collect();
    drop((left_count, right_count, right_at));

    let chain = longest_increasing(&candidates);
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for &(l, r) in &chain {
        let (l, r) = (l as usize, r as usize);
        match runs.last_mut() {
            Some((run_left, run_right, len)) if *run_left + *len == l && *run_right + *len == r => *len += 1,
            _ => runs.push((l, r, 1)),
        }
    }
    runs
}

/// The longest subsequence of `pairs` (increasing in their first value) whose second
/// values increase too: patience sorting, O(n log n).
pub(super) fn longest_increasing(pairs: &[(u32, u32)]) -> Vec<(u32, u32)> {
    // `tails[k]`: the pair ending the best chain of length k + 1 found so far (the one
    // with the smallest second value); `before[i]`: the pair before `i` in its chain.
    let mut tails: Vec<u32> = Vec::new();
    let mut before = vec![NO_ID; pairs.len()];
    for (index, &(_, value)) in pairs.iter().enumerate() {
        let at = tails.partition_point(|&tail| pairs[tail as usize].1 < value);
        if at > 0 {
            before[index] = tails[at - 1];
        }
        match tails.get_mut(at) {
            Some(tail) => *tail = index as u32,
            None => tails.push(index as u32),
        }
    }
    let mut chain = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied().unwrap_or(NO_ID);
    while at != NO_ID {
        chain.push(pairs[at as usize]);
        at = before[at as usize];
    }
    chain.reverse();
    chain
}
