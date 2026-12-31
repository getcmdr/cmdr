# Everything in the write engine that removes or replaces a file (2026-12-24)

The first step of item 1, "One guarded door", in `architecture-ranking-2026-12.md`. Read at `8242ee0641`. File names
without a folder are in `crates/cmdr-operations/src/`.

**Both losses below are fixed since** (#2436 by `removal/replace.rs`, #2437 by `crates/cmdr-archive`'s
`mutation/original.rs` and `transfer/original_look.rs`), so what this note says about them describes the code before.
The placeholders and the undo of a move between drives (part 3 of the small version) are fixed too (#2484:
`removal/placeholder.rs`, `transfer/volume/move_file.rs`), and with them one this survey missed: a local copy with "Keep
both" replaced whatever stood at the held name by the time it landed (`overwrite.rs`, `Onto::HeldName`). Part 4 (#2529,
#2531) is in `removal/stamp.rs`: which routes ask it, and why the others keep their own comparison, is in
`crates/cmdr-operations/DETAILS.md` § "One answer to 'is this still the same file?'".

Part 5 is a check of ours, not a Clippy ban: `operations-removals` holds the list of every call with its reason, as the
code is now, so section 1 below is history (`scripts/check/checks/DETAILS.md` § "Operations removals", #2657).

## The short version

- **Two ways to lose a file were new**, both run on that commit and both fixed since:
  1. **Overwrite with a link destroys the file the link leads to.** Everyday steps, on local disks and inside a server.
  2. **A zip that another app saves while Cmdr edits it is lost**, and it can end up unreadable, with "done" on screen.
     Everyday steps, unlucky timing.
- **The full door isn't worth it.** Both losses are a question nobody asked, right beside code that asks it. A door
  makes sure that something was asked, but it can't know which question is missing.
- **A small version is worth it: four to five sessions.** Fix the two losses, use one comparison for "is this still the
  same file?", one way to clear a placeholder, and a lint that stops new removals from slipping in.
- **Start with the two fixes.** They need none of the rest and none of the open branches.

## The two new losses

### 1. Overwrite with a link destroys what the link leads to

**Steps**, with the default settings:

1. A folder `Album` holds a big file. You moved the file into the `Album` on your backup drive and left a link to it
   behind, under the same name.
2. Later you copy or move the first `Album` to the backup drive (F5 or F6).
3. Cmdr asks about the name. It shows the same size on both sides, since it shows the size of what the link leads to
   (#2391). You pick **Overwrite**.

**Result**: the file is gone. A link that leads to itself stands in its place. Cmdr says it's done, and there's no undo.

| Tried on `main` (Linux, 2026-12-24)                            | Copy | Move |
| -------------------------------------------------------------- | ---- | ---- |
| Link to a file, one disk, full and relative link               | Lost | Lost |
| Link to a file, two disks                                      | Lost | Lost |
| Link to a whole folder, one disk and two, Overwrite answered   | Lost | Lost |
| The link itself selected, inside one server (in-memory double) | –    | Lost |

- **"Overwrite all" loses it too** for files. A folder only goes when somebody answers for it. "Overwrite all older" and
  "smaller" kept the file, since both sides look the same.
- **Safe on the local disk**: selecting the link itself. A copy makes a second link, a move leaves it alone.
- **Why**: a copied file asks whether both sides are one file (`file_sameness`, `transfer/copy/single_item.rs:560`). The
  branch for links, a few lines above, never asks. A move asks only "could it be the same and I can't tell?"
  (`refuse_if_cant_tell`, `transfer/move_op/mod.rs:424`), and its comment says a proven "same" can't get there. Inside a
  folder it can. On a server, only the paths are compared (`transfer/volume/item_identity.rs`).
- **A mirror already knows this rule** (`goes_with` in `transfer/volume/link_carry.rs`). F5 and F6 don't use it.
- **Nearest issues**: #2401 and #2388 (mirrors only), #2391 (the misleading question). None covers this.
- **Fix, size S**: before an Overwrite, ask where the link leads. If that's the entry standing there, something in it,
  or a folder around it, keep both sides and count a skip. "Can't tell" keeps both too.

### 2. A zip that somebody else saves during an edit is lost

**Steps**: you add to, delete from, or rename in a zip. While Cmdr writes, a sync app or a colleague saves a newer
version of that zip.

**Tried on `main`**, with the other save during a Pause:

- **A delete plus an add**: Cmdr's version is left. The other one is gone, without a word.
- **Only an add, the newer zip longer**: a zip that doesn't open, reported as done (one try).
- **Only an add, the newer zip shorter**: the newer zip is left and the edit fails, which is the right thing.

What's behind it:

- **Why**: `apply` in `crates/cmdr-archive/src/mutation/mutator.rs:233` renames its result over the path and never looks
  whether that's still the zip it read. The quick way of adding (`tail.rs`) opens the zip by its path several times, so
  it can mix two versions.
- **On a server, from the code**: Cmdr downloads the zip, edits it, and swaps it in (`archive_edit/remote.rs`). It
  doesn't look again either, and the gap is as long as the download, the upload, and every wait for the server.
- **"Move into a zip" makes it worse, from the code**: the originals go next, because the edit counts as landed. #2427
  covers a zip that changes after the edit, not during it.
- **Fix, size S**: keep the identity, size, and date of the zip that was opened, read everything from that one handle,
  and compare right before the rename. Changed or can't tell: throw the new one away, and say that the zip changed.

## 1. Every place

**126 places in 52 files** remove, rename, or trash something. The ranking's count of 60 in 36 files missed most renames
and the calls through helpers. `cmdr-operation-log` makes no such call itself: it decides, and `rollback.rs` acts.

"Asked" says who wanted it. The last column is the one that matters for item 1.

### What a person asked to delete

| Where                                                         | What goes                        | What proves it's safe                                                                | When it can't tell                                                        |
| ------------------------------------------------------------- | -------------------------------- | ------------------------------------------------------------------------------------ | ------------------------------------------------------------------------- |
| `delete/walker.rs`: `remove_one_leaf`, then the folders       | Each file the scan listed        | The person's yes, the mount table right before, folders only when empty              | Mount table unreadable: refuses. A file saved after the scan still goes   |
| `delete/volume_walker.rs`, `delete/outage.rs`: `attempt`      | The same, on a volume            | The same, plus kind and size again after an outage                                   | An outage: waits, then looks again. After a Pause it doesn't look         |
| `delete/packed_sweep.rs`: `delete_files`, `remove_folder`     | Originals after a compress       | The strictest: archive in place, each file's size, date, node, change time, and tags | Keeps the file                                                            |
| `delete/trash/platform/`: Linux, macOS (four routes), Windows | One item to the trash            | The OS. On Windows, Cmdr stops a delete that wouldn't recycle                        | Linux and macOS: the OS refuses. Windows: "may be deleted", said out loud |
| `synchronize/run.rs`: `delete`, `run_removal.rs`              | Reviewed files and empty folders | Size and date as reviewed, folder empty                                              | An unreadable target stays. A field the review didn't have counts as fine |
| `archive_edit/driver.rs`: `may_go`, `move_out.rs`             | Entries inside a zip             | A move out: every file landed, confirmed. After a compress: both archives unchanged  | Keeps the entries                                                         |

### Originals, once their copy landed

| Where                                                                            | What goes                                             | What proves it's safe                                                                        | When it can't tell                                                                           |
| -------------------------------------------------------------------------------- | ----------------------------------------------------- | -------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `transfer/move_op/source_sweep.rs`: `remove_landed_file`, `remove_swept_dir`     | Originals after a local move                          | Copy flushed, both drives mounted, size, date, and node as before, extra streams kept        | No first look: stays. A failed second look: stops. **Date or node missing both times: goes** |
| `transfer/volume/source_sweep.rs`: `remove_files`, `remove_entry`, `finish`      | Originals after a move between volumes, or into a zip | The destination's flush, then size, date in seconds, and node. For a zip also tags and flags | No first look: stays. **A field missing both times: counts as equal**, even all three        |
| `transfer/volume/move_file.rs`: `move_file_across_volumes`                       | The moved copy, on undo                               | Size, date, and node unchanged since the copy began                                          | **No size or date, or a first look that failed: goes unchecked.** No flush first             |
| Both sweeps: `remove_husk_with`, `finish`                                        | `.DS_Store` and friends, by name                      | Nothing else is left in the folder                                                           | Keeps the folder                                                                             |
| `transfer/move_op/mod.rs`: `finish`, `transfer/volume/rename_merge.rs`: `finish` | An emptied source folder                              | The drive refuses a folder that holds something                                              | Stays                                                                                        |

### What an Overwrite or an edit replaces

| Where                                                                                | What goes                                       | What proves it's safe                                                                    | When it can't tell                                                                          |
| ------------------------------------------------------------------------------------ | ----------------------------------------------- | ---------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `overwrite.rs`: `stage_and_land_file`                                                | A file or folder at the name                    | The answer, new bytes flushed, no drive mounted in it, and a proven other file           | "Might be one file": refuses                                                                |
| `overwrite.rs`: `stage_and_land_link`                                                | A file or link, by a new link                   | The answer. **Not where the link leads (loss 1)**                                        | Isn't asked                                                                                 |
| `overwrite.rs`: `safe_overwrite_dir`                                                 | An entry of the other kind                      | The answer, no drive mounted in it. **Not where a link leads (loss 1)**                  | Isn't asked                                                                                 |
| `overwrite.rs`: `restore_after_materialize_failure`                                  | **Whatever stands at the name** after a failure | It's assumed to be Cmdr's own half                                                       | Leaves everything, the old entry at its scratch name                                        |
| `displaced_entry.rs`: `displace_with_directory`, `discard`                           | A file a folder replaces, held to the end       | The answer, and the operation's end                                                      | `discard` doesn't look whether the replacement is there                                     |
| `transfer/move_op/mod.rs`: `move_resolved_into_place`                                | What a local move replaces                      | The answer, and not "might be one file". **A proven "same" passes (loss 1)**             | Refuses                                                                                     |
| `transfer/volume/displaced_destination.rs`: `displace_destination`, `discard`        | What a move or a folder replaces, on a volume   | The answer, a record on disk first, and the replacement seen at its name. **Not loss 1** | Keeps the record, and the next sweep brings it back                                         |
| `transfer/staged_write_landing.rs`, `…_aside.rs`: `replace_in_one_step`, `set_aside` | A file on a volume                              | The answer, a record on disk, whole new bytes. **Not loss 1**                            | Keeps both, recorded                                                                        |
| `transfer/staged_write_publish.rs`: `rename`                                         | An archive a compress replaces                  | The answer, a validated new archive                                                      | Waits for the server, then puts the old one back                                            |
| `transfer/volume/stream_pipe_steps.rs`: a write in place on S3                       | An object                                       | The answer. The store lands it whole or not at all                                       | –                                                                                           |
| `crates/cmdr-archive/src/mutation/mutator.rs`: `apply`                               | The zip being edited                            | A complete new zip. **Not whether the old one is still the one it read (loss 2)**        | Isn't asked                                                                                 |
| `archive_edit/remote.rs`: `swap_into_place`                                          | The same, on a server                           | As above, plus the volume landing's rules                                                | Isn't asked                                                                                 |
| `rename.rs`: `rename_managed_inner`, confirmed replace                               | Only an empty folder. A file goes as a move     | The answer. The drive refuses a folder that holds something                              | **A target nobody could read is replaced directly**, nothing set aside. The history says so |

Changing attributes, tags, and dates replaces those in place. Each undo compares them first, so they're left out here.

### What an undo or a Cancel takes back

| Where                                                               | What goes                        | What proves it's safe                                                             | When it can't tell                                            |
| ------------------------------------------------------------------- | -------------------------------- | --------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| `reversal.rs`: `remove_local_file`                                  | Files a canceled copy made       | Node and size, asked per file                                                     | Keeps it                                                      |
| `transfer/volume/held_file.rs`: `check_and_remove`, `cleanup.rs`    | The same, on a volume            | Size alone, or a link's target                                                    | Keeps it                                                      |
| `ledger.rs`: `remove_everything`                                    | The same, after a crashed thread | Nothing, on purpose                                                               | Removes it                                                    |
| `transfer/move_op/mod.rs`: `restore_moved_item`                     | Moves an item back               | Node and size, never over a taken name                                            | Leaves it                                                     |
| `crates/cmdr-operation-log/src/rollback/inverse.rs`, `originals.rs` | What a finished operation made   | Size, date, and node, plus the original still in place, for a compress every one  | Keeps it. A git or restic view may answer from memory (#2223) |
| `rollback.rs`: `perform`, `RemoveMovedCopy`                         | The copy a half-done undo left   | Size, date, and node of both ends right before, and byte for byte in a later undo | Keeps both                                                    |

### Placeholders for "Keep both"

These are empty files Cmdr makes to hold a name.

| Where                                                             | What proves it's still Cmdr's                                                  | When it can't tell |
| ----------------------------------------------------------------- | ------------------------------------------------------------------------------ | ------------------ |
| `transfer/staged_write_landing.rs`: `clear_the_way`               | A plain file of exactly 0 bytes                                                | Leaves it          |
| `transfer/volume/naming.rs`: `take_back_reservation`              | 0 bytes, **and an unknown size counts as 0**                                   | Leaves it          |
| `transfer/copy/single_item.rs:311`, `transfer/move_op/mod.rs:407` | **Nothing**, it goes by its name                                               | Isn't asked        |
| `transfer/volume/rename_merge.rs:614`                             | **Nothing.** On a server, Cmdr makes none, so anything there is someone else's | Isn't asked        |

### Only Cmdr's own things

| Where                                                                                  | What goes                                          | How it knows                                                                      |
| -------------------------------------------------------------------------------------- | -------------------------------------------------- | --------------------------------------------------------------------------------- |
| `discard_temp`, `StagedWrite::abandon`, `discard_unplaced_temp`, `leftover_cleanup.rs` | A `.cmdr-tmp-…` this operation made                | It holds the path it made                                                         |
| `transfer/volume/cleanup.rs`: `reap_stale_transfer_temps`                              | An old temp in the target folder                   | Name, an hour old, not in the ledger                                              |
| `archive_edit/remote.rs`: `reap_remote_temps`                                          | An old upload of this zip                          | Name, a day old, not in the ledger                                                |
| `mutator.rs`: `reap_sibling_temps`                                                     | An old build of this zip                           | **Name only**                                                                     |
| `in_flight_sweep.rs`: `settle_kind`                                                    | Leftovers after a crash                            | Record and name. An old original goes only beside a replacement of the exact size |
| `linux_copy.rs`, `chunked_copy.rs`, `macos_copy.rs`, `windows_copy.rs`                 | A half-written temp                                | The path it was given, always a temp                                              |
| `cross_fs.rs`, `cross_fs_stop.rs`, `cancellable.rs`                                    | The `.cmdr-staging-…` folder                       | This operation made it                                                            |
| `scratch_dir.rs`, `fresh_compress.rs`, `in_flight_log_writer.rs`, `forget_restored`    | Scratch folders, the ledger's file, a trash record | Cmdr's own places, or the record of an item just restored                         |

The other 30 or so are renames that refuse a taken name: batch renames, putting an original back, and rescuing one under
"(recovered)". They remove nothing. Where a drive has no such rename (a mounted share, a phone), Cmdr looks first and
renames after, which leaves a tiny gap.

### Below the engine

Most drives refuse to delete a folder that holds something, and a shared test checks that. Forced renames differ more:

- **SFTP without OpenSSH's extension** and **SMB for folders** remove the target first, then rename.
- **Android** clears an empty folder first. **MTP** can leave two files with one name.
- **NFS, SMB for files, and the local disk** replace in one step.

The engine allows for this: it forces a rename over a file only where that's one step, and otherwise sets the old file
aside.

### How I know the list is complete

- **The compiler listed it.** I ran `clippy` on both crates with every remove, rename, and create call banned
  (`disallowed-methods`: `cmdr_fs::disk`, `std::fs`, `tokio::fs`, `libc`, `trash`, and `Volume`). It goes by type, not
  by name, and finds 98 places in 41 files.
- **By hand, 28 more**: 18 calls through the engine's own helpers, and 10 that only compile on macOS or Windows. I found
  those by text search and read them.
- **Not covered**: what the OS's trash and SQLite do inside, and calls that a macro on macOS or Windows might hide. I
  saw none.

## 2. Whose files

- **About 60 places can take a person's own file**: everything in the first four tables.
- **Five are placeholders.** They should be Cmdr's own, and three don't check.
- **27 only touch Cmdr's own things.** Two of those, and one in `cmdr-archive`, know a leftover by its name and at most
  its age, so a file somebody names that way counts as Cmdr's.
- **About 30 are renames that never replace.** The rest are wrappers, and a branch in `macos_copy.rs` that removes the
  target first and that only a test reaches.

## 3. Where the rules differ for no reason

**"Don't know" reads as yes:**

| Place                                          | What happens                                                                                      | How bad                                                        |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| Undo of a move between drives (`move_file.rs`) | Without a size or date, or when the first look failed, the copy goes without a second look        | Loses a save made during the undo. Rare                        |
| The same undo                                  | No `flush_writes` before the delete, so nobody hears that the disk refused the last bytes         | Loses the file if that happens. Rare                           |
| Both sweeps' `SourceStamp`                     | Two missing dates count as equal                                                                  | On a server without dates, a save of the same size is lost     |
| Sync's `TargetExpectation`                     | A field missing at review time counts as fine                                                     | As above                                                       |
| `take_back_reservation`                        | An unknown size counts as empty                                                                   | Takes a link somebody put there. Very rare                     |
| `rename_merge.rs:614`                          | "It exists" is enough to delete it. With a thousand numbered names taken, it deletes the next one | A colleague's new file, if it lands within a moment. Very rare |
| `rename/landing.rs`                            | A target that can't be read is replaced directly                                                  | The person did say yes, but nothing is set aside               |
| `locked_against_removal` on Windows            | A failed look reads as "not locked"                                                               | A read-only file may go. Very rare                             |

All of these are from the code. I marked none as a loss in everyday steps, since each needs something unusual.

**Same question, different answers:**

- **"Is this still the same file?" has eight versions**: `SourceStamp` twice, `Look` for a compress, `FileLook` for the
  undo of a move, `WrittenIdentity` for a Cancel, `verify_snapshot` for the history, and `TargetExpectation` and
  `SourceFingerprint` for what was reviewed. They differ in fields, in seconds or finer, and in what a gap means. Both
  `SourceStamp`s and both of the reviewed kind let a gap pass.
- **After a failure**, the local engine removes what stands at the name and puts the old entry back. The volume engine
  never removes: it keeps the old one beside it as "(recovered)".
- **At the end**, the volume engine looks for the replacement before the old entry goes. The local one doesn't.
- **"Not found" on a pulled drive**: the local move asks the mount table. A Cancel's cleanup and F8 don't, and report
  the items as gone (#2390 for F8).
- **After a wait**: a delete on a server looks again after an outage, but not after a Pause.
- **Old temps**: one cleanup waits an hour, one a day, one not at all, and only two ask the ledger.

## 4. What the open branches change

None of them fixes either loss.

- **`2350-safe-swaps-r1`**: a mirror sets the old entry aside until its replacement is whole, then deletes only the
  reviewed files, one by one. The crash sweep learns to move a half-landed folder to "(unfinished)".
  - **For item 1**: the best model for "replaced". It adds `delete/checked_file.rs`, a small door already, and
    `carry.rs`, with three new removals.
- **`2388-real-stays-r1`**: holds all of 2350. A mirror keeps a real entry when the link that would replace it leads
  nowhere, or back up.
  - **For item 1**: its look at where a link leads is what loss 1 needs. Build that fix so both can share it.
- **`2298-hidden-links-r2`**: folders on a mounted share go over the direct connection, so a link inside goes as a link.
  A new type, `FolderRemoval`, sits in `overwrite.rs`, `displaced_entry.rs`, and the local merge. A delete also looks at
  its folders again after a wait or a Pause.
  - **For item 1**: that's a door for one question. Keep it.
- **`2119-patient-transfers-r1`**: no new removal. More steps wait for a server, up to 15 minutes, also for one that
  only went silent. An aside that nobody settled hands its record over when dropped, and "is it our size?" can now
  answer "don't know".
  - **For item 1**: longer waits make loss 2 likelier on a server, and a fresh look before each removal matters more.
- **`2377-stuck-renames-r1`**: a batch rename writes down an item before hiding it, and doesn't hide it when that fails.
  The crash sweep gives it a name back.
  - **For item 1**: nothing to move. It only renames, and never over anything.

**One thing to check in 2350** (from the code): `move_one` in `carry.rs` copies a big S3 object, compares sizes, then
deletes the first one. It looked for changes before the copy, not after. For an object of many gigabytes that's minutes,
and a save of the same size in between is lost.

**Landing**: 2119 and 2377 merge into `main` without conflicts. The other three don't. 2350 and 2388 come from an older
base, and each conflicts in 17 code files of this crate. 2298 conflicts in four.

## 5. The design

### Why not the full door

The ranking hoped that a `MayGo` value would have ruled out 11 bugs. After reading every place, I don't think so:

- **Such a value only proves that somebody asked something.** Each loss is one more question that this place needed.
  "The person said Overwrite" would have opened the door both times.
- **Almost half of the places gain nothing.** 27 handle Cmdr's own files, nearly all by a path they made themselves, and
  about 30 can't replace anything.
- **The engine has doors already**, one per kind: `StagedWrite`, `DisplacedDestination`, `sweep_carried_source`, and one
  runner for every undo from the history. The gaps are in the questions, and in the local twins.
- **It would touch the most delicate code nearly everywhere**, while three branches there still wait to land.

### The small version

One new module, `crates/cmdr-operations/src/removal/`, with three parts. Plain functions and values, no traits.

```rust
// removal/replace.rs: asked before any Overwrite, local or on a volume.
pub(crate) enum Replacing {
    /// Two different things: go ahead.
    Unrelated,
    /// The incoming one is what stands there, or leads to it, into it, or to a folder around it.
    WouldLoseIt,
    /// Nobody can say.
    CantTell,
}

// removal/stamp.rs: the one "is this still the same file?".
pub(crate) enum StillThe { Same, Changed, CantTell }
impl Stamp {
    pub(crate) fn compare(&self, now: &Stamp) -> StillThe;
}

// removal/placeholder.rs: the one way to clear a name held for "Keep both".
pub(crate) enum Cleared { Yes, NotOurs, CantTell }
```

`CantTell` is its own answer, so each caller has to write down what it does with it. In all three the default is to keep
the file. `cmdr-archive` sits below the engine, so the zip check lives there and has its own small type.

1. **Loss 1**, `replace.rs`: the link branch in `single_item.rs`, `move_resolved_into_place`, `cross_fs.rs`, and the
   Overwrite in `transfer/volume/conflict.rs`.
   - **Size**: 500 to 700 lines with tests, one session. **Risk for people's files**: low. It can only skip more.
2. **Loss 2**, the zip check: `apply` and `tail.rs` in `cmdr-archive`, and `swap_into_place` for servers.
   - **Size**: 300 to 500 lines, one session. **Risk**: low. It can only refuse more.
3. **The undo of a move, and the placeholders**: `move_file.rs` compares strictly and flushes first. Four places use
   `placeholder.rs`.
   - **Size**: 300 to 400 lines, one session. **Risk**: low. An undo may keep both files more often.
4. **One stamp**: the local sweep, then the volume sweep, then `FileLook`, one commit each.
   - **Size**: 500 to 800 lines, one session or two. **Risk**: medium. This decides what a move deletes.
5. **The lint**: bans the removal calls in `clippy.toml`. Each allowed place says why, in an `#[expect]`. The macOS and
   Windows parts are only seen where CI compiles them.
   - **Size**: 200 to 300 lines, in the same session as 4. **Risk**: none.

All sizes are estimates. A session is one agent working through one brief.

**How a route moves over**: write the new part and its own tests first. Then switch one route per commit. Its old tests
stay as they are, and an old name like `SourceStamp` stays as an alias until the last route has moved. A route whose old
test has to change isn't a move but a new rule, so it gets its own commit and its own reason.

**Order**: 1 and 2 can start now, side by side. 3 and 4 wait until 2350, 2388, and 2298 have landed. For 4, the
ranking's advice holds: first let the generated sequences cover local moves and undo.

**What each step would have caught**: 1 the first loss, and #2401 once a mirror uses it too. 2 the second loss, and with
one more look per original also #2427. 3 and 4 no bug that's known today, only the gaps in section 3. That's why 3 to 5
can wait if something else is more urgent.

### If you want the full door anyway

After the small version, it's four to five more sessions and 2,500 to 3,500 lines: F8's two walkers, the sync, both ways
of setting a file aside, and both Cancel cleanups take a `MayGo` with a reason. I'd decide again after #1975, which
changes how every transfer starts.

## Questions for David

1. **A server that gives neither a size nor a date: may a move still delete the original there?** Today it does. I'd
   keep the original and say why.
2. **And one that gives a size but no date?** Then a save of the same size can't be seen. I'd keep deleting, as today,
   since otherwise no move off such a server would ever finish.
3. **Shall both losses become cards?** I'd file them as Critical bugs, size S. I filed nothing, as this was a survey
   only.
