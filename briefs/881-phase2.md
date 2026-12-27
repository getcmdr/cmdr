Build phase 2 of issue #881: the app dying in the middle of an operation. The issue's comment of 2026-12-21 is the design and wins over older text; read it, then `crates/cmdr-operations/src/fuzzing/DETAILS.md` and the note `docs/notes/generated-sequences-yield-2026-12-04.md`.
- At call `k` the fake volume freezes: no later call of the old engine changes anything, cleanup on drop included. Then a new engine claims the same ledger folder and sweeps. Every `k` around the swaps and sweeps for the committed seeds, drawn ones for generated programs.
- The ledger's last queued records may or may not have reached the disk: try both.
- The oracle after the sweep is exactly the issue's rule. ❗ Never loosen it to get green. For each message one failing mutant on record.
- `main` has changed since the design: one-step replaces (#445), the Trash and archive moves, small uploads under a temporary name (#2117), and saves of remotely edited files. Cover the ones that run over the fake volume, and list the rest.
- A finding: keep the shortest program as a red test marked with its reason, describe it in the report as program, crash point, what is lost. Don't fix the engine here. ❗ If one loses data, name only "finding N" in commit messages, no details in public issues.
- Keep the replay on every land under a few seconds, the long hunt in the nightly job. A Windows machine in CI is far slower.
- It gets an expert review. Report at most 40 lines: what's modeled, what isn't, findings, how you know the freeze is complete.
