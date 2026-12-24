# Generated write sequences (`fuzzing/`)

The harness behind getcmdr/cmdr#881: a volume pair of `InMemoryVolume`s, each playing a real backend, driven by the
write engine. Behind `feature = "fuzzing"` (implies `testing` and `tokio/test-util`); the crate's self dev-dependency
turns it on, so clippy and nextest cover it.

## Module map

`personality.rs` (`Backend::row`, the one capability table; `Personality::normalize`; `Pair`; the wrapper stack),
`scripted_volume.rs` (`ScriptedVolume`, the outermost layer, and the shared `CallTrace`), `interrupt.rs` (the `Script`
firing a step's interrupt), `program.rs` (the byte format), `world.rs` (trees), `picks.rs` (picked paths), `run.rs`
(`run_program`: runtime, engine, steps, the transcript), `zip_steps.rs` (the steps with an end in `/box.zip`), `sink.rs`
(`StepSink`, every prompt's answer and the settle count), `judge.rs` (snapshots, the step oracle per step, the
end-of-program check, `Tamper`), `attribute_steps.rs` + `attribute_run.rs` (attribute changes, undo), `seeds.rs` (the
listed programs, committed as `fuzz/seeds/write_sequences/`; the sharded replay), `routes.rs` (each `Route` told from a
step's trace), `shrink.rs` (the shrinker), `mod.rs` (`write_sequences`, the fuzz target's call, and its digest mode).
The local disk's own programs: `local/CLAUDE.md`. Bit layouts, table sources, determinism: `DETAILS.md`.

## Must-knows

- **Every personality comes from `Backend::row`.** ❌ Never set an `InMemoryVolume` knob on a side outside
  `Personality::store`: a combination no backend presents yields findings that aren't bugs. A row changes only with the
  backend crate's `volume_impl.rs`, cited on the row.
- **The stack is `ScriptedVolume` over (`OutageVolume::forwarding` over) the store**, built by `Personality::stack`. The
  engine gets `SideStack::volume`; seeding and snapshots read `SideStack::store`.
- **`ScriptedVolume` is a full forward with `traced by`**: every async call is traced once, at call time, with its
  thread; sync getters aren't. ❌ Don't hand-write a forwarding method there: the full forward is what keeps every
  answer the inner volume's.
- **Pair rules**: never two Local sides, never a same-volume Local side (`Pair::normalize` turns that side into SMB).
- **No `local_path`, no `supports_local_fs_access`** on any side: the first would hand the pair to the local engine, the
  second would run a zip edit on a host path.
- **❌ No `std` clock, thread pool, or random name in the harness**: the same input must make the same calls. A new map
  an I/O loop walks, or a new uuid in a name, breaks that: run the seeded determinism cell (`DETAILS.md` §
  "Determinism") after touching the engine's walks.
- **An interrupt fires only from the trace's `Script`**, through the `traced by` hook's `Firing`: ❌ never arm the
  outage double's own counters (`drop_at_*`) or a fault knob mid-run, or one count names two different faults.
- **Before every zip step the archive gets a fresh `ArchiveVolume` and route** (`zip_steps.rs::route_zip`): the test
  registry forgets no index, and a stale one reads entries that are gone.
- **A call from the blocking pool records only while the runtime is parked** (`scripted_volume.rs::Turnstile`): a
  remote-backed archive reads its parent there, and without it its place in the trace is the wall clock's.
- **Every prompt is answered inside its emit** (`StepSink`): an answer from a task waiting on the clock deadlocks a
  prompt parked on a blocking thread.
- **A seed's bytes come from its listed program**: change `seeds.rs`, then rewrite the folder with
  `CMDR_SEQ_WRITE_SEEDS=1` (`DETAILS.md` § "Seeds and the replay"); the sync test fails on drift.
- **A finding is a bug or a harness fault, ❌ never a seed to tune away**, and ❌ never weaken an oracle clause to pass
  a program (that needs David's OK). Classes and the fix loop: `DETAILS.md` § "A finding, start to end".
- **Every step is judged by the step oracle** (`transfer::volume::assert_step_was_safe`), ❌ never by an inline assert
  here: clauses in `../transfer/volume/safety_oracle/` (`step.rs`, `attributes.rs`), messages in its `messages.rs` (each
  a mutant record's `expect`).
