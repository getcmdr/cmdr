# Review and finish #2671: the transfer table (`holiday/2671-join`)

Two builders wrote it: `ff6d35adce` (every pair copies, moves, compresses) and the last two commits (paused, canceled, rolled back, undone). Reports: `REPORT.md` of `holiday/2671-table` and `holiday/2671-table-2`.

**Review: can a cell pass although a file was lost, doubled, cut, or left behind?** That's the one question that matters. Look at what's compared after each way (both sides, names, bytes, leftovers, temporary names), at a stop that came too late, at conditions that quietly skip a cell, at the written reasons for what can't be rolled back, and at `times_parked` (must not be in a shipped build). Plant two or three breaks of your own that the reports don't name. Don't restyle.

**Then finish, one commit each:**
1. The `clippy` lane takes the features that `rust-tests` builds with (`HostCargoLaneArgs` in place of `HostCargoSelectionArgs`), as the second report suggests, for Linux and Windows too where that fits.
2. Delete the older tests that only ask whether the files arrive, as listed in the second report under "Older tests the table now covers", where a cell of the same pair runs ON EVERY LANDING and you've checked yourself that the cell asks for at least as much (dates, links, names, dials to a special server: keep those). Keep every cancel and pause test, and every `_on_garage` twin. List what went and which cell covers it, in the commit message.
3. `docs/tooling/ci.md` and the crates' DETAILS where they still name a deleted test.

Checks: the slice and the whole table on real servers (as far as your box can; say what couldn't run), `rust-tests` for the touched crates, clippy for all three systems, `--fast`, `scripts-go-tests`. Then one `ci.yml` run with `run_all` on your branch. ❌ No macOS runner switches.
