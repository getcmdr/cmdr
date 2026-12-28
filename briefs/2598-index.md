#2598, second half: the drive index, `crates/cmdr-index/src/indexing/`. The writer, reconcile, aggregator, and lifecycle first. The scanner's policy and coverage and the name comparison in `store/` had their run on 2026-08-05: skip them. Folder sizes that drift, an event applied twice or not at all, a rename or a delete of a folder, a scan that is canceled or resumed.

How (the issue, #2598, has the task; `docs/tooling/testing.md` § "`cargo-mutants`" has the command and the traps):

1. `cargo mutants --list` first. Pick the files where a wrong answer reaches a person: wrong content, wrong sizes, a search that misses or cannot be stopped, a hang. Leave out formatting, logging, and OS arms that cannot run on Linux; name those in the report.
2. File by file, with only the tests of that crate. This machine is slow: `-j 2` at most, watch disk space, and stop after about four hours of runs in all, the most valuable files first. ❗ A mutant that times out counts as caught only if the test really hangs because of it.
3. Every survivor: a test that fails for it, or one line why it changes nothing. One behavior per test, through the module's own functions, no test that repeats the code. If code turns out dead, take it out.
4. ❗ A survivor that shows a real bug: a failing test, then the fix, in a commit of its own. If the bug can lose or overwrite a file, do not push it: describe it in one neutral line of the report ("one more finding, not pushed") and stop there.
5. Record per file the score, the date, and what is left on purpose in the nearest `DETAILS.md`, the way `crates/cmdr-operations/DETAILS.md` does, short.

Checks: the crate's tests, `clippy`, `clippy-windows`, `rustdoc`, `--fast`. Report at most 35 lines: a score per file before and after, bugs found, what was left and why.
