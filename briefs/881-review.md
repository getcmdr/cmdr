Strict review of #881, phase 2, branch `holiday/881-crash-points` (its report is in the last commit), and then its findings.

**Part 1, the harness.** What matters is whether its rules can pass while a file is lost.
- Attack the oracle, the allowance for a rolled back Overwrite, the "known count per seed" numbers, and what `is_hunted` leaves out (it stays out until the findings are fixed).
- Confirm or refute oracle clause A3 as `228d7c39bd` on `main` wrote it (#2609).
- Is every part it says it doesn't model written down where the next agent looks?

**Part 2, the findings** (`fuzzing/crash/finding_tests.rs`). Reproduce each with `--run-ignored only`, then fix the engine in this order: 1, 2, 4, then 3 and 5. One commit each, the red test first, `#[ignore]` off, the seeds' numbers lowered by what really went away.
- When in doubt the file stays: a leftover copy too many is fine, one too few isn't. No fix may make a normal copy or move slower by a request per file on a server without saying so.
- Once 1 to 3 are fixed, let the nightly judge what waited for them, and hunt for at least 20 minutes over all of it. A new finding: fix it if it's small, otherwise add it as an ignored red test.
- If a fix needs a new text or changes what a person sees, say so in the report.

❗ `main` and the released app have these weaknesses, and this repo is public. No commit message, doc, comment, or report says how a file can be lost: they say what holds now ("a launch finishes a move out of a zip that was cut off"). Name findings by number only. No comments on issues.

A second strict reviewer reads your engine fixes afterwards, so list each changed engine function in the report.
