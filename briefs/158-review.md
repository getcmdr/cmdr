Strict review of `holiday/158-honest-errors` (issue #158, items 1 to 4). Report in its last commit.
- ❗ Item 4: retiring a displaced volume now follows the swap, so two watchers and two connections overlap for a moment. Try to break it with tests: a copy, a move about to remove its originals, a delete, and an undo running on the old volume while the new one takes over; two takeovers at once; the same instance registered twice; a drop in between. Nothing may act on the wrong share, and no retire may be missed or run twice.
- Item 1: every caller of the five wrappers has a decision, none is left with an unhandled rejection, and nothing that writes ever falls back to `root` or home after a failure. "A lookup that times out still means `root`, as before": say for each writing path (paste, drop, copy, move, new folder) whether that can put files on the wrong drive. If it can, fix it, test first.
- Item 2: no password, or name of a Keychain item, in a log, an error report, or an agent's answer. A refused save never drops a password that worked before.
- Item 3: the filled-in address holds no password.
- Read the three English texts as a person would.
- "Connect directly" on a mounted share only logs a refused save: leave it, the lead files it.
- Report at most 30 lines, with what to click on a Mac.
