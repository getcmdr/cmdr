# Reading ground without indexing it

`Index::read_ground`: read the folders a coverage answer named, and hand back what's in them while leaving the index as
it was. Search's walk. The one that fills the index in is `../lifecycle/cover/CLAUDE.md`.

`mod.rs` is the read (`GroundRoot` in, `GroundBatch`es and a `GroundOutcome` out) and what stops it; `sink.rs` numbers
what the walkers find and batches it. The walking is shared: `../scanner/ground_visitor.rs` on the local half,
`../network_scanner/ground_read.rs` on the trait half.

## Must-knows

- **❌ It writes nothing**: no database, no writer, no index stood up, no claim on the ground, no watcher. What a folder
  holds is the caller's to remember, and a folder is as uncovered afterwards as before.
- **It reads what a cover walk would**, under the same policy (`WalkPolicy::judge`, the network system folders): ❌
  never a second exclusion list, or a search shows a folder the index would refuse, or the other way around.
- **A folder's number is below everything in it, and numbers arrive in order.** The app's arena is built on that. ❌
  Never number an entry before its folder is.
- **`listed` comes with or after the last entry of that folder, ❌ never before**: the caller takes a listed folder for
  complete.
- **A read of a volume with no index answers to nobody's stop signal**, so it signs up in `UNINDEXED_READS`
  (`../hold.rs`), and every teardown that waits for a volume calls `stop_unindexed_reads` first. Left out, an eject
  waits for a read nobody told.
- **Rows and a cancel go out while a listing hangs** (`EMIT_INTERVAL`): ❌ never wait for the next listing to look.
- **A volume in the middle of a full scan is refused**, since the scan is listing the same ground.

Why it's beside the cover walk rather than a mode of it, and how a stop reaches it: `DETAILS.md`. Read it before any
non-trivial work here: editing, planning, reorganizing, or advising.
