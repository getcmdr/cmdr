# How fast Compare by content diffs at its caps (2026-11-29)

**What this settles:** whether a text compare at the approved caps (50 MiB or 1,000,000 lines a side, #1135) can open in
about a second. **Verdict: yes for every realistic edit.** On a 4-vCPU Linux VM a 1,000,000-line pair with 1% or 10% of
its lines changed opens in ~0.4 s end to end, down from 1.4–1.8 s, and a moved block in ~0.2 s, down from 2.7 s. The
peak heap of a scattered-edit open dropped from ~250–310 MiB to ~170 MiB. Only the pathological case (no unique line to
anchor on, half the lines changed) still runs into the diff's 5 s deadline, as it did before. The mechanism lives in
`crates/cmdr-viewer/DETAILS.md` § "Compare by content"; this note is the evidence.

Scope: everything up to the op list (open, read, decode, keys, diff) and what a session keeps per side, plus the segment
layout, the slider, and the first page of marks that came with the v2 wire (§ "The segment layout").

## Where the time went

Before, at 1,000,000 lines a side (medians below):

1. **The read decoded through a copy, one side after the other.** `decode_line` turned the file's bytes into a `String`
   with `from_utf8_lossy(..).into_owned()`, a second 46 MiB buffer per side, and the sides took turns: ~180 ms for the
   pair.
2. **Keys went through a `HashMap<(Cow<str>, u8), u32>` with SipHash, unsized**: ~420–690 ms for the pair, every line
   hashed, including a common head and tail that needed no hashing at all (an identical pair paid ~510 ms).
3. **`similar`'s `Algorithm::Patience` hashed every id again and ran Myers over the unique lines.** With a deadline set
   it also skips its common-prefix shortcut, so an identical pair paid ~470 ms of diff. On scattered edits it was
   0.6–1.0 s; on a moved block, 1.9 s, and it picked the longer block as the moved one (800,000 changed lines where
   200,000 is the answer).
4. **Each line cost 12 bytes in the session** (start, end, ending) on top of its text.

## The changes

All in `crates/cmdr-viewer/src/compare/`:

1. `text.rs`: valid UTF-8 becomes the text in place (`decode_whole`, no second copy; anything else decodes as before),
   and both sides decode at once (`decode_pair` over `worker::both`) after being read in turn, so the window's progress
   bar still fills one side and then the other. A side keeps one `u32` per line (where it ends, its break read back from
   the text) instead of a 12-byte span.
2. `diff.rs`, keys: the common head and tail are matched key by key and never hashed; the middles are hashed on both
   sides at once (SipHash, randomly keyed per diff) and interned to dense `u32` ids by a pre-sized table keyed by that
   hash, with a chain that keeps a 64-bit collision exact.
3. `diff.rs`, diff: our own patience anchor step. Ids once on each side are found by counting into arrays, the anchors
   are their longest increasing subsequence (O(n log n)), and each gap between anchors goes to `similar`'s Myers through
   the same compacting hook `similar`'s own patience feeds, under the same deadline. `diff.rs` stays the only file that
   names `similar`.

Tried and dropped: interning in 64 hash shards across all cores (each shard's table small enough to stay in cache).
Interning went from ~90 to ~65 ms on this box, but sharding and gathering the ids cost ~25 ms, so the stage didn't move;
the per-line cost is the cache miss to compare a line with its first occurrence, not the table.

## Method

- **The bench**: `crates/cmdr-viewer/src/compare/bench.rs`, an `#[ignore]`d test,
  `cargo nextest run -p cmdr-viewer --release --run-ignored only --no-capture compare_bench`. It times each stage alone
  (read and decode of both sides, keys, diff, layout) and the end-to-end open through `Viewer::open_compare_for_window`,
  five runs each, and reports the median.
- **Memory**: a counting global allocator in the test binary (live bytes and their peak, over `System`), read across the
  end-to-end open. Peak is the open's high-water mark; retained is what the open session still holds. These are the
  allocations' own bytes, independent of an allocator's slack.
- **Data**: generated from fixed seeds, 1,000,000 lines a side. Code-shaped lines (~48 bytes with the break, 46.2 MiB a
  side): 10% blank and 8% closing braces repeat, the rest are nearly all unique. "Changed" replaces that share of lines,
  scattered; "100% different" is an unrelated second file; "block moved" moves 100,000 lines from 20% in to 70%.
  "Repetitive" draws every line from six ~45-byte lines (44.5 MiB a side), so no line is unique and patience has no
  anchor. Files are written per case and read back warm from the page cache.
- **Before and after**: one bench source over two binaries. Before is `d47350a88` with thin adapters giving its engine
  the bench's stage API (decoded in turn through the copy, `similar`'s patience on its interned keys); after is
  `d47350a88` plus this change, uncommitted at measuring time. Three interleaved rounds, before then after each round;
  reported is the median of the three per-round medians.
- **Machine**: a Linux VM (kernel 6.18), Intel Xeon @ 2.30 GHz, 4 vCPUs, 16 GiB, Rust 1.100.0, release profile, the test
  binary on glibc's allocator. Another agent's `pnpm check` ran alongside for part of it (load average 1.0–4.8 at round
  starts), so read the ranges, not only the medians. An M-series Mac should be faster per core.

## Results

Median ms over three rounds (verified on `d47350a88` plus this change, the bench above, 2026-11-29). End to end is the
whole `open_compare_for_window`; the stages are timed apart from it, so they don't add up exactly.

| case                            | read+decode, before | after | keys, before | after | diff, before | after | end to end, before  | after                   |
| ------------------------------- | ------------------: | ----: | -----------: | ----: | -----------: | ----: | ------------------- | ----------------------- |
| identical                       |                 176 |    70 |          509 |    33 |          473 |     0 | 1,123 [736–1,202]   | **100** [97–107]        |
| 1% changed                      |                 193 |    69 |          482 |   269 |          666 |    69 | 1,380 [1,146–1,472] | **418** [388–434]       |
| 1% changed, ignoring whitespace |                 169 |    71 |          925 |   420 |          658 |    71 | 2,014 [1,702–2,302] | **533** [515–552]       |
| 10% changed                     |                 190 |    69 |          463 |   260 |          983 |   120 | 1,753 [1,471–1,756] | **470** [421–471]       |
| 100% different                  |                 205 |    66 |          687 |   193 |          907 |   281 | 1,821 [1,512–1,835] | **553** [547–608]       |
| block moved                     |                 180 |    66 |          423 |   108 |        1,940 |    28 | 2,730 [2,719–2,732] | **226** [203–226]       |
| repetitive, 1% changed          |                 183 |    78 |           65 |   103 |           82 |    73 | 341 [326–385]       | **245** [239–273]       |
| repetitive, 10% changed         |                 183 |    74 |           68 |   110 |          582 |   588 | 897 [863–954]       | **754** [746–784]       |
| repetitive, 50% changed         |                 194 |    67 |           68 |   106 |        5,008 | 5,010 | 5,289 [5,281–5,305] | **5,208** [5,197–5,220] |

The layout stage read 0–37 ms in every case, both builds (the v1 aligned-rows layout; the segment layout below replaced
it).

Heap during the end-to-end open, MiB (identical in every round):

| case                    | peak, before | after | retained, before | after |
| ----------------------- | -----------: | ----: | ---------------: | ----: |
| identical               |          243 |   100 |              116 |   100 |
| 1% changed              |          307 |   168 |              119 |   103 |
| 10% changed             |          247 |   168 |              137 |   121 |
| 100% different          |          268 |   204 |              116 |   100 |
| block moved             |          233 |   134 |              116 |   100 |
| repetitive, 10% changed |          161 |   165 |              134 |   118 |

- **Retained is the two texts plus a little**: 2 × 46.2 MiB of text, 2 × 3.8 MiB of line ends, then the ops and the
  layout. The 16 MiB drop is the line table (12 bytes a line to 4).
- **The diffs agree**: every case changes the same number of lines before and after, except the moved block (800,000
  before, 200,000 after, the right answer) and the deadline case, whose coarse fallback differs run to run in both
  builds.
- **The repetitive cases' keys got slower** (~68 to ~105 ms): with six distinct lines, the old single pass over a
  six-entry map beat a hash pass plus an interning pass. Their reads and diffs gained more back, so their opens are
  still faster.
- **Earlier quiet runs** (load average ~2, same binary, not interleaved) read 239–277 ms end to end for 1% changed and
  ~326 ms for 10%.

## The segment layout (v2 wire)

The v2 wire (segments over each side's rows and the aligned rows, `crates/cmdr-viewer/DETAILS.md` § "Segments") replaced
the aligned-rows layout and added two stages: the slider (git's indent heuristic, on every diff's ops) and lazy
character marks. Measured on the same box and bench, 2026-11-29, one run of five medians at load average ~0.5, with two
new columns: "slide" alone, and "first page", serving 1,000 rows of each side from the first change, marks included.

| case                    | slide (ms) | layout (ms) | first page (ms) | end to end (ms) |
| ----------------------- | ---------: | ----------: | --------------: | --------------: |
| identical               |          1 |           0 |               0 |              94 |
| 1% changed              |          8 |           1 |               1 |             385 |
| 10% changed             |         23 |           5 |               1 |             405 |
| 100% different          |          3 |           0 |              22 |             498 |
| block moved             |          3 |           0 |               0 |             222 |
| repetitive, 10% changed |         25 |           4 |               1 |             783 |

- **The layout fell from 0–37 ms to 0–5 ms**: one 24-byte entry per segment instead of a run per stretch of rows, and no
  per-line walk (a side's multi-row lines are counted once, at decode).
- **The slider costs at most ~25 ms**, so end to end stayed where the table above has it; retained heap fell by 0–5 MiB.
- **The first page is the only place marks cost anything**: 22 ms where every line is modified (pairing 64-line chunks
  by similarity), about 1 ms elsewhere.

## Layout-time pairing

Pairing a modified block's lines moved from the first page of rows to the layout (`crates/cmdr-viewer/DETAILS.md` §
"Compare by content"), so the aligned view can line paired lines up. The bench gained a "pair" column (`layout::Diff`,
once per diff). Measured on the same box, 2026-11-29, one run of five medians, against the run just before the change:

| case                    | pair (ms) | end to end, before (ms) | end to end, after (ms) |
| ----------------------- | --------: | ----------------------: | ---------------------: |
| identical               |         0 |                     100 |                     84 |
| 1% changed              |         1 |                     433 |                    373 |
| 10% changed             |        35 |                     473 |                    436 |
| 100% different          |        99 |                     513 |                    581 |
| repetitive, 10% changed |        16 |                     796 |                    784 |
| repetitive, 50% changed |        44 |                   5,187 |                  5,247 |

- **One line for one line costs nothing**: most scattered edits are single-line blocks, which pair by index without
  scoring (the layout can't differ). Pairing them by similarity first cost 167 ms at 10% changed.
- **The global budget is the worst case**: 100% different runs pairing to `PAIRING_GLOBAL_BUDGET` (25,000,000 units,
  ~100 ms here) and lays the rest out by index. At 60,000,000 it took ~290 ms; 10% changed spends ~4,000,000.
- **End to end moved within noise** except where the budget is spent, and the first page stays ~1–5 ms (marks no longer
  pair anything).

## Beyond the caps

What raising the caps would cost, for the product call (the shipped caps stay 50 MiB / 1M lines per side, which the
maintainer asked to open in under a second). Measured with `LINES` in `compare/bench.rs` set to 4,000,000 and the two
caps in `compare/mod.rs` raised locally (not committed), release, same 4-vCPU Intel Xeon @ 2.30 GHz VM, median of 5,
2026-11-29, on top of `cb47256e18`. About 185 MiB a side.

| case                            |  end to end (ms) | peak heap (MiB) | retained heap (MiB) |
| ------------------------------- | ---------------: | --------------: | ------------------: |
| identical                       |              365 |             409 |                 401 |
| 1% changed                      |            1,562 |             675 |                 411 |
| 1% changed, ignoring whitespace |            2,336 |             675 |                 411 |
| 10% changed                     |            2,173 |             675 |                 487 |
| 100% different                  |            2,414 |             819 |                 402 |
| block moved                     |              863 |             538 |                 401 |
| repetitive, 1% changed          |              906 |             661 |                 397 |
| repetitive, 10% changed         |            3,252 |             661 |                 468 |
| repetitive, 50% changed         | 5,709 (deadline) |             661 |                 398 |

- **Time grows faster than the size**: 4× the lines costs 3.5–4.6× the time for scattered edits. Keys dominate (1.0–1.7
  s here), as at the caps: the intern table outgrows the cache.
- **Memory grows with the size**: ~400 MiB held per session (both texts plus a `u32` per line), up to ~820 MiB peak.
- So ~200 MiB a side would open in ~1.5–2.5 s here; a faster Mac shortens that, but it isn't sub-second.

## What's left

- **The deadline case is the deadline**: with no unique line and half the lines changed, Myers runs to the 5 s
  `DIFF_DEADLINE` and settles for a coarse script, in both builds. Lowering the deadline is a product call: it trades a
  faster open for a coarser diff in exactly this case.
- **Keys are the biggest stage now** (~110–270 ms, ~65% of a scattered-edit open), and their cost is one cache miss per
  line comparing it with its key's first occurrence. A sharded table didn't help (above). What could: comparing a line
  with its likely partner on the other side before hashing it (most lines of a mostly-equal pair match their neighbour's
  offset), so only the changed lines touch the table.
- **"100% different" spends ~280 ms in Myers** over one big gap (its only shared lines, blanks and braces, aren't
  unique, so there's nothing to anchor on).
