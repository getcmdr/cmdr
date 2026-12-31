# Review: twelve small fixes after "Move the rest" (#261)

- **Branch**: `holiday/small-dec31-d2` (13 commits on `234f3d71ac`, which is `holiday/batch-dec31c` and lands today). No rebase needed. The builder's report is the last commit of `holiday/small-dec31-d`.
- **Push as** `holiday/small-dec31-d2-r1`.
- Item 11 of the report ("The `cmdr` command started this.") is dropped. Don't build it.

Attack these first:

1. **An unsure ending that isn't unsure any more** (`staged_write_landing_rename.rs`, `Landing::answered`, `NotSure::ended_on_a_refusal`): a refusal by a disk registered as local now counts as "it didn't arrive". Is there a way that the file is at its name all the same, that `refused_here` outlasts a later rename without an answer, or that a volume counts as local though a network is behind it (a mounted share, a FUSE disk)? What the operation keeps, stops at, and removes has to be the same as before.
2. **The commits under it changed the same files after the builder branched** (four fixes about files that somebody saves meanwhile): read where the two meet, above all `ledger.rs`, `carry.rs`, `overwrite.rs`, `move_op/mod.rs`.
3. `levels_below_the_picked` (`cmdr jobs`), when a folder on the way has the picked item's name.
4. The listing clock: a server that sends a byte now and then forever.
5. The trash's record without a job: exactly one record, also when the write to the log is refused.
6. The new texts in all 13 languages: true, short, and in the words that the rest of the app uses.

Small addition: a partly done row gets the title on its own line too, like one that couldn't finish.
Run `pnpm check bindings-fresh removals file-length module-cycles` as well: the builder edited `bindings.ts` by hand.
