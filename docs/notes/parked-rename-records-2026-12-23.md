# What the records of parked items cost a batch rename

2026-12-23, for #2377. A batch rename now writes a line to the leftover ledger before each item it parks under a private
name, and waits until the line is written (`crates/cmdr-operations/DETAILS.md` § "An item parked under a private name").

**Setup**: a Linux cloud VM (4 cores, ext4), test profile, `cmdr-operations`' own engine on the startup disk, with an
open operation log and a claimed ledger. Start to `write-settled`, six runs per process, three processes each,
alternating between `main` (`fea59714bf`) and the change. The median of each process, in milliseconds:

| Batch                     | `main`           | With records     |
| ------------------------- | ---------------- | ---------------- |
| 10,000 renames, no swap   | 1296, 1191, 1340 | 1306, 1264, 1238 |
| 500 swaps (1,000 renames) | 263, 223, 286    | 278, 320, 301    |

- **No swap**: no difference beyond the noise. Such a batch parks nothing and writes no record.
- **Swaps**: less than 0.1 ms more per swap, the hand-over to the ledger's thread and back.

A change of case parks an item per file on macOS and Windows, so it pays for every one.

**On a Mac** (M1, macOS 27.0, APFS, test profile, load average 6 to 8, 2026-12-23): 10,000 files in one folder, start to
`write-settled`, one process, the engine with and without a claimed ledger in turns. In seconds:

| Batch                   | No ledger        | With records     |
| ----------------------- | ---------------- | ---------------- |
| 10,000 changes of case  | 3.42, 3.17, 3.19 | 4.40, 3.69, 3.71 |
| 10,000 renames, no swap | 2.26, 2.04, 2.04 | 2.15, 2.01, 2.00 |

- **A change of case**: about 0.05 to 0.1 ms more per file, as for a swap on Linux.
