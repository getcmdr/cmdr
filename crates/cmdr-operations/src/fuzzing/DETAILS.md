# Generated write sequences: details

The harness behind getcmdr/cmdr#881's first part: generated operation sequences on `InMemoryVolume` pairs, each side
playing a real backend, through the managed starts a click reaches, zip edits and moves out of a zip included, every
step judged by the step oracle. What it found first: `docs/notes/generated-sequences-yield-2026-12-04.md`. The second
part, the app dying in the middle of a step: `crash/DETAILS.md`.

## Scope

- **Covered**: the volume engine (`transfer/volume/`) on every route a backend's capabilities pick (§ "Routes"), the
  archive forks (copy and move into a zip, extract and move out, edits inside), volume deletes, an outside writer's
  touch, Change attributes and its undo through History (§ "Attribute steps"), and one interrupt per step at an exact
  volume call (§ "Interrupts").
- **Not covered, deliberately**: real backend code (SMB bytes, MTP over USB, WebDAV and S3 quirks), which stays on the
  Docker conformance suites and hardware tests (`docs/tooling/testing.md`); the local-disk engine (`transfer/copy/`,
  `transfer/move_op/`: a double has no `local_path`, so `copy_between_volumes`' both-local shortcut never fires), which
  has programs of its own, undo included (`local/DETAILS.md`); journal undo through `rollback::Reversal` of anything but
  an attributes change; trash, rename as an op, bulk rename, and fresh compress; compressed tar and 7z sources
  (`sequential_extract.rs`: the world builds zips only).

## Decisions

- **A cargo-fuzz target, ❌ not proptest as the hunter.** Coverage feedback finds an ordering nobody wrote (a
  rename-refusing personality, an Overwrite clash, and a rollback at the seventh call reach a landing arm random
  programs rarely hit), the lane already has seeds, a cached corpus, artifacts, and the reproduce loop, and the
  property-mutants rule has a `fuzz` kind and no proptest one. Structural shrinking, proptest's strength, is
  `shrink.rs`.
- **The managed starts, ❌ not the inner drivers.** They run routing, both zip forks, admission, the settle contract,
  and cancel and rollback through `cancel_write_operation`, which is where a sequence goes wrong between steps, and
  they're the only way to reach the zip routes.
- **The per-land replay judges by verdict, ❌ never by digest.** Nextest builds without `tokio_unstable`, so tokio's RNG
  is unseeded there; comparing digests would flake. Exact trace determinism is checked only in the seeded fuzz build (§
  "Determinism", and the CI job's determinism step).
- **Production keeps tokio's unbiased `select!`**: ❌ no `biased;` edits under `src/`. Only the fuzz build seeds tokio's
  RNG (`rng_seed` exists only under `--cfg tokio_unstable`).
- **A mutant is one edit of the REAL line, ❌ never a switch written into `src/`.** A record proves something only
  because the runner edits the line as it is and `mutant-records` fails the day its `find` stops occurring; a
  hand-written switch is a second copy of the bug that drifts, it would sit in the hunted build too, and an input-level
  one would be flipped by libFuzzer and reported as a finding. The runner makes the switches itself, from the records,
  in its own mirror (`scripts/check/checks/DETAILS.md` § "One build for many mutants").
- **Own CI job, one corpus**: the `fuzz` job was full, so this target fuzzes in `fuzz-write-sequences` (§ "The fuzz
  target and its jobs"); its mutant records run in `property-mutants` with the rest. The weekly five-hour hunt is the
  same job with a longer clock: one corpus cache, one `report` wiring, one budget.
- **Replay budget**: at most 64 seeds in eight shards (16 for the troubles), each well under nextest's 8 s cap with no
  override and ❌ no timing assert (it flakes on a loaded runner). A seed that pushes a shard past about 2.5 s gets a
  shorter program.
- **`-max_len` is `MAX_INPUT_LEN`** (56), so libFuzzer spends no mutation on bytes the decoder ignores; a Go test reads
  the Rust constant so the two can't drift.

## Agent programs

A program with the agent bit runs every copy and move as an agent's start: `StartAnswers` (a clash answers Skip, or
KeepBoth for a Rename policy, whatever the step's policy bits say) with `requires_rollbackable`, so nothing parks on a
person and each step's recorded policy reads as the answer (`Step::answers_for`). Zip steps, deletes, and attribute
steps stay a person's. The oracle judges it as any step. What it reaches: the answered resolvers, the held config, and
the skip list on the volume engine, and a folder meeting a folder on a same-volume move (a copy first gives the folder
its twin), which the move leaves whole (`Transfer::skips_folder_merges`, clause 10), on S3 too, whose folder renames
copy. A move across volumes still merges. What it can't: the staged cross-filesystem move whose rows are taken back, the
local engines'; their fault cells are `transfer/move_op/move_agent_tests.rs` and
`cmdr-operation-log/src/capture/retract_tests.rs`. Bit 7 of byte 5 was free: a pinned raw input that had it set was
re-spelled with it cleared.

## Programs that carry on past a failure

A program with the carry-on bit runs on an engine built with `carrying_on_past_failures()`, so a copy or a move lists an
item that fails for good and goes on. The oracle holds the list to its word (clauses 13 and 14). The interrupt that
feeds it is `RefuseSome` (§ "Interrupts"): one `Fail` alone fails one item. Every seed replays on such an engine as
well, once as it is (where nothing fails and one order is possible, the transcript is the very same) and four times
losing one in three of its calls. Every seed also meets a bad sector, a dying drive, a folder that won't open, and a
server lost at a rename, some of it on an engine that stops at its first failure, which then lists nothing. Zip edits
and moves into a zip stop at their first failure, whatever the bit says.

## Personalities

A side's 16 input bits, low to high:

- **0–2 backend**: Local, SMB, SFTP, WebDAV, S3, NFS, MTP, ADB (`Backend::ALL`'s order is the encoding).
- **3–4 window**: an index into `WINDOWS` (1, 2, 4, 10), read only on a row whose window is its concurrency setting
  (`RowWindow::Setting`: every remote row but MTP, which is fixed at one).
- **5 single-shot writes**: SMB only (a small file in one request; it stages all the same, and the wrapper's
  `write_and_land` renames it right after the write, both calls traced, as the server does in one frame).
- **6 outage**: `OutageVolume::forwarding` over the store, on a row that holds a session.
- **7 starts down**: with bit 6, the session starts dropped and the server reachable, so the first reconnect succeeds.
- **8 deletes fail**: `with_delete_failing`, any row (a share that refuses every delete).
- **9 renames fail**: `with_rename_failing(PermissionDenied)`, any row but S3 (its rename is a copy and a delete, which
  bit 8 already refuses).
- **10–15**: free, ignored.

`Personality::normalize` is total: a knob the row doesn't vary reads as off, and `encode` writes back only the bits
`normalize` read, so `normalize(encode(p)) == p` over every u16 (`personality_tests.rs`). There are 320 distinct
personalities; the stack cell builds every one.

### The table (`Backend::row`)

Each row copies its backend's `Volume` overrides, cited on the row (verified by reading each crate's
`src/volume/volume_impl.rs` and `cmdr-local/src/platform/local_posix.rs`, 2026-12-04):

- **Local**: local, atomic replace rename, unknown-length writes, continuable writes; no session.
- **SMB**: atomic replace rename, copy within, composed names, unknown-length and continuable writes, single-shot drawn.
- **SFTP**: copy within, composed names, unknown-length writes.
- **WebDAV**: copy within, cut-off writes land late, composed names, unknown-length writes.
- **S3**: whole publish, object-store renames (`with_object_store_renames`: a file renames in one call, a server copy
  then a delete; a folder's `rename_work` is copy-then-delete; every world file sits under S3's part floor), composed
  names, unknown-length writes.
- **NFS**: atomic replace rename, composed names, unknown-length writes.
- **MTP**: window one, sibling duplicates, no write in place (a second object goes beside the first); no session (no
  `connection_state`, no `attempt_reconnect`: its unplug is a `DeviceDisconnected` fault, so it never draws the outage
  double).
- **ADB**: copy within, sibling duplicates, unknown-length writes.

Every row but S3 and MTP takes a `CreateOrReplace` write in place (`Row::writes_in_place`), over whatever file is there.

Each row also says what `attribute_model_at` answers at every path (`Row::attributes`, set on the store through
`with_attribute_model_under("/", …)`): Local is macOS's (`cmdr-local/src/attributes.rs`: the mode, Locked, Hidden), SMB
the four DOS attributes, SFTP and NFS the mode, and WebDAV, S3, MTP, and ADB nothing (`NotSupportedHere`, the trait's
default). And whether the backend holds links (`Row::links`: Local, SFTP, NFS, ADB), which only an attribute step plants
(§ "Attribute steps").

Every side gets its own lane (`with_lane_key(name)`; the outage double owns the same one), and a session-holding row's
plain double reports `ConnectionState::Direct` as its backend always does. Under the outage double the session's state
shows instead (`../transfer/DETAILS.md`, the outage double).

A volume delete keeps as many files on their way as the window is wide on SMB, SFTP, and WebDAV (`overlaps_deletes`),
and one everywhere else, as the backends' `max_concurrent_deletes` say.

Decision: the windows vary on every row whose backend reads `max_concurrent_operations(BACKEND)` (SFTP, WebDAV, S3, NFS,
ADB too), not only SMB's slider. Why: each of those backends sizes its window from the same host setting.

Decision: "starts disconnected" is an outage-double state, never `with_connection_state(Disconnected)` on a plain
double. Why: a plain double still serves every call, so it would report a dropped session while answering like a live
one, which no backend does.

Decision: no capacity bit. Why: a full disk is the `StorageFull` interrupt at call `k`, one mechanism for one fault; a
persistent bit earns its place only where the fault is persistent in real life (a share that refuses every delete).

### The pair rules (`Pair::normalize`)

At most one Local side, and a same-volume pair is never Local: the app hands a pair whose both sides have a `local_path`
to the local engine, so the volume engine never sees either shape. A second Local side (or a same-volume Local one)
plays SMB with its knob bits kept, so every input still decodes. Side B's bits are ignored for a same-volume pair.

## The wrapper stack

`Personality::store(name)` builds the knobbed `InMemoryVolume` (seed it before stacking); `Personality::stack` wraps it
in `OutageVolume::forwarding` when the session is an outage, then in `ScriptedVolume`. The stack cell asserts, per
personality, that the stack's `Answers` (`../transfer/capability_answers_test_support.rs`) equal the store's (the
wrappers add nothing; with a down session, the two gated calls refuse) and that the store's answers are the row's, plus
the connection state, the lane, and both fault knobs through the whole stack.

## The call trace

`ScriptedVolume`'s full forward (`forward_volume_methods!` with `traced by trace`) records every async call in the
`CallTrace` both sides share: side, method, the `&AppPath` / `&[AppPathBuf]` arguments, and the calling thread. A call's
index is its global count. A derived method (`open_read_stream_for_copy`, `delete_files`) is recorded once, as the
engine called it, and reaches the inner volume whole. Sync capability getters carry no I/O and aren't recorded. The
server-copy pair swaps a `source` that is the wrapper for its inner volume at each layer, so a same-volume server copy
still runs on the store.

## The input (`program.rs`)

`Program::decode` is total (every field reads modulo its range; a short header reads as zeros; a partial trailing step
and everything past `MAX_INPUT_LEN`, 56, are ignored), and `Program::encode` is its inverse (`program_tests.rs`).
Header:

- **Byte 0** low two bits: the `Layout` (Flat, Nested, Deep, Mirrored; append-only). Bit 2: carry on past a failure (§
  "Programs that carry on past a failure"); pinned raw inputs that had it set were re-spelled with it cleared.
- **Bytes 1–4**: side A's and side B's personality bits (§ "Personalities").
- **Byte 5**: bit 0 same-volume pair, bits 1–2 the zip side (none, A, B; B reads as A in a same-volume pair), bits 3–5
  files per side minus one, bit 6 barriers at the end (else after every note), bit 7 agent (§ "Agent programs").
- **Bytes 6–7**: the tree seed.

Each step is six bytes:

- **b0**: bits 0–3 the `StepKind` (eleven, modulo; the order only appends: a nibble of 9–15 read modulo nine before the
  attribute kinds came, so the two pinned raw inputs holding one were re-spelled at the kind they meant), bit 4 side B
  (always A in a same-volume pair), bits 5–6 the preview axis, bit 7 apply-to-all for a Stop answer.
- **b1**: the sources mask (a touch reads it as a file index).
- **b2**: bits 0–3 the destination folder index, bits 4–6 the policy (Stop, Skip, Overwrite, Rename, OverwriteSmaller,
  OverwriteOlder).
- **b3**: bits 0–2 the Stop answer (the five non-Stop policies), bits 3–4 the zip edit (delete, rename, mkdir).
- **b4**: bits 0–3 the interrupt kind (none, fail, cancel, cancel with rollback, pause then resume, pause then cancel,
  session blip, session gone, late landing, name taken, refuse some, bad sector, dying drive, closed folder, lost
  landing; a value past the list folds onto the first nine), bits 4–5 the fault for a fail (I/O, permission, full,
  disconnected), bit 4 whether the server did a lost landing.
- **b5**: the interrupt's call index `k` (zero when the kind is none), leaning toward a step's first calls
  (`program.rs::decode_k`): bytes 0–191 fold onto `k` 0–47 (a byte below 48 reads as itself, so every listed seed kept
  its bytes), and 192–255 reach 48–237 in steps of three. Why: a step makes 20–60 calls, and with `k` uniform over a
  byte under 2% of drawn interrupts fired; three bytes in four now land where most calls are.

The layout is fixed for every step kind and interrupt, so a harness part fills in behavior without re-framing a seed. A
Change attributes step reads its change off the same fields (§ "Attribute steps"); an undo reads b1 as which of the
program's changes it undoes, modulo how many ran. For a zip step, b0's side bit names the end outside the archive (a
transfer's source into it, its destination out of it), b1 picks among the archive's entries for a step out of it or an
edit, and b2's folder index picks among the archive's folders (root first) for a step into it or a new folder.

## The world (`world.rs`)

- **Ids**: `test_side_a`, `test_side_b`; ❌ never `"root"`, which the delete start sends to `std::fs` on the real disk.
  `no_side_is_the_local_disk` pins that neither is the engine's local disk. A same-volume pair registers side A alone,
  and side B reads as A.
- **Trees**: every side gets an empty `/inbox`, then draws `files` names from one 12-name pool (a case variant, an
  NFC/NFD pair, `x (1).txt` for Rename to collide with, and `a` as a file on one side and a folder on another), limited
  to depth one (Flat), two (Nested), or three (Deep, Mirrored). Mirrored gives side B side A's picks. A pick whose path
  the tree already holds as the other kind is left out, the same way every run.
- **Bytes**: a `<side><pool index>|` prefix and a filler, so no two files share bytes; sizes are small (16–63 bytes), a
  chunk plus one (crosses the double's 64 KiB stream chunk), or three chunks. A touch writes `t<n>|` bytes. No empty
  files: the oracle tracks a file by its bytes, and two empty files are indistinguishable.
- **Dates**: fixed instants from 2020-09-13 over three years, a touch's after all of them, and every store's clock
  frozen at 2100-01-01 (`personality::FROZEN_CLOCK`), so whatever the engine writes is newer than the world, as on the
  real clock.
- **The archive**: with a zip side drawn, that side also holds `/box.zip` (`world::ZIP`), written by the `zip` crate:
  two to five pool names (salted apart from both trees, so they clash with them), each under explicit folder entries,
  every byte its own (`z<pool index>|`), every date fixed through `cmdr_archive::mutator::with_entry_mtime` (folder
  entries too: the `zip` crate's default is the wall clock). A same-volume pair's archive is on side A.
- **Seeding** goes to `SideStack::store` (`import_folder`, `import_file`), under every wrapper, so it isn't traced; a
  touch is `replace_file_from_outside`, another client's write, which no fault knob refuses.

## Attribute steps (`attribute_steps.rs`, `attribute_run.rs`)

- **The change** (`attribute_steps::change_of`): b2's folder index picks one of 16 mode changes (a revoke and a grant of
  the owner's access, which flip the access order; `a+rX` and `a+X` for smart execute; `ug+s`, `+t`; `a=r`,
  `u=rwx,go=`), the policy one of six flags changes (Locked and Hidden set and cleared), the Stop answer one of five DOS
  changes (`+R`, `-R`, `+HS`, `-AH`), the zip edit plus the preview whether it reaches inside (none, both, files,
  folders), and apply-to-all flips smart execute. A seed names a change by table indexes (`attribute_steps::Pick`). The
  sources are the step's side's picks, like a delete's.
- **The journal**: a program with a change opens an operation log of its own (`TestOperationLog::opened`, the engine
  journaling into it); any other program runs unjournaled, so its calls stay what its seed pins. After the change
  settles, its rows are read back (flushed first) into the act, and kept for an undo.
- **The undo** goes through `undo_operations`, History's path. A reversal reports a tally and emits no terminal event or
  settle, so its step's outcome is `Undone` and the oracle reads the tally (`UndoAct::skipped`). An undo of an undo
  isn't drawn (a reversal is never rolled back); a second undo of one change is, and its rows' items read the change's
  before, so they're credited and left.
- **Links**: before a change on a side whose row holds links, two are planted on the store (untraced): `/link to a file`
  to the side's first file, and `<first folder>/link to a folder` back at that folder, which a walk that followed it
  would never leave. The before snapshot is taken again, and once the step is judged the links go and it's taken again,
  so no other step meets them (a transfer of a link is another harness's question).
- **What the oracle gets**: the act carries the change, `inside`, the volume's model, the links, the rows, and every
  `write_attributes` the step made on its side, in order (`attribute_run::fill_in`, off the trace). The clauses:
  `../transfer/volume/DETAILS.md` § "The attributes clauses".
- **An interrupt** reaches a change like any step: a fault at `write_attributes` answers the volume's refusal with the
  item untouched (`FaultProbe` over `AttributeWriteError`), a transport fault fails the op, a cancel keeps what changed.

## Interrupts (`interrupt.rs`)

- **Where it fires**: the trace's `Script`, armed for one step at a time, is asked on every traced call (`CallTrace`
  records the call, then asks its `CallHook`, a trait so `scripted_volume.rs` knows nothing of interrupts and the
  modules stay acyclic). A call's place in its step is its count since the step was armed, across both sides, so calls
  the start itself makes count. The interrupt fires once, at the first call at or past `k` where it can:
  - **fail** (`IoError`, `PermissionDenied`, `StorageFull`, `DeviceDisconnected`): a call whose answer is a `Result`
    carrying a `VolumeError` (`FaultProbe` tells the hook); the wrapper answers the error and never calls the inner
    volume. A count (`unknown_length_files`), a `bool`, or a `Presence` lets it pass to the next call.
  - **cancel, cancel with rollback, pause then resume, pause then cancel**: once the engine has registered the step's
    operation (`Operations::live_operation_ids`, a `fuzzing` seam over the registry): the start's own calls may come
    first, and the call never waits for the start to return (a call made inside the start would deadlock on it). The
    pause's other half is a task on the runtime: `PAUSE_HOLD` (1 s, virtual) later it resumes, or cancels keeping what
    landed; `disarm` stops it if the step settled first. Rollback always names the id (`cancel_all_write_operations` has
    no rollback flag). A pause also releases once a blocking thread parks on the operation's gate
    (`PauseGate::sync_parks`, a `testing` seam): a zip edit's apply parks on the blocking pool, which holds the paused
    clock still, so a timer-only release never came.
  - **session blip, session gone**: a call on a side under the outage double (`OutageVolume::forwarding`); a side with
    no session lets it pass. Blip: `go_away` then `become_reachable`, so the call meets a dropped session and the first
    reconnect succeeds. Gone: `go_away` alone; the default `OutagePolicy` budget runs out in virtual time, and after the
    step settles the run calls `become_reachable`, so the next step's wait reconnects. The outage double's own counters
    (`drop_at_*`) are never armed.
  - **late landing**: a `write_from_stream` on a volume whose cut-off uploads land late (WebDAV) fails as cut off; at
    the engine's next call on that write's target, once that call returns, the partial (`late<step>|…`, unique bytes)
    appears there if nothing is, the way a server that reads the dropped request late stores it. `Fired::planted` says
    whether it did.
  - **refuse some**: the first call at or past `k` that carries an item over (`interrupt.rs::CARRIES`: an open, a write,
    a rename, a folder, a listing), and every third such call after it, answers `PermissionDenied`. ❌ No delete,
    barrier, or look: those failing is another story, which `Fail` tells.
  - **bad sector, dying drive**: the first call at or past `k` that opens a file to read it (`interrupt.rs::READS`)
    answers a drive's own I/O failure. After it, a bad sector is that file's in every later try, and a dying drive every
    file's on that side. Only a local disk's are a file's own (`carry_on.rs`); on any other side the engine stops.
  - **closed folder**: at a scan of the step's side, or a listing there, a folder in it answers every listing with a
    missing right until the step is over. `Fired::planted` names it.
  - **lost landing**: at a rename on a side under the outage double, the session goes for good, before the server did
    the rename or after. The rename may be a landing's, an aside's, or a move's own.
  - **name taken**: at an `exists` that finds nothing at a name no scratch file wears, somebody else's file
    (`taken<step>|…`, unique bytes) appears there once the call returned. The judge's before snapshot gets it too, so
    the step owes it what it owes every file it found. Only in a move within one volume, which renames onto the name,
    and not on S3, where a file and a folder can share one; in any other step it never fires.
- **What it records**: `InterruptFate::Fired(Fired { at, side, method, paths, planted })`, or `NeverFired` when `k` is
  past the step's last call where the kind can fire (the oracle then judges an uninterrupted step), or `NoneDrawn`.
- **What the oracle learns**: a session gone exempts its side's scratch for that step, and a delete the interrupt fired
  on (a fault answered it, or it met the dropped session) exempts what sits at its path (`Leniency`,
  `../transfer/volume/DETAILS.md` § "The step oracle"): the volume turned that delete down. So does an `entry_kind` or
  `list_directory` it fired on at an aside (`.cmdr-temp-`), the tree sweep's probes before its first delete. A dropped
  session meets every call up to the first reconnect, so a `presence` or `entry_kind` of a name in that stretch exempts
  the aside made from it (`Fired::names_out_of_reach`).
- **Decision**: no cancel-at-progress kind. **Why**: progress fires between volume calls, so a cancel at call `k`
  already reaches every point a progress cancel would, at finer grain, through the one counter.
- **Decision**: the firing lives in the forward macro's `traced by` shape (the hook answers a `Firing`), ❌ not in
  hand-written `ScriptedVolume` methods. **Why**: the full forward is what keeps every answer the inner volume's, and a
  hand-written method per fallible call would be ~90 bodies to keep in step with the trait.

## The run (`run.rs`)

- **The ledger is kept on a tape** (`crash/DETAILS.md` § "The ledger at a crash"), so records that must be on disk are.
- **One `current_thread` runtime per program**, `start_paused(true)`, its blocking pool's threads recorded at start; the
  engine is `TestOperations` on that runtime's handle with `barrier_interval` from the program.
- **Steps go through the managed starts** (`start_volume_copy`, `start_volume_move`, `delete_files_start`) with
  `progress_interval_ms: 0`. Operands resolve against the stores as the previous step left them: sources from the side's
  entries at depth one and two (no scratch names), sorted; up to three, and only those in the FIRST pick's folder, since
  one pane's selection always shares a parent. The destination indexes the other side's folders, root first.
- **The preview axis**: a hit seeds the engine's previews (`test_preview_<step>`) from what the source store holds at
  the start, as a scan just before it would have read it: `HitWithPerPath` through `insert_scan_result` (a `fuzzing`
  widening) with a `CopyScanResult` per source, `HitWithoutPerPath` through the incoherent seeder the safety grid uses.
  A miss seeds nothing and the start scans for itself.
- **The sink** (`StepSink`, `sink.rs`) answers every prompt inline: a Stop clash with the step's answer, sources gone
  with "carry on", Locked items with "move anyway". It holds the engine weakly: an op's state (and a retained failure)
  holds its sink. It records each terminal event with how many settles came before it: the oracle reads the terminal
  event that came BEFORE the settle, and an operation that settled with none reads as `Outcome::Silent` (clause 9's
  no-outcome arm, in `step.rs`).
- **Settling**: each started op waits (under a one-hour virtual timeout, which fires at once on a wedge) for
  `write-settled`, then for `leftover_cleanups_settled`. Clause 9's waiting arms assert here, by message
  (`transfer::volume::messages::NEVER_SETTLED`, `SETTLED_TWICE`, the second also for a second terminal event; rechecked
  for every step after the program). A start that refuses records `Refused` and waits for nothing.
- **At the end** the turnstile opens for good (`Turnstile::over`) before the runtime drops: a reader of a zip whose copy
  was refused can still be asking for its parent's bytes on the blocking pool, and the drop waits for the pool.
- **`Ran`**: the call trace, the calls off the runtime (neither its thread nor its blocking pool), a `StepRecord` per
  step (resolved operands, outcome, interrupt fate, what wasn't built), and the transcript and its digest.
- **The transcript**: one line per call (side, method, paths), per recorded event (progress, terminal, prompts, settle;
  keys that read the real clock dropped: `…At`, `…Ms`, rates, ETAs, durations, the bottleneck), and per held entry of
  both final trees (sorted after canonicalizing), every uuid replaced by its first-seen ordinal.

## Zip steps (`zip_steps.rs`)

- **Where the archive is**: the world's zip side, while the before snapshot holds `/box.zip` there reading whole. A step
  that moved, removed, or replaced it leaves every later zip step with nothing to do.
- **Routing**: before each zip step, a fresh `ArchiveVolume::new_at` over the side's stack (so its reads of the parent
  are traced and an interrupt can land in them), on the run's `VolumeHost`, replaces the route at `/box.zip`
  (`FakeVolumes::route`). Its `resolve` routes the archive's own path, so a destination at `/box.zip` is the archive's
  root folder, as in the app.
- **Into the archive** (`CopyIntoZip` / `MoveIntoZip`): sources from the step's side (never the archive itself), a
  destination among the archive's folders, through `start_volume_copy` / `start_volume_move`, which route to
  `route_archive_copy_into_with_provenance`. **Out of it** (`CopyOutOfZip` / `MoveOutOfZip`): up to three of the
  archive's entries at depth one and two, in one folder, onto a folder of the step's side; the move routes to
  `route_archive_move_out`. **Edits**: a delete through `route_archive_delete`, a rename (to a free `name (renamed)`) or
  a new folder (a free `new folder`) through `archive_edit_start`, so neither meets the duplicate pre-check the instant
  routes run (the names are free anyway). Every start takes `progress_interval_ms: 0`.
- **What the oracle sees**: the snapshot expands every archive into `<archive>!/<inner>` entries
  (`../transfer/volume/DETAILS.md` § "The step oracle"), a transfer names the archive it rewrites
  (`Transfer::rewrites`), and an edit is a `StepAct::ZipEdit`.

## The oracle (`judge.rs`)

- **Every step is judged** after its settle and cleanups: a `Snapshot` of both stores before and after it, the step's
  `StepAct` (its resolved operands), and its first terminal event, through `assert_step_was_safe`
  (`../transfer/volume/DETAILS.md` § "The step oracle"). A step that resolved nothing to act on isn't judged; a refused
  start is, with no outcome. After the last step, `ProgramWatch` checks the whole program against the starting world.
- **Leniency** is read off the personalities (a side whose deletes fail keeps scratch it can't remove), plus, per step,
  off its interrupt (a session gone, a delete it turned down, a name asked about while the session was away).
- **`world.rs` asserts every file's bytes are unique** when it builds the trees: the oracle tracks a file by its bytes.
- **`Tamper`** breaks the world by hand between one step's settle and its after-snapshot (`run_program_tampered`), so
  `judge_tests.rs` proves each clause fires on a real run: the characterization programs (a Tier A merge into a folder
  with a dest-only file, an Overwrite through the aside, a Rename clash, a cross-volume move into an empty folder, a
  delete with a bystander) run clean, then trip exactly their clause once broken. The safety grid's Tier B cancel is
  `interrupt_tests.rs`' rollback cell: a cancel with rollback after the first landing takes it back, and a new file
  planted after it trips clause 7.

## Determinism

What each threat came to, read and run on the pinned tokio 1.54.1, 2026-12-04. "Bit" means two runs of one input made
different calls or ended differently until the named fix.

- **The paused clock and blocking work**: a `spawn_blocking` task holds auto-advance off; a plain `std::thread` doesn't
  (`run_tests.rs`, both cells). Every run records each call's thread, and the per-land cells fail any call off the
  runtime: none so far.
- **Scratch-name uuids** (bit): two leftover temps of one name list in uuid order, so a move or delete walking them took
  them in a different order each run. Fix: every scratch-name mint goes through `cmdr_fs::staging::scratch_uuid()`, and
  `run_program` calls `restart_scratch_uuids_in_order()`: a counter in decimal digits, so mint order is listing order
  under both byte order and the panes' natural sort (hex sorted `…69` after `…6a` there), restarted per program, so
  every run of an input mints the same names. Restarting bit too: a copy into an archive packs a pulled folder in the
  local disk's listing order, APFS's name-hash order, so a leftover temp whose name counted on from the last program
  packed in another place. `run_program` holds a process-wide lock while it runs, since the count is process-wide.
- **Map order in I/O loops**: three bit and are fixed. `preflight.rs::unsize_unknown_lengths` asked
  `unknown_length_files` in `source_hints` map order (now path order); the double's `list_directory` broke a tie between
  names equal but for case by map order (now by bytes); `move_same.rs`' orphaned displaced destinations went home in map
  order (now a `BTreeMap`, reachable only once a move stops between its resolver and its rename). The double's
  `record_subtree` also walks in path order now (the same map shape, fixed alongside). Read and safe (lookups only):
  `source_ledger.rs` `files` / `walked_dirs` (the sweep's doomed list is a `Vec` in walk order), `held_sweeps.rs`
  `skipped`, `source_hints` and `PreSkips` in the copy and move drivers, `merge.rs`' `seen`, `already_gone.rs`'
  `probed`. Not reached yet: `sequential_extract.rs`' `writes` (compressed tar sources; the zip world builds zips only).
- **Real-clock cadences**: the held-source sweep runs on the barrier interval, which the program draws (`ZERO` or
  `Duration::MAX`) through `OperationsBuilder::barrier_interval`; every progress throttle sits at interval zero in both
  configs. The double's own dates read the wall clock (bit: a folder's date differed by a second between two runs), so
  every store is `with_frozen_clock`. The engine's wall-clock reads: the status cache and the journal (no decision), the
  stale-temp reap's age gate (saturating against a frozen future date: never reaps a fresh temp, as on the real clock),
  and the remote zip reap (zip steps). The outage give-up memory (`Outage::gave_up_at`) is the real clock, which in a
  short run always reads "just now": deterministic within an input, never virtual time.
- **Zip edits on the blocking pool** (bit): the apply runs in `spawn_blocking`, and a remote-backed archive reads its
  parent there too (`cmdr-archive`'s `volume_remote_source.rs` `block_on`s the parent's reads from a pool thread), side
  by side with the runtime. Two fixes. The trace admits a pool thread's call only while the runtime's one thread is
  parked, and holds that thread parked until the call is recorded (`scripted_volume.rs::Turnstile`, on the runtime's
  `on_thread_park` / `on_thread_unpark`): the runtime parks only once every task it could run has run, the same point on
  every run. And a pause releases on the gate's park as well as on its timer (§ "Interrupts"). Two pool threads waiting
  at one park are admitted in the order they arrive, which three-wide extracts were suspected to reorder: measured, they
  don't (seeded build, 2026-12-04: 528 three-wide copies and moves out of a remote archive, 160 of them under an
  interrupt at calls 0–39, run seven and four times each, eight processes side by side; plus 650 zip-heavy random
  programs with most steps extracting three items, run twice each; every digest equal), so the determinism cell runs
  them too.
- **Wall-clock dates from the archive engine** (bit, fixed): the mutator dates the folder entries it adds by
  `cmdr_fs::rt::wall_now()`, and a rewritten archive and the folders extracted from it took those dates, so a nested
  archive's bytes (and its deflated size, by a byte) differed run to run. `run_program` freezes that clock at the
  stores' frozen instant for the program (`cmdr_fs::rt::freeze_wall_clock`, thawed on the way out, a caught panic's
  included). Measured: over 200 zip-heavy programs no held date reads the wall clock with it (97 did without). So the
  transcript hashes every file's raw bytes, an archive's too, and prints every date as it is.
- **`select!` and threads, rechecked for zip steps**: none of the six sites is reachable; a zip edit's preview wait
  (`scan_bridge.rs`) only meets a seeded, finished preview, and the only `std::thread` in `archive_edit/` is fresh
  compression's (`fresh_zip.rs`), which no step starts. `sequential_extract.rs`' `writes` map serves compressed tar
  sources only, which the zip world never builds.
- **Interrupts**: one firing per step, at a count, from one lock; the pause's task runs on the runtime's virtual clock
  and is stopped at disarm, so nothing it does leaks into the next step. `interrupt_tests.rs` runs every kind twice and
  compares the firing call and the whole call sequence.
- **Unbiased `select!`**: no site is reachable from the doubles so far. `scan_bridge.rs` waits only on a claimed live
  preview (the harness seeds none), `scan_walk.rs::unless_stopped` races only a source that `abandons_reads_on_stop`
  (restic), `deadline/mod.rs` only a stall-limited blocking run (no caller in this crate or the double), `liveness.rs`
  is a backend's watcher, and `activity.rs::wait_until_volume_free` is SMB's foreground yield. Recheck when zip steps
  land. The fuzz build still seeds tokio (`rng_seed` under `cfg(tokio_unstable)`), and a `fuzzing` build without that
  cfg refuses to compile (`compile_error!` in `fuzz/fuzz_targets/write_sequences.rs`, ❌ never in this crate: cargo-fuzz
  sets `cfg(fuzzing)` for every target, and every target links this crate with `fuzzing` on, so a guard here breaks the
  whole lane). Both cfgs are declared in the workspace's `unexpected_cfgs` list, since this crate's lints are the
  workspace's.
- **State that outlives an input**: the shared fallback runtime (`fallback_runtime_built()`, asserted false in every
  per-land cell, never built so far); `cmdr_fs::staging`'s in-flight registry (keyed by name, owners weak, names never
  repeat under the counter); the counter itself; `InMemoryVolume`'s `NEXT_NODE` (identity only); the pane-order collator
  (init-once). The determinism cell runs every input in one process, the fuzz lane's situation.
- **The journal** (attribute programs only): its writer is a thread, but nothing the engine decides waits on it, and the
  harness flushes it with a blocking call on the runtime's own thread (no clock moves meanwhile). Measured: the cell
  below, with the attribute seeds, gives equal digests (2026-12-17).
- **Results**:
  `RUSTFLAGS='--cfg tokio_unstable' CARGO_TARGET_DIR=target/tokio-unstable cargo test -p cmdr-operations --features fuzzing --lib determinism`
  passes (every seed and 24 random programs, four runs each, equal digests, no program left out; about 13 s with the
  attribute seeds, past nextest's 8 s cap, so `cargo test`); by hand, the same cell over 3,000 random programs at two
  generator seeds (`cargo test`, past nextest's 8 s cap) gave equal digests on every run (2026-12-04). The per-land
  cells (the replay shards, the random-program cell) judge by verdict only.

## Seeds and the replay (`seeds.rs`)

- **Listed as code, committed as bytes**: each `Seed` in `seeds.rs` (an attribute program's body in
  `seeds_attributes.rs`, some moves' in `seeds_moves.rs`) is a program, a name, and the `Route`s it must reach.
  `fuzz/seeds/write_sequences/<name, kebab-cased>` holds its `encode`, and
  `seeds_tests.rs::every_seed_file_is_its_listed_program` fails on a file that isn't (or a stray one). After a format
  change or a new seed: `CMDR_SEQ_WRITE_SEEDS=1 cargo nextest run -p cmdr-operations every_seed_file` rewrites the
  folder. At most 64 seeds.
- **A seed's `k` is a call count, so it moves when the engine's calls do**: a change to how many calls a step makes
  before its target (a remote archive's byte source asking for a held handle and reading in windows did, a copy asking
  an archive which picks are links, and an extract asking where the destination and the archive really are) leaves the
  interrupt on another call, and the seed and its `judge_tests.rs` twin fail. Re-pin `k` onto the SAME call (method,
  paths, and its occurrence in the step), found by tracing the program before and after the change, ❌ never by
  searching for a `k` that passes.
- **The per-land replay** is eight `#[test]` shards (`replay_shard_0`…`7`, seed index modulo 8), each replaying its
  seeds from the committed bytes twice, then again in reverse, then on an engine that carries on past a failure. Eight
  more (`refuse_shard_0`…`7`) run each seed on such an engine with refusals from four calls on (`replay_refusing_some`).
  Each run passes the oracle, makes no call off the runtime, leaves the fallback runtime unbuilt, refuses no start (but
  the one step a seed names in `refused_at`, a fixed finding the engine now turns down whole, which must refuse), acts
  in every other step, fires every drawn interrupt, and reaches every route its seed names.
  `every_interrupt_stops_where_its_seeds_name_says` pins the call each interrupt stops at: an engine that asks one more
  question moves every count behind it. Verdicts only, no digests (tokio's RNG is unseeded here). Shard times
  (2026-12-04, dev profile, Apple-silicon laptop, 43 seeds, `cargo nextest run -p cmdr-operations replay_shard`):
  0.60–1.10 s each, under the 2.5 s budget per shard.
- **What the seeds cover**: one program per backend row reaching its route (a Local source onto SMB; an Overwrite onto
  SMB and NFS in one step, onto SFTP through the aside, onto S3 in place; a same-volume copy on SMB, SFTP, and ADB on
  the server; a WebDAV destination; S3 moving a folder by copy and a file by one rename; an MTP phone through the serial
  driver; SMB to SFTP at the widest window through the concurrent driver; one program mixing a touch, a copy, a delete,
  and a move); one per interrupt kind (`interrupted_copy`: an MTP phone's three files into SMB's or WebDAV's inbox, the
  interrupt at the call that lands the first file); one per zip step kind over an SMB share holding the archive beside
  an SFTP server (`zip_program`), two more with the archive in an S3 bucket; and one per phase of a remote edit
  (`zip_edit_phase`), whose firing calls `zip_steps_tests.rs` pins; and nine attribute programs (§ "Attribute steps"):
  an owner's access revoked (contents first, the undo opens the folder first) and granted (the folder first), a file
  locked beside a selected link, an SMB share's read-only never on a folder, a folders-only change, a change cancelled
  midway, a write the volume refuses, an undo that leaves what a later change moved on, and a WebDAV change refused at
  its start; and two moves between servers whose originals go side by side (`move_off_a_wide_share`): a look that fails
  beside one that doesn't, and a connection lost at the first delete of two, then the way back cancelled at the third
  delete of four. 12 fixed findings are seeds too, the same bytes `judge_tests.rs` pins (#1695's move into a zip whose
  source stays, #1696's refused swap after a blip, a copy of the zip moved into it, which the oracle read as lost until
  the snapshot expanded an archive held inside another, and #1697's move out of an S3 zip whose session went as the new
  zip landed, which now goes straight over the old one and leaves it whole, and a move into a zip whose swap the share
  cut off, whose dest-only entries clause 2 now finds at that named aside, and a cross-type Overwrite whose folder aside
  the share couldn't classify, which the tree sweep read as gone and retired its record, #881, and a move out of a zip
  whose swap the share cut off, whose skipped entries clause 5 now finds at that named aside, #881, and an entry named
  like its archive moved out beside it, which replaced the archive and is now refused at the start, #881,
  `../archive_edit/DETAILS.md` § "Onto its own archive", and a file an earlier cancel rescued to ` (recovered)`, moved
  under that name, which clause 1 read as a fresh rescue, and an Overwrite of a folder from an SMB zip whose session
  blipped, whose files at the folder's named aside clauses 1 and 8 read as unreported until a reported path covered
  what's under it, and an agent's move of a folder onto its own copy, which clause 4 judged as a person's merge until
  clause 10 held the folder it skips, and a move into a zip whose disk didn't answer for an original right before it
  would go, whose "unproven" clause 4 didn't count, shrunk here, since a later step of the pinned input draws an
  interrupt that never fires).

## Routes (`routes.rs`)

`Route` lists every route the engine picks for a pair plus the archive forks; `the_seeds_name_every_route` holds the
seeds to all of them. What picks each:

- **Drivers**: `copy_volumes_with_progress` takes the concurrent driver when there are three or more sources and
  `transfer_concurrency(source, dest)` is past one (both sides local: the smaller `max_concurrent_ops()`; one remote:
  its cap), else the serial one. A folder onto a folder merges.
- **Per file**: a server copy when `may_copy_on_server_from` says yes (the same instance and `supports_copy_within`),
  else a stream, staged to a scratch name unless the destination publishes whole (in place).
- **Landing an Overwrite**: one forced rename when `supports_atomic_replace_rename`, else a swap through an aside. A
  same-volume move of a file onto a file asks the same, plus proof of two nodes (`with_named_nodes`).
- **Moves**: one `Arc` on both sides renames within the volume, or copies then deletes when a source's `rename_work`
  says `CopyThenDelete`; across volumes, a copy whose ledger the source sweep deletes, a folder's files side by side on
  a server that takes several requests (`Route::SideBySideSweep`: two looks in a row before the first one's delete).
  `ScriptedVolume` answers such a server's stat one turn of the runtime later, or the requests of a group would each run
  to their end in turn and an interrupt could never land among them.
- **Archive forks**: a destination routed as an archive takes `route_archive_copy_into_with_provenance`, a move out of
  one `route_archive_move_out`, a source inside one an extract.
- ❗ **A pair the volume engine never sees in production is no route to test**: the app hands a pair whose both sides
  have a `local_path` to the local engine, so Local reaches the volume engine only opposite a remote side (§ "The pair
  rules").

Each is told from the step's slice of the call trace (`StepRecord::calls`) and what both sides held before it
(`StepRecord::held_before`): a staged write is a `write_from_stream` to a scratch name, an in-place one to a user name;
a one-step replace lands a temp on a file that was there with no aside renamed off it; a swap renames the original aside
first; a sweep or a copy-then-delete removes at or under a source. Two are read off the step instead, since the trace
can't show them: the serial and the concurrent driver. On one paused thread the concurrent driver's tasks each run to
their end in turn, so its calls look serial; the step records the engine's own `transfer_concurrency` answer and the
route applies `copy.rs`' `use_concurrent_path` rule to it. A failure's rescue to a ` (recovered)` name isn't a route
here: it takes two refusals in one landing (the rename onto the name and the original's way back), and a step draws one
interrupt.

A detector reads calls made, not calls that succeeded: a swap whose rename was refused still took the route.

`CMDR_SEQ_WITNESS_DIR=<dir>` replays every input in a folder (a grown corpus) and prints each route none reached, plus
every input that fails with its message's first line (`seeds_tests.rs::print_the_routes_a_corpus_never_reached`). Run it
with `cargo test -p cmdr-operations --features testing,fuzzing --lib print_the_routes -- --nocapture`: a corpus takes
longer than nextest's 8 s cap.

## The fuzz entry and the digest mode (`mod.rs`)

`cmdr_operations::fuzzing::write_sequences(data)` is the fuzz target's one call: decode, run, judge (a finding panics).
With `CMDR_SEQ_DIGEST_OUT=<dir>` it also writes `<dir>/<hex of the input's hash>` holding the run's digest, so the
lane's determinism step can run the seeds twice and diff the two folders (`mod_tests.rs` proves it writes one file per
input). The hash is `DefaultHasher::new()`'s, keyed alike in every process of one toolchain.

❗ libfuzzer-sys installs a panic hook that aborts on ANY panic, a spawned task's included (verified in libfuzzer-sys
0.4.13's `initialize`, 2026-12-04), so in the fuzz lane an engine panic is the finding at its own site and no clause
runs after it. Under nextest and the shrinker, tokio catches a spawned task's panic and the op settles with no terminal
event, which clause 9's no-outcome arm reports.

## The fuzz target and its jobs

- **The target** is `fuzz/fuzz_targets/write_sequences.rs`, one call to `write_sequences`, built with
  `--cfg tokio_unstable` into its own target dir (`fuzz/DETAILS.md` § "Running and reproducing").
- **Its mutant records** (`fuzz/fuzz_targets/write_sequences.mutants.json`): at least one per message of the step oracle
  the target can reach, and one crash (the other crash messages': `crash/cells.mutants.json`), each a one-line engine
  bug the message is there to catch, caught on a committed seed where that clause is the FIRST to fire (the clauses
  assert in a fixed order, `step.rs`, and the lane prints only the first panic). Two clauses are narrow enough that only
  an indirect bug reaches them first: "user bytes lost" (clauses 2–7 claim every byte a transfer touches) is caught
  through a zip edit's stale-temp reap taking the archive's neighbors, and "dest-only file changed" through the copy's
  stale-temp reap taking a file in the destination folder. A blanket Overwrite of a folder onto a folder never reaches
  `apply_volume_conflict_resolution` (dir-vs-dir merges before the policy is read), so its displaced-aside arm can't
  stand for clause 2. Three records need inputs no other seed reaches, listed in `seeds.rs` beside the rest.
- **Trying a mutant**: apply it, then run the witness-dir cell over `fuzz/seeds/write_sequences/` (§ "Routes"): it
  prints every failing seed with its message's first line, so the seed where the record's clause fires first reads off
  it in about 20 s, against a 2-minute ASan rebuild per try in the fuzz build.
- **CI** (`.github/workflows/slow-checks.yml`, `docs/tooling/ci.md` § Slow checks cadence): `fuzz-write-sequences` runs
  the seeds twice under `CMDR_SEQ_DIGEST_OUT` and diffs the two folders, then fuzzes for 30 minutes (five hours on a
  scheduled Sunday) and uploads the corpus and libFuzzer's log as `fuzz-seq-corpus`; `property-mutants` runs the
  records. The `fuzz` job doesn't build or run this target.

## Shrinking (`shrink.rs`)

`shrink(program, fails)` works on the decoded program: it drops steps (last first), lowers each interrupt's `k` through
every value the byte format carries (`program::every_k`, smallest first), clears interrupts, source picks, and
personality bits one at a time (renormalized through `Pair::normalize`), and reduces the world (no zip, Flat layout,
fewer files, seed zero), keeping the first change that still fails, until a pass keeps none. A failure matches by
`failure_key`: the oracle clause its message starts with (`messages::ALL`), else the whole message, since a clause's
paths and bytes change as the tree shrinks. `shrink_tests.rs` pins a synthetic failure shrinking from six steps to its
one step at its lowest `k`.

To shrink a fuzz artifact:
`CMDR_SEQ_SHRINK=<path> cargo test -p cmdr-operations --features testing,fuzzing --lib shrink_the_artifact -- --nocapture`
(past nextest's 8 s cap, so `cargo test`). It prints the shrunk program's listing, its failure, and its bytes in hex,
ready for a seed and a regression test. `shrink_through` is the same loop over any kind of program (`local/`). Its tokio
RNG is unseeded, so an artifact that fails only in the fuzz build reads as passing here, and the cell says so.

Decision: one shrinker, ❌ not `cargo fuzz tmin`. Why: a byte deleted inside the steps region re-frames every later
step, and `-minimize_crash=1` drifts to any cheaper crash, so a byte pass adds a mechanism and a guard against itself
for nothing the structural pass can't do on a 56-byte input.

## A finding, start to end

1. **Reproduce**: a CI finding is the `fuzz-seq-artifacts` upload. Replay it in the fuzz build (`fuzz/DETAILS.md` §
   "Running and reproducing", with the target's `RUSTFLAGS` and target dir), or under `cargo test` through the
   witness-dir cell (§ "Routes") over a folder holding it, which prints its failure's first line.
2. **Shrink** it (§ "Shrinking"), read the listing, and classify it (below).
3. **A real bug** gets its own `bug` issue (`docs/tooling/backlog-board.md`), a red `#[tokio::test]` beside the owning
   code on a backend-table personality, then the fix in its own commit. A harness bug is fixed in `fuzzing/` or
   `safety_oracle/` with a pin in `judge_tests.rs` or `step*_tests.rs`, never filed as a product bug.
4. **Add the shrunk program as a seed** (§ "Seeds and the replay": list it in `seeds.rs` with the routes it reaches,
   then rewrite the folder), so every land replays it.

The classes, fixed before any result came in:

- **Ordering bug**: real (a plain test on a backend-table personality reproduces it, and it contradicts a written
  contract: `transfer/CLAUDE.md`, `archive_edit/CLAUDE.md`, or `docs/design-principles.md`'s data rules), and its shrunk
  program still needs two or more steps or an interrupt at a specific call `k`.
- **Single-op bug**: real by the same test, but its shrunk program is one uninterrupted step. It argues for more
  hand-written grid cells.
- **Harness bug**: a decoder, personality, oracle, determinism, or wrapper fault (the regression test needs the harness,
  or the shrunk program doesn't replay).
- **Contract question**: the oracle flags behavior no doc settles. It goes to David: ❌ never weaken a clause to make a
  program pass (loosening a clause is loosening an allowlist), and ❌ never tune a seed or personality to avoid a
  finding. Tightening is free.
