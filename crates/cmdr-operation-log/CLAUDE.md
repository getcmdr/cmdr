# Operation log (`cmdr-operation-log`)

The durable, cross-volume journal of every file mutation, for undo and name search. **The app's first durable DB**
(`operation-log.db`, Time Machine-backed); the others are disposable caches. Hosted in
`apps/desktop/src-tauri/src/operation_log_host/`.

## Module map

`handle.rs` (`OperationLog`: journal slot, writer, the `recording.rs` gate; `OpJournal`; at open, the rollback
reconcile, then `interrupted.rs` ends what a crash left running), `store/` (the DB, the migration ladder), `writer.rs`
(+ `writer/prune.rs`), `capture.rs` (+ `capture/open_ops.rs`), `types.rs` (typed tokens), `query.rs`, `retention.rs`,
`rollback.rs` (+ `gate.rs`, `inverse.rs`, `folder_sweep.rs`, `rotation.rs`, `names.rs`, `in_use.rs`, `wait_notice.rs`,
`came_home.rs`, `last_try.rs`, `originals.rs`, `copy_links.rs`, `order.rs`, `skips.rs`, `runner.rs`,
`self_collision.rs`, `tags.rs`, `attributes.rs`, `action_table.rs`, `target.rs`: the PLANNER, run by
`crates/cmdr-operations/src/rollback.rs`), `tree.rs` (+ `tree/`: the item tree's axis, roles, per-folder summary,
windowed view, selection), `tree_backfill.rs`; writer halves in `src/writer/`.

## Must-knows

In full: DETAILS § "Must-knows, in full".

- **The log never names its host**: its data dir, settings, runtime, and volume lookup come in.
- **DURABLE and MIGRATES; never delete-and-recreate.** Append a `Migration` to `store/migrations.rs`, ❌ NEVER edit or
  renumber a shipped step. A downgrade is refused; only an unparseable file is rebuilt (typed sqlite code).
- **NO `platform_case` collation**: `name_folded` plus plain b-tree equality keeps the file `sqlite3`-openable.
- **One writer thread, one cross-volume DB.** `record_items` BLOCKS under backpressure; a DB error drops ONE row and the
  completeness check degrades the op.
- **The flush timer holds every op's lock**: ❌ it never blocks on the writer.
- **Classification is typed end to end**, each token mapped ONLY in `types.rs`. Renaming a token is a schema change.
- **The writer stores terminal state; eligibility is `capture.rs`'s**, and a driver's note beats the per-kind rule.
- **Capture is the op's `OpJournal`, fixed at `journal_open`** and carried in the engine's op scope (❌ never extend
  `OperationEventSink`). Recording is decided ONCE per op, at open (❌ never mid-op).
- **A multi-operation undo reverses NEWEST FIRST** (`undo_order`); callers pass ids in APPLY order.
- **Rollback FAILS SAFE**: recheck each item against its snapshot AND its restore target (a copy: its original, with no
  newer link between them; a compress: everything it packed; a recorded node: the one it landed as; a tag write or
  attributes change: exactly what it left); drift, unverifiable, an occupied target, a gone original, or a stored path
  the typed reading refuses (`UnreadablePath`) ⇒ SKIP, never operate. `verify_snapshot` + `SkipReason` + `SkipTally` are
  SHARED with the in-flight reversals: ❌ don't fork them. `rolling_back` guards double-rollback and the retention race.
- **The planner PLANS; an injected `RollbackRunner` acts.** Pause parks BEFORE the item is verified; a reversal's stop
  is `StopMeans`, ❌ NOT `is_cancelled`. A retry reruns the whole item. A rename's rotation goes back whole or stays
  (`rotation.rs`). A half-done move back finishes only on its `came_home` record and equal bytes.
- **Which agent did it**: a side table the HOST fills. ❌ The engine never hears of one; a self-declared name is only
  `client_name`.
- **Op ids are UUIDv7 (`new_operation_id`)**, ❌ never v4: only v7 sorts by time.
- **The journal records what SURVIVES**, whatever the terminal state, never the mid-write partial.
- **Search spans every `row_role`; retention prunes whole ops only**, ❌ never a `rolling_back` op or its target.
- **The tree summary moves in its rows' own transaction** (a retraction's too: `retract_sources`), written only by the
  writer (❌ never an outcome by raw SQL on a built op: the reconcile trusts the summary). A summary failure marks the
  op unbuilt, ❌ never drops a row. A backfill aggregates on its own read connection, ❌ never on the writer thread.
- **❌ No interactive tree read scans an op**: O(expansion + window + toggles), gated by VM-step counts in
  `src/tree/scale_tests.rs`. One selection resolver (`src/tree/selection.rs`) for the view AND the engine.

Before non-trivial work: `DETAILS.md`.
