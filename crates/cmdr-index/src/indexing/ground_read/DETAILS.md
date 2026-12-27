# Ground read details

How `Index::read_ground` works and why it is its own thing. Read this before any non-trivial work here: editing,
planning, reorganizing, or advising. What the app does with what it finds is
`apps/desktop/src-tauri/src/search/DETAILS.md` § "What a read finds".

## Why not a mode of the cover walk

A cover walk is mostly about writing: it stands an index up, creates the rows a walk starts from, claims its ground
against other writers, marks folders listed, repairs roots that hold rows already, and flushes before it lets go. None
of that has a meaning when nothing is written, and each would be a branch in code whose mistakes lose rows. What the two
do share is the reading, and that is shared as code: the guarded walker with `WalkPolicy::judge`, and the `Volume`
listings with their pacing, timeouts, and disconnect rules.

Two things follow from writing nothing:

- **No claims.** Two reads of one folder, or a read beside a background walk of it, cost time and harm nothing. That
  search never reads a folder twice at once is the app's doing (`ground::with_reads`).
- **An index paused for low disk space is no obstacle**, and neither indexing switch is asked: both govern background
  work.

## What crosses

`GroundBatch` carries four lists. `roots` names each root as its reading starts, with its own entry unless the caller
said it has that row (`GroundRoot::known`: a round trip saved on a share). `entries` are numbered in one sequence with
the roots, a folder always below its contents. `listed` says which folders' listings have arrived whole. `unread` names
the folders that were refused, with the same four causes the index keeps (`UnreadableCause`).

- **A local folder that's gone from the disk is in neither `listed` nor `unread`.** The index lists a deleted folder
  until the watcher's next batch, so a search is sent there. Nothing in it can be missed, so it's no reason to call the
  answer short; it may be back by the next search, so it isn't an empty folder either. A drive that left looks the same,
  which is why `scanner::read_ground` asks whether the drive is still listed after the walk.
- **An entry's path is the index's text for it, on every volume** (`carried_path`, `carried_native`), ❌ never the local
  walker's native path. Search has only text to go by, and read as text the raw bytes of a non-UTF-8 name (Linux) name
  no file, so search took the file for deleted and left it out (#2037).
- **The volume's own root is never asked about**: it has no name to show, and some backends have no metadata for it.
- **`repeats_a_hardlink`** marks the second and later names of a file, on volumes whose inode numbers can be trusted.
  The entry still carries its own size, as a listing shows; a caller that adds folders up counts the file once.
- **The channel is bounded** (`BATCH_QUEUE_DEPTH`), so a slow consumer slows the read.

`GroundOutcome::finished` is false when the read was stopped or the volume went, ❌ never when a root wouldn't open:
that one is in `failed_roots`, and the volume was there to say so. `abandoned_ground` is independent of both.

## How a stop reaches it

On an indexed volume the read is a child of the instance's work, like a cover walk, so stopping or ejecting that volume
stops it. A volume nothing has indexed has no instance. The read takes a stake of its own in the volume (`VolumeWork`,
so an eject waits for its last `readdir`) and registers its cancel in `UNINDEXED_READS` (`../hold.rs`, a leaf, since the
teardowns that ask it are below this module). What's registered is the token the read itself looks at, ❌ not its
parent: cancelling the parent reaches the child one scheduler hop later, and the eject's wait would start before it.

## Who knows whom

This module drives the walkers, and they don't know it: they write into `GroundOutlet` (`../scanner/ground_visitor.rs`),
which `GroundSink` is. ❌ Never import `ground_read` from a scanner or from `../lifecycle/`: that closes a circle
through half the subsystem, and `module-cycles` fails.

## Tests

`tests.rs` compares a read with the rows a cover walk writes of the same tree, on both halves, and holds the ordering
promises, cancels, a listing that hangs, and an eject.
