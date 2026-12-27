Issue #2599, one area: the library crates under `crates/`, without `cmdr-index` (done) and without `cmdr-operations`, `cmdr-operation-log`, `cmdr-search`, `cmdr-sync`, `cmdr-drives`, `cmdr-about`, `cmdr-menu`, and `cmdr-file-tools`, which other branches change now. Start with the biggest. Follow the issue's own list: dead code, needless complexity, duplicates.
- How the first sweep went, method and report: `git show 70432ed1c6 --stat` and the last commit of `holiday/2599-index-sweep`.
- First list what you found (file, line, proposal), then fix only the clear wins, in small commits, behavior unchanged on macOS, Windows, and Linux. Code used only on one platform isn't dead.
- Never remove a guard, a check, a lock, or a rare-case branch because no test reaches it: list it. Leave names, comments, and formatting alone. A name that crosses to the frontend, a settings file, a database, or a log stays.
- A test-only helper that checks shipped code stays, behind the test feature.
- Report: lines removed, what you left and why, decisions with a recommendation as a plain list, at most 40 lines.
