# Generated sequences on the real disk: details

The local half of getcmdr/cmdr#881's generated sequences. The volume half, whose vocabulary, sink, shrinker, and judge
this shares: `../DETAILS.md`.

## Scope

- **Covered**: copy and move through the managed starts (`start_volume_copy`, `start_volume_move`) with both ends on the
  local disk, so the native engines run; files, folders, and links; every clash policy and every answer to a Stop, one
  by one or for all; a copy beside itself; a cancel, with or without rollback, at a chosen moment; another program
  saving over a file; and an undo of any earlier transfer through `undo_operations`, History's path.
- **The staged move** (`move_op/cross_fs.rs`) runs too, though there's one disk: the harness puts a picked link that
  leads nowhere on another one (`OperationsBuilder::items_on_another_disk`, set in `run.rs`), so a selection that holds
  one takes that route. ❗ By itself no move on one disk does (`validation.rs::shares_filesystem`). A move between two
  real disks isn't covered.
- **Its undo between two disks** (`transfer/volume/move_file.rs`) runs when no folder was picked: the volume then
  answers a rename between two folders as the kernel does between two disks (`FencedVolume::set_folders_apart`), so each
  item comes home as a copy and the moved one goes. Not with a folder, since the engine asks the real disk whether one
  rename carries it. Nobody saves over a file DURING an undo here: `rollback/planner_tests/came_home_tests.rs` does
  that.
- **An item that fails** (`program.rs::Fault`), on an engine that stops at it or one that carries on past it
  (`crate::carry_on`): another program takes a name the transfer is about to take, or the disk refuses a write or a
  rename, and every third one after it. The refusal is a seam where the engine's own call would answer
  (`OwnWrites::refuses`, `Announced::refusal`), so root and Windows see it too. Or the disk can't read a file, or any
  file from there on (`OwnWrites::bad_spot`); a folder of the side it reads won't list for the whole step
  (`cmdr_fs::testing::UnreadableFolder`); or a rename onto its final name gets no answer, done or not, as on a share
  whose server is lost (`OwnWrites::loses_the_answer`).
- **What a rename without an answer can't be held to**: its item is no row of the history, so the undo clauses ask
  nothing about a transfer that met one. On an engine that stops at its first failure such a rename is never done: it
  takes the item it then finds at the name for a clash.
- **Not covered yet**: batch renames, trash, delete, compress, a crash, a fault at any other syscall, pause, a scan
  preview handed to the start, an agent's answers, an interrupted undo, and names that differ by case or Unicode form
  alone.

## Decisions

- **On its own runtime with the real clock**, ❌ not the volume half's paused one: the local engines and the operation
  log work on threads the paused clock doesn't wait for, so a paused clock would run a timeout out while they work.
- **A cancel fires at a moment** (`run.rs::Moments`): the engine calls the harness right before each write it announces
  (`OwnWrites`), and at each progress tick, prompt, and finished item, on its own thread. The `k`th call sends the
  cancel before it returns, so it lands at the same point every run. A cancel at a prompt goes out instead of an answer.
- **A stranger takes a name only where nothing was, in a folder that was there before the step.** The judge's before
  snapshot gets the file, as one the transfer found, and it couldn't have been in a folder the transfer made.
- **A link is a file that holds its target's text**, led by a mark no file here starts with
  (`world.rs::link_node_bytes`), so the shared judge follows it like any file: a link that came back as what it leads
  to, as a file with its text, or leading elsewhere, reads as a missing delivery. Its size is its target's length, as on
  disk.
- **Dates in nanoseconds**, as the local engine compares them. The oracle only compares two of them. ❗ A folder's and a
  link's are the clock's, so two runs' transcripts can name different dates at a prompt. Nothing else differed over
  5,553 random programs run twice each (Linux, 2026-12-24).
- **No fuzz target.** CI's `fuzz` job runs every target in `fuzz/`, and this hunt runs by hand for now. So the judge's
  mutant records are a kind of their own, `replay` (`scripts/check/checks/property-mutants-replay.go`).
- **Seeds are Rust programs, with no byte files beside them**: no fuzzer reads them.

## The fence

What stands between a wrong program and a real file, each pinned in `fence_tests.rs`:

1. **No link leads out.** Before every step, every link in the scratch folder must hold a relative target with no `..`.
   It then leads to something at or under its own folder from wherever a step carries it, so no path through any number
   of links leaves.
2. **No operand is outside.** Every path a step hands the engine is checked by its text and through the links on the
   way.
3. **No announced write is outside.** The engine announces a path before it writes there; the fence panics there and
   then on one outside, so the write never runs, and the step fails.
