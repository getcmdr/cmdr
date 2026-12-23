# Which architectural work is worth the most (2026-12-23)

Measured on `holiday/batch-9` at `8242ee0641`. The ranking is on this first page. The seven in detail and the evidence
follow.

## The ranking

**The most valuable work isn't in the app crate. It's in the write engine, `cmdr-operations`.** That crate grew from
154,000 to 330,000 lines in two months, and one in five fixes of the last six weeks touched it (345 of 1,639). Two
designs there would stop whole kinds of bugs. #2051's biggest remaining part comes fourth, and #417 is half of it.

1. **One guarded door for everything that removes or replaces a file.** Today, at least seven places hold their own
   version of "may this file go?". With one door, a removal needs a proof, and "I don't know" never counts as yes.
2. **One record of what happened to each item**, which the end message, the history, and undo all read. Today, 16 places
   build that message by hand, and the history takes its counts from the progress bar.
3. **Stop CI from building the same tests four times.** Cheap, and no risk for people's files. It takes minutes off a
   landing, not half.
4. **Split the four hosts, then put the assistant on top of its tools** (#2051's B1 to B8, C1, and C3, which is #417).
   Until then, almost nothing can leave the app crate, and every edit there costs a full wait.
5. **Point the generated operation sequences at what they skip**: the local disk engine, undo, trash, batch rename, and
   compress (the rest of #881). A first slice of this comes before 1.
6. **Fix a transfer's file list at the key press and give it an id at once** (#1975).
7. **Finish the typed ids** (#1871 and #1869), which are under way.

**Where #2051 lands**: finish A1 to A4, which are nearly done, then do the rest as number 4. Moving files, volumes,
network, and phones apart (C2), the singleton check, the `❌` rules, and the threaded-test audit don't make the top
seven. **#417 is the second half of number 4.** Neither comes first, because they save agents time, while 1 and 2 stop
bugs that people can meet, and some of those delete files.

**What would halve the time from an edit to a green check?** Nothing cheap. In CI, six lanes end within eight minutes of
each other, so speeding up only one saves about three minutes. For an agent, only number 4 helps, and only for edits in
the parts that leave the app crate.

**How sure I am**: sure that 1, 2, and 4 are the big three and that 3 is a cheap win. Fairly sure that 1 comes before 4.
Not sure about the order of 5 to 7. The best argument against 1: most of its bugs were filed on 2026-12-23, by agents
looking for bugs in that very crate. The details are under "Trying to knock down the first place".

**Start tomorrow with three things side by side**: the list of every removal (for number 1), the local slice of number
5, and the CI trim (number 3).

## The seven in detail

Sizes are estimates. A session is one agent working through one brief. "Measured" and "estimated" say which is which.

### 1. One guarded door for everything that removes or replaces a file

- **Problem**: `cmdr-operations` removes things at 60 places in 36 files (counted with `git grep`, tests left out). Most
  only clean up temporary files. The ones that matter each carry their own rule for "is this safe?":
  - the original after a local move (`transfer/move_op/source_sweep.rs`) and after a move between volumes
    (`transfer/volume/source_sweep.rs`), each with its own `SourceStamp`
  - the originals of a compress (`packed_originals.rs`, a third stamp)
  - undoing a copy, and undoing a compress (`crates/cmdr-operation-log/src/rollback/originals.rs`)
  - what a mirror replaces (`transfer/volume/link_carry.rs`), and what a reviewed sync may overwrite
    (`target_binding.rs`)
- **"I don't know" can read as "no problem".** #1693 found it on 2026-12-04 and asked to check the other guards. #2401
  is the same mistake. The `Volume` trait makes it easy: 140 of its 145 methods have a default answer, often "none" or
  "no", so a volume type that never thought about a question still answers it.
- **Impact**: by my reading, 11 bugs of the last six weeks couldn't have been written this way: #1691, #2185, #2222,
  #2223, #2257, #2311, #2320, #2325, #2350, #2388, and #2401. Seven are open, and each can lose a file or a part of one.
- **Solution**: a `MayGo` value with private fields that only one module can make, and removal functions that take
  nothing else. It names the reason: a person deleted it, its copy landed, it was replaced, an undo, or our own temp
  file. "Its copy landed" needs what landed, what couldn't come along (tags, streams, resource forks), and a fresh look
  at the original. Questions to a volume answer yes, no, or unknown. The few that guard a removal lose their default. A
  clippy ban on `Volume::delete` and the file system's own removals keeps the door shut, as it does for app paths.
- **Size**: 3,000 to 5,000 lines, five to seven sessions (estimated).
- **Clear win or tradeoff?** A clear win in design, with a real cost: it edits the most delicate code Cmdr has.
- **Risk for people's files**: the highest on this list. Move one route at a time, keep its rule as strict as it was,
  and let the old tests pass unchanged.
- **Collides with**: the open #2298, #2350, #2388, and #2119 branches, and #1975.
- **What comes first**: land those branches (#2298 waits for David's yes), and a slice of number 5 that covers local
  moves and undo. #104's favorites case can go on by itself. Its survey is worth doing for this crate first.
- **First step**: a table of all 60 places: what goes, what proves it's safe, and what happens when the check can't
  answer. Change no code. Report anything new as `SECURITY.md` or a bug card asks.

### 2. One record of what happened to each item

- **Problem**: no single place knows how each item ended. 16 places build `WriteCompleteEvent`, which carries 13 kinds
  of extra facts beside its counts, and 9 of the 16 always send an empty list of skip reasons. The history reads its
  totals from the status that feeds the progress bar (`header_totals_from_status` in `journal.rs`). The window then
  works out sentences from the gaps: whatever has no reason "already existed".
- **Impact**: 45 of the 383 bugs filed in six weeks are an operation telling the wrong story (sorted by title and stated
  cause). For 16 of them, the cause is a count kept by hand, a dropped reason, or a missing row: #1433, #1695, #2210,
  #2248, #2250, #2264, #2288, #2312, #2333, #2339, #2346, #2352, #2383, #2392, #2396, and #2417. Ten are open. No file
  is lost, but people decide what to delete from these messages, and agents act on the same numbers.
- **Solution**: each engine reports one typed ending per item: landed (and what stayed behind), left out (with a
  reason), couldn't be reached, or removed. Counts, reasons, the history row, whether undo is offered, and what agents
  read all come from that record. A skip without a reason doesn't compile. Large runs keep totals per reason and the
  journal keeps the rows, so 200,000 files cost no extra memory.
- **Size**: the words for these facts appear in 129 Rust files and about 25 frontend files (measured). About 5,000 to
  8,000 lines and six to eight sessions, one engine at a time (estimated).
- **Clear win or tradeoff?** A clear win.
- **Risk for people's files**: low while it only reports. Medium once undo reads it, so do that part last.
- **Collides with**: every open follow-up card about counts and wording. Fix those through the record, not before it.
- **What comes first**: number 1 for the "landed" proof, so both use one type.
- **First step**: write the type and move the local copy engine to it, which today sends no reasons at all (#2339).

### 3. Stop CI from building the same tests four times

- **Problem**: four Linux jobs build the workspace's tests: `Rust tests`, `Nextest filter coverage`, `Docker fixtures`,
  and the Nextcloud job. Each also compiles the app crate a second time as a plain library, for a test build of the
  app's executable that holds no test and that only the macOS lane reads. The Windows lane already skips that with
  `test = false` in its throwaway checkout.
- **Impact (measured)**: a landing runs 191 machine minutes at the median, 126 of them in jobs that compile the app
  crate. Building the app crate's tests without that second copy took 208 CPU seconds here instead of 332, and 143
  seconds instead of 170 to 180.
- **Solution**: copy the Windows trick to the four Linux jobs. Check the nextest filters in the `Rust tests` job, whose
  build already holds every test. Run the Linux tests in two slices from one build, and give the Linux end-to-end tests
  a fourth slice, since they end last in 12 of 22 landings.
- **Size**: 200 to 400 lines of workflow and Go, one or two sessions (estimated).
- **Clear win or tradeoff?** A clear win. The landing drops from about 22 minutes to about 19, and about 10 machine
  minutes go away (estimated, not tried).
- **Risk for people's files**: none.
- **Collides with**: nothing big. **What comes first**: nothing.
- **First step**: `test = false` for the app's executable in the four jobs, and compare ten runs before and after.

### 4. Split the four hosts, then put the assistant on top of its tools

- **Problem**: 84 of the app crate's modules all reach each other. They hold 489,000 of its 517,000 lines and 8,659 of
  its 9,177 tests (measured). So no big part can leave, and every edit rebuilds all of it.
- **Impact (measured)**: after a one-line edit in the app crate, a test can start 62 seconds later (median of seven, 46
  to 64), whether the file is at the bottom or the top. For `cmdr-operations`, it's 24 seconds when only that crate is
  built. Its test build needs 7.9 GB of memory in one process. On a 15 GB machine, a normal parallel build of the
  workspace's tests was killed for lack of memory, three times out of three. The assistant, its tools, `ai`, `about`,
  and `mcp` are 172,000 lines and 3,076 tests, a third of the crate.
- **What it buys**: when the write engine left the app crate in October, building tests after an edit there went from
  16.2 to 6.8 seconds on a Mac (`transfer-extraction-baseline.md`). Clean builds stayed the same, so don't expect much
  faster CI from this. The gain is only for an agent that builds the one crate: with the whole workspace, an edit in any
  crate rebuilds the app too.
- **Solution**: as decided on #2051: B1 to B8, then each host becomes a small handle at the bottom and its wiring at the
  top, then the tools stop using the assistant. After that, `cmdr-agent-tools` can take over most of `tools/`, and the
  assistant can become a crate.
- **Size**: 5,000 to 8,000 edited lines plus large moves, 10 to 14 sessions (estimated).
- **Clear win or tradeoff?** The untangling is a clear win. The new crates are a tradeoff, and #417's second question
  should wait for the first.
- **Risk for people's files**: low. B1 (what a policy change sets off) matters for security, so it needs its own review.
- **Collides with**: #1994, #1993's next tools, and the typed ids.
- **What comes first**: A1 to A4.
- **First step**: B1 and B2, which take the circle from 78 modules to 53 by the work list's own replay.

### 5. Point the generated operation sequences at what they skip

- **Problem**: the generator from #881 runs random programs of copies, moves, zip edits, and interruptions, and checks
  that no file is lost. By its own docs, it leaves out the local disk engine, undo of anything but attributes, trash,
  batch rename, and fresh compress. That's where #2185, #2222, #2252, #2257, and #2396 were.
- **Impact**: its first hunt found six product bugs in about 62,000 programs, one of which lost a file (#1691). How many
  wait in the skipped parts, nobody knows.
- **Solution**: run the same programs in a scratch folder on the real disk engine, then add undo as a step, then batch
  rename and compress. Keep the judge as it is.
- **Size**: 2,000 to 4,000 lines, almost all test code, three to four sessions (estimated).
- **Clear win or tradeoff?** A clear win. A real disk is slower than the memory volume, so expect fewer programs an
  hour.
- **Risk for people's files**: none, and it lowers the risk of 1, 2, and 6.
- **Collides with**: little. **What comes first**: nothing.
- **First step**: one local pair of folders, copy and move only, run by hand for an evening.

### 6. Fix a transfer's file list at the key press and give it an id at once

- **Problem**: a transfer reads and checks every path before it exists as an operation. So nothing can show its progress
  or cancel it (#1946, #1952).
- **Impact (measured in #1975, in a debug build)**: at 200,000 files, 22.8 seconds until the operation had an id. It
  only hurts with huge selections. The shipped app is faster, and #1952 and #1968 already took a part of it.
- **Solution**: the start keeps the list fixed at F5, F6, or F8, as David decided, and hands out an id right away. The
  checks run inside the operation.
- **Size**: 3,000 to 5,000 lines, five to seven sessions (estimated).
- **Clear win or tradeoff?** A clear win for huge selections, a tradeoff for everyone else, since every start changes.
- **Risk for people's files**: medium. It must act on exactly the files the person saw.
- **Collides with**: numbers 1 and 2, #1869's second half, and `typed-core-plan.md` (one start per verb).
- **What comes first**: number 5's local slice.
- **First step**: measure the four stages again in a release build, since the numbers are from before those fixes.

### 7. Finish the typed ids

- **Problem**: volume, listing, and operation ids are still plain text in many places, so one can stand in for another.
- **Impact**: few bugs so far (#1433 and #1495 come close), but a mix-up could send a delete to the wrong disk. Typed
  paths show what it can do: 35 of the bugs filed up to #1225's end on 2026-12-10 were about two spellings of one path,
  and none in the 12 days after. The holiday hunt then found 14 more, mostly in archives and accented names.
- **Where it stands (measured, tests left out)**: 1,672 plain volume ids on batch 9 and 1,498 on the newest branch. 272
  listing ids, and 82 on the newest branch. 369 operation ids.
- **Size**: two to four more sessions for #1871 and #1869's first half (estimated). Its second half waits for #1975.
- **Clear win or tradeoff?** A clear win for ids that are made by hand. For the rest, stop when it gets tedious.
- **Risk for people's files**: low. The compiler finds the places.
- **Collides with**: nearly everything, in small ways. **First step**: land the branches that are open now.

## Trying to knock down the first place

- **"You're counting a bug hunt."** The strongest objection. 152 of the 383 bugs were filed on 2026-12-23 alone, by
  agents who read this very engine. Of the 163 filed on the last two days, 122 say they were read from the code or not
  tried in the app. Before that day, only 4 of 231 were about a file removed or replaced without proof. So I leaned on
  the fixes, too: before 2026-12-15, `cmdr-operations` was in 175 of 1,062 fixes (16%), and since then in 170 of 577
  (29%). The app crate had more fixes overall (487), but it also has 2.5 times the code outside tests.
- **"The bugs are rare."** True, most need an unusual setup. But they're permanent, and the first design value is to
  protect people's data.
- **"They're being fixed one by one anyway."** Also true. But each fix adds one more local rule. The crate's main
  `DETAILS.md` went from 3,034 to 4,277 lines in six weeks, and the next route starts from zero again.
- **"The rewrite could lose files itself."** That's the objection that changed the plan: a slice of number 5 comes
  first, and routes move one at a time.
- **"Number 4 helps every session, this one doesn't."** It helps sessions that edit the assistant and its tools. A
  session that edits `cmdr-operations` already has its short loop.

It holds, with less certainty than the counts suggest.

## Tempting, and not worth it now

- **One transfer engine instead of two.** The local engine and the one between volumes do differ, and it causes bugs
  (#2338, #2398). But merging 43,000 lines is the riskiest thing anyone could do here. Numbers 1 and 2 give them the
  same rules and the same record, which is most of the gain.
- **More work on CI speed than number 3.** `docs/tooling/ci.md` already found that the app crate sets the floor.
- **Sharing a process between tests.** Starting the app's test program takes about 52 of the 62 ms of a typical app
  test, and the fastest tests of the write engine take 11 ms in all. That sounds like a lot, but at four at a time it's
  under two minutes of a CI run, and it needs number 4 or thread-safe tests first.
- **Two processes for the window and the core** (#1998, #2099). No measurement or incident asks for it yet.
- **One type for file times** (#1870). Parked for a good reason: the index would see most files as changed.
- **Untangling the frontend.** Its folders are tangled as well: 61 two-way pairs, and 58 of 91 folders in one circle.
  But nothing has to be compiled there, and only 54 of the 383 bugs carry the `frontend` label. Split `FilePane.svelte`
  (2,723 lines, touched by 35 fixes) when a feature needs it.
- **Moving away from singletons everywhere.** The handles split in number 4 is the part that pays.
- **Fewer checks, fewer tests, a release cache** (#1789, #1793, #1032). Small or risky gains. #1032 also weakens a
  security promise.
- **#1496**: worth doing, but it's a small card, not architecture.

A small thing that is worth it: `bindings.ts` is made by a tool, and 385 of 4,309 commits in six weeks changed it. A git
merge rule that makes it again after a conflict would save every parallel batch some work.

## Evidence

### CI, 2026-12-09 to 2026-12-23

1,000 runs of the `CI` workflow and their jobs, read through GitHub's API. GitHub hands out at most 1,000 of the 1,076.

- **A landing with every Rust lane**: 26.3 minutes at the median from 2026-12-09 to 12-21 (76 runs), 60.5 at the 90th
  percentile. Since the split of 2026-12-22, 21.8 and 32.1 (22 runs). Green on the first try only.
- **No single long pole.** When each lane ends, median since 2026-12-22: Linux end-to-end 21.4, Rust 17.0, Windows smoke
  16.7, fixtures 15.1, macOS 13.8, Windows 13.8, Svelte 12.1, website 10.7. If the last lane took no time at all, a
  landing would be 3.1 minutes shorter at the median.
- **Queues**: half of all landing runs since 2026-12-22 have a job that waits 5 minutes or more for a machine, and a
  tenth wait 10. A single job waits 0.1 minutes at the median and 5.1 at the 90th percentile.
- **The Linux test job**: 24 logs. 5.6 minutes of building and 5.7 of running at the median, and 22 of the 24 ran every
  crate's tests.
- **Red runs**: 83 of the 372 landing runs failed and 104 were canceled, mostly by a newer push. The Windows list of
  known failures was the most common reason (31), then Linux tests (19) and macOS tests (13). Ten green runs needed a
  second try.

### Builds and tests on one machine

A Linux cloud machine with four cores and 15 GB of memory, Rust 1.100.1, building all workspace tests as the check does.
Each edit adds one small function to the file. Two compilers at a time for edits below the app crate, because four run
out of memory.

| One-line edit in                             | Seconds until the tests can run | Tries |
| -------------------------------------------- | ------------------------------- | ----- |
| The app: a low file (`redact`)               | 62, 64                          | 2     |
| The app: a middle file (`network`)           | 54, 63                          | 2     |
| The app: a top file (`commands`)             | 46, 57, 63                      | 3     |
| `cmdr-fs` (rebuilds 28 crates)               | 100, 114, 133                   | 3     |
| `cmdr-operations`                            | 80, 88                          | 2     |
| `cmdr-index`                                 | 60, 67                          | 2     |
| `cmdr-agent-tools`                           | 54, 55                          | 2     |
| `cmdr-theme` (a leaf)                        | 52, 52                          | 2     |
| `cmdr-operations`, building that crate alone | 23, 24, 25                      | 3     |

- **Reading it**: the app crate is rebuilt every time, so even a leaf costs as much as the app itself. The machine got
  faster over the hour, so small differences mean nothing. Four more readings were thrown away, because they also
  rebuilt the crate changed before them.
- **The second copy of the app crate** (number 3), built as CI does, without incremental files: today's way took 170 and
  180 seconds with two compilers. Without the copy it took 143 with four, in one try. With four, today's way ran out of
  memory twice.
- **The whole test suite**: 21,714 tests in 6.0 minutes, 24 minutes added up. 99 failed. The ones I looked at need a
  pretend phone that doesn't start on this machine.
- **The app crate's share**: 7,744 tests and 11.2 of the 24 minutes. The fastest tenth still take 52 ms. An empty run of
  its test program takes 43 ms alone, against 6 ms for `cmdr-operations`: it's 752 MB and loads 132 libraries.
- **Slow tests**: only a few. The slowest took 6.7 seconds, and 51 of the app's tests take over a second (87 seconds
  together).
- **Tests that need the app crate without needing the app**: 7,333 of 9,166 sit in files that never name Tauri, and
  6,077 of those don't use the global handles either. It's an upper bound, since what they test may use them.

### Tangles

- **App crate**: counted by `crate::` uses outside tests. 505 of 1,414 files outside tests name Tauri. 343 `static`
  items hold a lock or a value set once (#2051 counted 315 a week ago).
- **Growth**: the app crate went from 328,000 lines on 2026-10-18 to 517,000, and `cmdr-operations` from 154,000 to
  330,000, 109,000 of them since 2026-12-01.
- **Big things**: the `Volume` trait (145 methods, 12 types of volume in the crates), `bindings.ts` (33,869 lines), and
  632 Tauri commands.

### Fixes, bugs, and conflicts

- **Fixes**: 1,639 of 4,309 commits from 2026-11-11 to 12-23 start with `fix`. They touched `cmdr-operations` 345 times,
  `cmdr-fs` 190, the pane 129, the tools 118, and the app's commands 106 times. Tests and docs don't count.
- **Bugs**: 383 cards with the `bug` label. I sorted 189 of them into six kinds by title, and read the stated cause of
  about 70. A bug can be in two kinds:

| Kind                               | Bugs | Open | Before 2026-12-23 |
| ---------------------------------- | ---- | ---- | ----------------- |
| Two spellings of one path or name  | 49   | 11   | 35                |
| An operation tells the wrong story | 45   | 25   | 8                 |
| Flaky, slow, or red checks         | 38   | 6    | 31                |
| What a link is, or where it leads  | 22   | 12   | 7                 |
| A failure gets the wrong name      | 22   | 11   | 7                 |
| Removed or replaced without proof  | 21   | 11   | 4                 |

- **Conflicts**: 14 of the 26 newest unlanded `holiday/` branches conflict with batch 9 (tried with `git merge-tree`).
  68 of the 264 conflicted files are in `cmdr-operations`. Its `DETAILS.md` leads with five, and `bindings.ts`,
  `cross_fs.rs`, and `volume_walker.rs` have four each. Main's history doesn't show older conflicts.

### What I assumed, and what's missing

- A "landing" is a CI run on a pull request that isn't a light run.
- `cmdr-operations` counts include its tests (195,000 lines), unless it says otherwise.
- Not measured: builds on a Mac (the October numbers are the repo's own), any of the proposed CI changes in CI itself,
  and a new crate for the assistant.
