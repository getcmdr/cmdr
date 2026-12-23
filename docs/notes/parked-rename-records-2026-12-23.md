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

A change of case parks an item per file on macOS and Windows, so by this figure 10,000 of them would cost up to a second
more. Not measured there.