4. **No call on the volume is outside.** The engine's one volume (`root`) is a `FencedVolume`: each path an async call
   names is checked before the call runs, a delete's and a rename's too, so an undo stays in. ❗ Its root alone wouldn't
   do: on Windows a drive path names its own place whatever the root (`cmdr-local`'s `anchor.rs`).
5. **The neighbors are checked** after every step, before the judge can end the program: everything beside the scratch
   folder, files under the pool's own names, with nothing gone, changed, or new.

A removal isn't announced (a move's source sweep, a replaced original), so it rests on 1, 2, and 4: the engine only
removes at or under what a step named or it made itself. Seen from the outside too: over 482 runs of random programs,
`strace` showed no call that makes, writes, renames, or removes anything outside the harness's own temp folders, and the
neighbors touched only by the harness (Linux, 2026-12-24). macOS and Windows rest on the guards, whose tests run there.

## The input

`Program::decode` is total and `encode` its inverse. Byte 0: bits 0–1 the layout, 2–4 files a side minus one, 5 links, 6
carry on past a failure; bytes 1–2 the tree's seed. Then up to six steps of five bytes:

- **b0**: bits 0–2 the kind (weighted: copy three in eight, move and undo two, touch one), 3 the side it reads, 4 the
  side it writes, 5 answers for all, 6–7 what comes in between (nothing, a fault, a cancel that keeps, one that rolls
  back).
- **b1**: the sources mask, from the entry `first` on; a touch's file, an undo's transfer.
- **b2**: bits 0–3 the destination folder, 4–6 the policy, 7 which fault (a name taken, or a refusal), and with nothing
  in b0's bits 6–7 that there is one of the other five. **b3**: bits 0–2 the Stop answer, 3–7 `first`.
- **b4**: the cancel's or the fault's moment (`../program.rs::decode_k`); for one of the other five, its kind and its
  moment in one (`Fault::pick`).

## The tree

Two folders, `/left` and `/right`, each with an empty `inbox` and up to eight files from one pool: a `name (1)`, and a
name that's a file on one side and a folder on the other. One file in twelve is a byte past the copy's 1 MiB chunk, the
rest are tiny. With links on, each side draws from four: to a file, to a folder, to nothing, and to the folder the link
is in. Every file's bytes and every link's target are unique, since the judge tracks a file by them.

## The undo's clauses

`../../transfer/volume/safety_oracle/undo_transfer.rs`, after what `cmdr-operation-log/DETAILS.md` promises. Clause 1
holds besides with nothing authorized, so an undo that removes a copy whose original is gone trips "user bytes lost"
(#518).

- **U1, "an undo touched something the operation didn't put there"**: what goes is what the transfer placed, still as it
  left it, and on a move it's back at the place it came from (`UndoTransferAct::homes`), an empty folder too. What comes
  is what a move took, back where it was; with it, whatever was added to a moved folder since, at the same place in it,
  and a parent folder that had to be made again. A refused undo changes nothing.
- **U2, "an undo right after its operation didn't put everything back"**: with no step in between, the disk is as it was
  before the transfer, whatever the undo says it skipped.
- **U3, "an undo left something behind without saying so"**: otherwise, a file of the transfer's that's still as it left
  it is gone or counted: a copy's one by one, a move's by any skip (its log holds one row for a folder). With nothing
  skipped, no empty folder it made stays either. Only of its first undo: a later step may have put the same file there
  again since, which a second undo rightly leaves.

## Seeds

`seeds_tests.rs` lists each as a program and how its steps end, with how many files a step listed as failed, so a seed
that stops reaching its case fails too. Beside them, four transfers run with a fault at every third moment, and three
with what a drive, a folder's rights, and a lost server do. They run in the normal suite, under a second in all but one
process each (2026-12-24, dev profile, a 4-core cloud machine).

**The judge's mutants** (`seeds.mutants.json`): at least one per message these programs can trip. The archive's, the
attributes', and the skipped folder's messages (an agent's) are out of reach here; their records are `write_sequences`'.

## Hunting

By hand only, from `crates/cmdr-operations`, with `cargo test` (nextest caps a test at 8 s):

- **Hunt**: `CMDR_LOCAL_SEQ_HUNT=<generator seed>:<seconds> cargo test --lib hunt_as_long_as -- --nocapture`. It prints
  the shortest program of each kind of finding, then the counts. Run one per core, each with its own generator seed. A
  finding whose replay runs clean is printed as "FOUND ONCE". A stopped transfer's background cleanup gets a minute
  here, against five seconds in the suite, so what's reported left is left.
- **Replay and shrink one**: `CMDR_LOCAL_SEQ_REPLAY=<hex> cargo test --lib replay_the_program -- --nocapture`.

A finding goes on as `../DETAILS.md` § "A finding, start to end" says; its shrunk program becomes a seed with the fix.
