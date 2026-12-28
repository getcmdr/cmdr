Strict review of #2621, deletes on a server that overlap: `holiday/2621-overlapping-deletes`. Its report is in the body of its last commit. Read the issue first.

These deletes are for good, so the one question above all others: **can a file go that the person didn't pick, or can Cmdr say a file is gone (or kept) when it isn't?** Try to break it, in this order:

1. **Drop and re-send** (`delete/outage.rs`, `delete/run.rs`): the answer to a delete is lost, the server comes back, and meanwhile someone made a new file under that name, or a folder on the way became a link. A delete that goes again must never hit the new one. The builder is least sure here.
2. **Cancel, pause, and quit with several deletes on their way**: what's counted, journaled, and shown is what happened. How long can a Cancel take at worst? If it can hang on a silent server for minutes, say so and shorten it if that's safe.
3. **Files cut off at the end** are "neither counted nor journaled, only logged". A person must not be told that all went well then: see what the end of the operation says, and make it honest with an existing text if it isn't.
4. **Order**: a folder goes only after everything in it is settled, and a file that failed keeps its folder.
5. **The shared `Window` in `removal/side_by_side.rs`**, which the move and compress sweeps use too: they must behave as before, above all the checks on an original right before it's removed.
6. A server that refuses parallel requests, answers slowly, or drops the channel at 16. The width falls back to one where a backend doesn't say otherwise.
7. The setting: its bounds hold when the settings file says 0 or 9999.

Fix what you find, red test first. `main` has moved: merge nothing, the lead rebases. Note for the lead what the settings export needs for the new setting (`settings_file/sorting.rs` on newer branches).
If one of your findings is a way to lose files that's on `main` too, describe it in the report without steps to trigger it.
