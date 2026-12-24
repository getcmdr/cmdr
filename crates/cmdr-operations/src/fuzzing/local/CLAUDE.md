# Generated sequences on the real disk (`fuzzing/local/`)

`../CLAUDE.md`'s programs, against the local engines (`transfer/copy/`, `transfer/move_op/`) and the undo behind
History, in a scratch folder on the real disk. Test code only (`cfg(test)`).

## Module map

`fence.rs` and `fenced_volume.rs` (what keeps a program in its scratch folder), `program.rs` (the byte format, the
shrinker's candidates), `world.rs` (`Disk`: the tree, reading it back), `run.rs` (`run_program`: engine, steps,
`Moments`), `seeds_tests.rs` (the committed programs, one test each), `hunt_tests.rs` (the hunt and the replay, by
hand), `judge_tests.rs`. `seeds.mutants.json`: one engine break per judge message.

## Must-knows

- **❗ These programs delete and overwrite real files.** Every path stays in the scratch folder because `fence.rs`
  checks it, ❌ never because the generator is right. Its five guards: `DETAILS.md` § "The fence".
- **❌ No link target with a `..` or an absolute path** (`world.rs::LINKS`): a step may carry it anywhere.
- **❌ Never another volume than the `FencedVolume` here**: an undo acts through it, and on Windows a plain one rooted
  in the scratch folder still goes wherever a path says.
- **A cancel counts moments, ❌ never time**: a new wait or sleep makes a program replay differently.
- **The judge is the shared step oracle** (`../../transfer/volume/safety_oracle/`), ❌ never an inline assert. An undo's
  clauses are its `undo_transfer.rs`.
- **A finding is a bug or a harness fault**, as in `../CLAUDE.md`: ❌ never weaken a clause or tune a seed away from it.
- **❌ Never rename a seed without its record** in `seeds.mutants.json`.
- **Two names in the pool never differ by case or Unicode form alone**: a Mac's or Windows' disk holds them as one.

Scope, the format, hunting, and what's left out: `DETAILS.md`.
