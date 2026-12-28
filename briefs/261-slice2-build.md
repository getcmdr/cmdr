# Build: #261, second engine slice

Your branch: `holiday/261-carry-on-2`. It stands on the reviewed first slice (the engine can carry on past a file that fails, behind `OperationsBuilder::carrying_on_past_failures()`). Read first: the issue with all its comments, `crates/cmdr-operations`' `CLAUDE.md` and `DETAILS.md` parts on carrying on, `carry_on.rs`, and the body of the last commit of `origin/holiday/261-carry-on-engine-r1` (the review).

Engine only. The switch stays OFF in the app: with it off, nothing changes, and that needs to stay proven.

1. **A bad sector**: a read error on one file (EIO and its Windows counterparts) gets its own typed error, told apart from a drive that's dying or gone. With the switch on, that file goes on the list and the job goes on, but only while the source drive still answers: check the way the first slice does for "not found". Several in a row, or a drive that stops answering, still stops the job. When unsure, stop.
2. **A folder the scan can't read** (no permission): goes on the list as one entry, and the rest goes on. A move never removes that folder or any folder above it. A count of what's inside is unknown, so never claim one.
3. **"Not sure" items**: when a server is lost and nobody can tell whether the current file landed, the end result names that file as not sure, apart from those that failed. A move keeps the original of every such file.
4. **`write-cancelled` carries the list too**, as `write-complete` and `write-error` do.
5. **Left from the review**: `carry_on.rs:52`, past the first 500 items a file and then its whole folder can count twice. Fix it if the fix stays small, else say so.

The safety oracle and the fuzz programs run with the switch both ways: script each of these failures into them. Every rule about not deleting an original needs a test you've seen red.

Not here: history status, the summary dialog, Retry, texts. If something needs one of those, name it in the report.

This gets a strict review afterwards, so name the places where a wrong delete could hide.
