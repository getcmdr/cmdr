# What a folder search pays to have the newest files (2026-12-25)

GitHub #2481: a search limited to a folder now catches the arena up first (`volumes::catch_up_volume`), so it finds a
file made a moment ago. The question before building: does such a search often wait longer than a second, and how often
does it copy the whole arena? **Verdict: at the pace a person or an agent searches, no, and seldom.** The mechanism
lives in `apps/desktop/src-tauri/src/search/DETAILS.md` § "Decision 12".

## Method

- **Harness**: `bench_catching_up_for_folder_searches` (`apps/desktop/src-tauri/src/search/volumes/bench.rs`), release
  build, on a made-up index: folders of 20 rows, a hundred folders to a folder above, dense ids. It commits five rows
  every 175 ms, rebuilds the arena at most every 30 s as `get_loaded` does, and runs each kind of searcher for 65 s.
  Every search scans the whole drive, so it holds the arena for the longest a search can.
- **Environment**: a four-core cloud VM (Xeon, 2.1 GHz, 15 GB, Linux), not a Mac. **Cold** means the OS page cache was
  dropped every two seconds.

## Numbers

One catch-up, with nobody else holding the arena: 1.5 ms for one new row on 5 M rows and 2.6 ms on 8 M, 6.7 and 8.0 ms
for 10,000 rows. With another search still reading the arena, it copies all of it: 90–110 ms on 5 M, 170–190 ms on 8 M.
A background rebuild, which a folder search may have to wait out: 0.6–0.7 s on 5 M, 1.0–1.2 s on 8 M (1.4–2.5 s cold).

How long searches waited for their arena, before the limit below (median / p99 / longest, and how many over 1 s):

- **A person**, a search every 1.1 s (the dialog searches by itself 1 s after the last key): 5 M 2.3 ms / 3.5 ms / 3.7
  ms, 0 of 60. 8 M 3.2 ms / 71 ms / 90 ms, 0 of 60. 8 M cold 3.9 ms / 1.4 s / 1.8 s, 2 of 60.
- **An agent**, five searches at once every 3 s: 5 M 2.7 ms / 0.83 s / 1.1 s, 1 of 110. 8 M 3.6 ms / 12 ms / 1.4 s, 2
  of 110. 8 M cold 4.9 ms / 2.5 s / 3.2 s, 4 of 110.
- **Stress**, a search every 150 ms, which nothing in the app does: 5 M 2.2 ms / 0.43 s / 0.64 s, 0 of 433. 8 M 0.32 s /
  1.2 s / 1.5 s, 8 of 431.

Searches answered from another arena than the one they found, which counts both a copy and a rebuild that landed: a
person 0 of 60 (5 M), 3 (8 M), 5 (8 M cold); the agent 4 of 110, 0, 10; stress 23 of 433 (5 M), 328 of 431 (8 M).

## What that decided

- **A search that waited takes the arena somebody read since it asked.** Without that, the 8 M stress run queued up:
  each catch-up copied the arena behind the search before it, and the median wait was 2.4 s, the longest 15.6 s, 356 of
  432 over a second. On 5 M it never tipped over.
- **Two arenas of a volume at most** (`volumes/live_arenas.rs`). Without a limit, each search that overlapped one still
  reading got a copy of its own.

## What the limit does to memory

The same bench and VM on the same day, warm, with the background rebuild going on (it's most of the peak in the quiet
runs). Memory is the process's anonymous RSS, sampled every 100 ms; the longest wait for an arena is in brackets. The
indexes grew by some 24,000 rows a run. "Without the limit" is the shipped build with the limit lifted.

- **An agent**, five at once every 3 s: 5 M 1.0 GiB before (1.2 s), 1.0 GiB after (1.4 s). 8 M 1.9 GiB (1.7 s), 1.5 GiB
  (2.3 s).
- **Stress**, one every 150 ms: 5 M 1.5 GiB and 3 arenas in searches' hands at once (1.0 s), then 1.0 GiB and 2 (1.0 s).
  8 M 8.9 GiB and 16 arenas (2.0 s), then 2.1 GiB and 2 (2.1 s).
- **One every 50 ms** (the crowd took its place in the bench), faster than this VM answers them: stopped at 12 GiB
  within seconds on both sizes, then 1.8 GiB (5 M) and 2.0 GiB (8 M). The queue of searches grew until each run ended
  early, so there are no waits for it.
- **A crowd**, 20 searchers that never pause: 5 M 1.7 GiB and 3 arenas (1.2 s) without the limit, 1.3 GiB and 2 (1.8 s)
  with it, 1.2 GiB with no catch-up at all. 8 M 2.5 GiB and 4 arenas (3.8 s), 2.1 GiB and 2 (1.8 s), 1.6 GiB.

What it costs: more of the searches in a rush wait. On 8 M, 58 of 432 stress searches waited over a second where 16 did.
A person's and an agent's paces wait about as before.

If that wait ever matters in the app, answer the new rows from a small second source beside the arena
(`CoveredHalf::merge`) instead of copying it.
