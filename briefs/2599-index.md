Issue #2599, one area: `crates/cmdr-index`. Follow the issue's own list: dead code, needless complexity, duplicates.
- First list what you found (file, line, proposal), then fix only the clear wins, in small commits, behavior unchanged.
- Never remove a guard, a check, or a rare-case branch because no test reaches it: list it. Leave names, comments, and formatting alone, and `src/search`, which other branches change now.
- Code only its own tests call: remove both, and say what used it once, if git tells.
- Report: lines removed, what you left and why, and what needs David as a plain list.
