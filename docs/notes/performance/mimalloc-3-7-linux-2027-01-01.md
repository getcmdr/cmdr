# mimalloc 3.7.3 against 3.3.2 in the Linux app (2027-01-01)

**What this settles:** whether Linux, which ships on mimalloc, can move from the `mimalloc` 0.1 crates to 3. **Verdict:
yes, with one option set back to its old value.** As it comes, 3.7.3 is as fast but settles ~40 MiB higher after a
burst. With `allow_thp` = 1, it settles ~45 MiB lower than 3.3.2 and is as fast within the spread. Cmdr sets that in
`configure_global_allocator` (`crates/cmdr-fs/src/process_memory/allocator.rs`).

Linux was on mimalloc v3 already: `libmimalloc-sys` 0.1.49 bundles v2.3.2 and v3.3.2 and builds v3 unless its `v2`
feature is on, and the built binary holds v3's `page_commit_on_demand` option name. So this compares 3.3.2 with 3.7.3.

## What changed between the crates

Read from both crates' `build.rs` and C sources:

- **Same**: secure mode off, no malloc override, `MI_DEBUG` 0, purge delay 1,000 ms, 1 GiB arenas, `mi_process_info`'s
  signature and meaning, the macOS VM tag (100), and the `mimalloc` name on Linux mappings.
- **`allow_thp` went from 1 to 2**: on a system with transparent huge pages (`always` or `madvise`), freed memory goes
  back to the OS only in whole 2 MiB pages. This is the one that shows, below.
- **`arena_purge_mult` went from 1 to 4**: free arena memory waits 4 s before going back, except ranges of 32 MiB and
  up, which go at once. Left at 4: 1 cost ~6% more CPU in the burst for ~30 MiB less at rest.
- **Detailed stats (`MI_STATS` 1) and sampled-profiler support (`MI_PROFILE` 1) are now compiled in** by default.
  Neither prints anything unless asked.
- **The Rust side inlines its small-allocation path**, so the binary's code grows by 7.8 MB (186.8 to 194.7 MB of
  `text`, unstripped, aarch64).

## Setup

- **Binaries**: release builds (`pnpm tauri build --no-bundle`, thin LTO) of the same source at `1a7567ab04`, differing
  in the two crates. The candidate also has the `configure_global_allocator` call.
- **Machine**: an Ubuntu 26.04 container in OrbStack (kernel 7.3.7, aarch64, 16 CPUs, 15.7 GiB, huge pages on
  `madvise`), on David's M3 Max, with no network. Load average in the VM at most 6.1, usually about 2.
- **Load**: the real app under Xvfb, driven over its agent socket (`cmdr-cli mcp`). Fresh data dir per run. It indexes
  the container's disk (1,639,100 entries, 1.2 M of them generated), then does three rounds of four searches (`*.pdf`,
  no match, `report`, `e`), a 200,000-entry folder, and a 100,000-entry folder, then sits idle for two minutes.
- **Order**: one run at a time, arm order reversed every other round. Two series: four rounds with the option set
  through `MIMALLOC_ALLOW_THP=1`, then three with the candidate build. Both gave the same settle (426 and 433 MiB), so
  they're pooled. A scan-only series of 12 rounds followed.

## Memory

MiB of anonymous memory in the main process (`RssAnon`), median [min–max] of seven runs per arm:

- **30 s after the burst**: 3.3.2 688 [584–751]; 3.7.3 as it comes 512 [490–536]; with `allow_thp` 1 426 [419–483].
- **2 min after the burst**: 472 [441–507]; 512 [489–535]; **426 [418–452]**. In whole-process RSS: 692, 738, 651.
- **Peak in the burst**: 922 [831–1,246]; 1,065 [862–1,082]; 820 [772–1,095]. The ranges overlap, so read it as "no
  higher".
- **Peak RSS since launch (`VmHWM`)**: 1,143 [1,069–1,467]; 1,289 [1,085–1,307]; 1,045 [998–1,318].
- **Peak during the index scan** (12 scan-only runs): 842; 766; 767.

## Speed

Median [min–max], 3.3.2, then 3.7.3 as it comes, then with `allow_thp` 1:

- **Index scan, s** (12 runs each): 3.8 [3.7–6.6]; 3.8 [3.5–3.9]; 3.8 [3.7–4.0]. User CPU: 6.42; 6.46; 6.48.
- **First search, loads the arena, ms**: 114 [104–137]; 119 [104–122]; 119 [96–123].
- **`*.pdf`**: 17.2; 15.9; 15.8. **No match**: 6.2; 7.2; 6.6. **`report`**: 12.8; 12.1; 12.8. **`e`**: 22.6; 22.9; 22.8.
- **List 200,000 entries, ms**: 937 [814–1,026]; 921 [905–945]; 969 [903–1,007].
- **List 100,000 entries, ms**: 558 [539–607]; 574 [529–600]; 579 [546–602].
- **CPU for the whole burst, s**: 7.9; 7.9; 8.0.

The listing medians lean 3–4% slower with `allow_thp` 1, inside every arm's run-to-run spread, so a cost that small
can't be ruled out.

❗ **A scan's total CPU is bimodal (12 or 30–75 s) in every arm**: some runs spend 20–60 s more in the kernel at the
same user time. It looked like a mimalloc regression until the scan-only series showed it on 3.3.2 too. Compare user
CPU.

## Not measured

- x86_64, a desktop with huge pages on `always`, a machine with real background load, and hours of uptime.
- The `mimalloc` name on mappings: this VM's kernel lacks it.

## Turning huge pages off

`MIMALLOC_ALLOW_THP=0` settled lowest (367 and 372 MiB in two runs) but listed 4–9% slower than the one 3.3.2 run beside
it. It works through `PR_SET_THP_DISABLE`, which every program Cmdr starts would inherit, so it isn't an option for the
app.
