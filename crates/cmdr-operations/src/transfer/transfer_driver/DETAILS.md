# Shared transfer driver details

The scaffolding all four transfer cores run through, and the progress accounting they share. Read this before any
non-trivial work here: editing, planning, reorganizing, or advising. The transfers themselves are `../CLAUDE.md` and
`../DETAILS.md`.

## Sync and async are two siblings, not one generic

`copy_files_with_progress_inner` runs inside `spawn_blocking` with synchronous `std::fs`, and its closure captures
`&mut CopyTransaction` + `&mut HashSet<PathBuf>` + `&mut SourceItemTracker`. The three volume ops are async, awaiting
the `Volume` trait's `Pin<Box<dyn Future>>` methods. Being generic over both would force every sync caller through a
boxed-future allocation per source and lose the closure's `&mut` capture clarity, so `sync_driver.rs` and
`async_driver.rs` share types instead of a trait.

## Conflict resolution is closure-owned for sync, driver-owned for async

The async driver resolves the top-level conflict itself and never invokes the closure on a Skip; the sync driver hands
that to the closure, which is why point 2 of the data-safety contract is async-only. ❌ Don't unify the two by moving
resolution into the sync driver without moving the closure's `&mut` state with it.

## The async driver reports the verdicts it decides

With `DriverConfig::report_source_outcomes` (every volume transfer), the async driver emits `source_item_done` for the
per-source outcomes only IT decides: `Skipped` for a bulk pre-skip, a top-level Skip, and a closure's `Skipped`, and
`Failed` for an error on that source (the destination probe, the resolver, or the closure). A `Cancelled` gets nothing
(nothing was decided) and neither does `SourceNotRemoved` (the move's copy landed and its closure already said `Done`).
The closure reports `Done`, because only it knows whether anything landed and whether the source is gone. The same
driver marks a whole skipped source's rows in the transfer tree (`skip_whole`), whatever the flag says. Contract:
`../../../DETAILS.md` § "Per-source outcomes".

## A leaf's handle is its tree row

`LeafProgress` owns the file's `transfer_tree::TreeLeaf`: `begin_leaf(node)` makes the row active, `complete` settles it
done, and `Drop` without `complete` puts it back to waiting, the same three moments the ledger already had. The leaf's
high-water mark lives in the `TreeLeaf`'s counter, so the bar's in-flight share and the row's bytes are one number.
`SourceProgress` carries the top-level source's row (`for_source` finds it by path) and the tree reporter a walker
resolves children through; `skip_leaf(bytes, node)` skips a declined child's row, or its whole subtree for a folder. How
the tree stays observation-only: `../../transfer_tree/DETAILS.md` § "Observation only, structurally".

## A `Cancelled` from any closure is a cancel, ❌ never a failure

Both drivers turn every closure `Err` into the loop's ending through `PostLoopIntent::stopped_by`: `Cancelled` ends it
as `PostLoopIntent::Cancelled`, anything else as `Failed`. The async driver has three closures that can say it, and the
resolver is the one that matters most: a cancel pressed while a Stop-mode clash is on screen drops the parked slot's
sender (`../../conflict_slot.rs::abandon`), so the resolver comes back `Err(Cancelled)` instead of a decision. The
engines emit `write-cancelled` only from their `Cancelled` arm (`../volume/move_cross.rs`, `../volume/move_same.rs`),
and the moves' outer wrappers only LOG a `Cancelled` error. So a `Failed(Cancelled)` emitted no terminal event at all,
and the progress dialog stayed parked on the stale prompt until the person answered it (a cross-volume move to an SMB
share in 0.51.0). Pinned by `async_driver_resolver_cancel_ends_the_loop_as_cancelled` and the two
`*_move_cancelled_at_a_conflict_prompt_emits_cancelled_event` tests in `../volume/move_cancel_tests.rs`.

## A Stop after the last source has nothing to stop

Once every source is through, both drivers answer `PostLoopIntent::Completed` to a Stop, so an operation that did
everything it was asked says so on screen and in the history. A Rollback still ends the async loop as `Cancelled`: it
takes back what's done. What a caller owes AFTER the loop asks about the Stop itself: a cross-volume move whose landed
sources still wait for their barrier (`../volume/held_sweeps.rs`) ends cancelled and names the originals it kept.
`volume/copy.rs` reads the same answer off both its drivers (`went_through_all`). Pinned per route by
`../../source_check_cancel_tests.rs::a_cancel_after_the_last_item_is_done_still_reads_as_done_on_every_route`.

### Progress stays honest across a retry, and across leaves that overlap

Three types, one per scope (`progress.rs`): `LeafProgressLedger` holds the operation's totals, `SourceProgress` is one
top-level source's view of it (carrying the name the events are labeled with, and the throttle clock), and
`LeafProgress` is one file's handle. The reported number is `finished + sum(in-flight leaves)`, read under ONE lock.

Two things that number must survive:

- **A retry.** An attempt restarts at byte zero, so a file's own counter legitimately goes backwards. `LeafProgress`
  holds its HIGH-WATER mark, so the bar doesn't, and `complete` adds the leaf's exact size once however many attempts it
  took. ❌ Never lower the mark on a restart: the re-streamed prefix would be credited twice, a silent over-count and a
  Size bar that reaches 100% before the copy does.
- **Leaves that overlap.** A directory source streams many files at once through `volume/merge_ctx.rs::FileWindow`, all
  reporting into the same ledger. ❌ Never give them one shared high-water slot: the bar then shows whichever leaf is
  furthest along, and the next leaf to finish — any leaf, however small — resets the slot and takes the big one's
  progress off the bar. On a 664 MB folder whose largest file was 259 MB that read as the Size bar falling from ~300 MB
  back to ~80 MB, once per completed file, while the bytes were moving fine.

`complete` swaps the leaf's in-flight share for its exact byte count under one lock, so the total can't be read
half-applied; a leaf that never lands withdraws its share on `Drop`, so a failed or cancelled file stops being reported
as delivered. Reading `finished` and `in_flight` from two separate atomics reintroduces the sawtooth in miniature, so ❌
don't split them.

The file counter needs nothing: `complete` fires only after `stream_pipe_file` returns `Ok`.

### A file of unknown length: the bar on its work, its bytes beside it

A file whose length shows only at its end (a single `.gz`) reports a `FileProgress` with a `FileEstimate`: how far
through its WORK it is (the compressed bytes its decode consumed, once per pass) beside the bytes it WROTE. So a leaf
keeps two high-water marks: `work` (what it adds to `in_flight`, the bar's number) and its tree row's bytes (written,
what `written_in_flight` sums and the row shows); for a file of known length they're the same number. `estimate.rs` sums
the estimated leaves (`Estimates`, under the same lock): a leaf's first report registers its work, which grows
`bytes_total` by exactly that, a later report of more work (a file sent again with a measuring pass in front, behind the
one that was refused) grows it by the rest, and a landed one counts as its work, not its bytes, in `bytes_done`
(`Estimates::done_on_work`). Why the correction rides beside `finished` rather than in it: the serial driver reseeds
`finished` with its own tally of bytes WRITTEN between sources, and a skip credits a hint's bytes, so `finished` stays
in bytes and the work's terms are applied on top. Every event from the first then carries `size_estimate` (written
bytes, the extrapolated whole, `exact` once every such file has settled), since `bytes_done` is no longer the bytes
written. The files still to start are counted per top-level source, and a source that ends without starting one (a
`SourceProgress` dropping, or a driver's `source_ended` for a source it skips whole) takes its count with it, so a
skipped `.gz` leaves no estimate behind. A transfer with no such file left is untouched: `Estimates` holds nothing and
the event carries `None`. The ledger also writes the estimate to the status cache (`OperationStatus::size_estimate`),
beside the counters it always wrote there. The design: `../volume/DETAILS.md` § "A source of unknown length". Pinned by
`progress_tests.rs`.

### The file counter counts COMPLETED files, and the gap that opens is real

`LeafProgress::complete` fires after the write returns, so with a window of `W` the destination can legitimately hold up
to `W - 1` more files than the counter shows. On 2026-07-31 that read as "5 of 764" against 10 files already on the NAS,
and the counter was right both times: five tasks had returned, the rest had bytes on the share but had not.

❌ **Don't "fix" the counter by crediting a file before its write returns.** Counting a file that a wedge, a cancel, or
a failed landing can still take away turns an honest bar into an optimistic one, and it would have claimed both of the
byte-incomplete phone backups the incident left behind as done. There is also no honest frontend-only fix: the
`write-progress` payload carries one `currentFile` and no in-flight set, so the gap cannot be reconstructed there. What
closes it is SURFACING the window — `TransferActivity::in_flight` on the same event, rendered by the stall notice's
in-flight line (`apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § "The stalled-transfer notice").

### The completion counts leaves, ❌ never the async driver's `files_done`

The async driver counts TOP-LEVEL sources, so one selected folder of 36 files ends its loop at `files_done = 1`. The
streaming volume ops (`volume/copy_serial.rs`, `volume/move_cross.rs`) hand the driver their `LeafProgressLedger` as
`DriverConfig::skip_ledger`, so a top-level source the driver skips mid-loop is credited there too (what the scan
counted for it, a folder's every file, sent in the ledger's order). What `WriteCompleteEvent::files_processed` (and the
cancel's) says is the record's (`../../endings.rs`): each leaf reports as the ledger settles it, and the driver a source
skipped WHOLE as one item (`Endings::source_left_out_whole`), the way `files_skipped` counts it. That matches the
concurrent driver (whose tally IS the ledger's) and the local engine (whose driver iterates leaves), and it's what the
done dialog's "N / total" and its "Copied N files" read. **Why**: #702 shipped "Copied 1 file", "1 / 36" beside a full
byte bar, and a skip's tick stepped a folder's "3 / 4" back to "2 / 4". The same-volume rename-merge passes `None`: its
driver counts ARE the operation's (one item per rename).
