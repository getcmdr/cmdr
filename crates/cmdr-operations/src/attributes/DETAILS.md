# Change attributes: details

Must-knows: `CLAUDE.md` here. The vocabulary and the backends' write contract: `crates/cmdr-fs/DETAILS.md` § "Changing
attributes". The journal kind and its undo: `crates/cmdr-operation-log/DETAILS.md` § "An attributes change restores the
exact prior state".

## The start

`start_change_attributes(events, volume_id, sources, AttributesConfig, initiator)` is `async` and answers a `Result`,
like `start_sync`: it refuses before anything is queued, with the typed error the frontend words.

- An unregistered volume: `unregistered_volume_error`, as every start.
- A path a route serves (a zip, a repo's `.git`, a restic snapshot):
  `AttributesUnavailable { reason: NotSupportedHere }`.
- A selection where EVERY source's `Volume::attribute_model_at` answers `Unavailable(reason)`: `AttributesUnavailable`
  with the first one's reason. The dialog never offers one; an MCP call or a race can still ask.

**Decision/Why: an unavailable item beside others is a counted skip, not a refusal.** The dialog offers the intersection
of what the items take and counts the rest as left out ("those stay as they are"), so the start must run that selection:
the scan counts each such source `unavailable`, unread, and the others change.

Each source keeps the model it was asked with; the change is `restricted_to` it per item, so a class the filesystem
doesn't keep never reaches the write. Sources go through `wire_paths::distinct_sources` first. Then the op is
`spawn_managed` on the volume's lane, `RollbackSupport::AttributeChange`, and its deferred body opens the journal under
the REAL volume id (`OpKind::Attributes`), scans, writes, emits one terminal event, finalizes, and settles.

**Decision/Why: no engine refusal for `/` or the home folder.** A recursive change there is a footgun, but unlike a
delete it's reversible (History undoes it exactly), so the engine runs it; the dialog warns. The delete's
`home_folder.rs` wall stays the delete's.

## The walk

Two phases, both reading through the volume.

**Scanning** (`scan.rs`): each source is read with `read_attributes` (one round trip: kind, identity, link-aware), a
link counted and dropped. With `inside`, every folder is listed breadth first (`authoritative_listing` first, as the
delete's scan does), building a tree of `Node`s held in memory. Per folder: `attribute_model_at` (a folder on a
filesystem where nothing can change is `Listing::Unavailable`, counted once when the walk reaches it, never entered),
each row's kind by `EntryKind::of` (and `entry_kind` where listings hide links), a `..` row stops the op, a link is
counted, and a child folder that is another drive is counted `OtherDrive` and never entered: a mount point
(`mount_boundary::is_a_volume_mount_point`, for a volume with a local path) or a folder the volume says leads to one
(`Volume::leads_to_another_drive`: an SMB DFS link, `crates/cmdr-smb/DETAILS.md` § "Changing attributes"). A refused ask
counts as another drive: entering on no evidence could change one. A refused listing (no access) is `Listing::Refused`:
the write phase may list it again.

On a share the OS mounted, where a row calls a link a folder, each folder (a selected one too) is asked
`../mounted_walk.rs` before the walk takes it: a link back up its own path is counted `link`, or the change would reach
the files beside the selection (#2224).

**Why not the delete's scan**: `delete/volume_scan.rs` refuses the whole op at a mount and emits a flat deepest-first
list, both wrong here (a mount is a per-folder skip, and the access order needs the tree and a late listing). The walk
reuses its pieces instead: `listed_path`, `EntryKind::of`, `entry_kind`, `authoritative_listing`, the mount check.

**Bounds**: the tree is in memory, one `Node` per item (a path plus a few words), the same bound the volume delete
accepts for its entry list. The walk is iterative (a `Vec` of steps), so depth costs no stack (#1541's lesson).

**No scan watchdog**: the watchdog belongs to previews, which have a detached walk to bound. This scan runs inside the
operation, like the volume delete's own scan; a wedged backend is bounded by the backend's own timeouts, and Cancel
reaches it at the next folder.

## Access order

The write phase (`walk.rs`) goes depth first. A target folder is read when the walk reaches it: when its owner lacks `r`
or `x` (`OWNER_ENTERS`), it's written FIRST and then, if the scan couldn't list it, listed now (its contents raise the
totals, which `RaisedTotals` carries); otherwise it's written after its contents (a `Leave` step). A folder still closed
after its own change counts `Unreadable` once.

**Why the owner's bits, and a pre-write read**: a fixed post-order strands nothing on a revoke (`u-rwx`), but can't
reach inside a `000` tree being opened (`u+rwx`): the scan can't list it. Deciding per folder from what it IS (can its
owner enter it now?) covers both, and a `r`↔`x` swap too, with no separate "grants" or "revokes" arithmetic. A process
that isn't the owner (root, a group member) may enter anyway; the order is then merely unneeded, never wrong.

**Why the undo needs nothing of its own**: the rows are recorded in write order, so `seq` is write order, and the
rollback streams rows `seq DESC`: a revoked folder gets its access back before its contents, a granted one loses it
after them. Pinned by `walk_order_tests.rs` against `TestVolume::access_checked`, which enforces folder access the way a
POSIX kernel does for a non-root owner.

## Recorded a chunk ahead

The walk decides on up to 256 writes (`INTENDED_CHUNK`) before it makes one, records them in the history as intended,
waits until they're committed, and only then writes (`walk.rs::write_intended`; the mechanism and its why:
`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded before it happens"). So a crash leaves a row for
every item it changed.

- **Each item is read twice**: once to decide on its row, and again right before its write, from which the target is
  computed anew. Decision/Why: a chunk over a slow share takes seconds, and a pause lasts as long as a person likes. A
  write from the first read would undo what someone changed since, and its row would put back a value that's no longer
  the prior one. It costs a round trip per item on a share.
- **A folder written before its contents ends its chunk**: nothing in it can be read until its own change landed.
- **A folder written after its contents keeps the read from the way in** for its row (`Step::Leave`).
- **However the walk leaves a chunk, it settles it**: a cancel, a refusal, or a drive that left. What wasn't written
  leaves no row, except the one write that was under way when the drive left (`Verdict::Fatal`): nobody knows whether it
  landed, so its row stays for the undo to find out.

Pinned by `crash_tests.rs`.

## Per item

`read_attributes` → still the item the scan listed (same kind, and the same node where both the listing and the read
name one; a link now is `Link`, anything else `Vanished`) → `change.restricted_to(model).target(current)` → an item
already right, or a node this op already wrote (a hard link's other name, by `identity`), counts done with no row →
`write_attributes` (the target carries the read's identity, so the volume refuses a node swapped in since) → its row
gets `before` = the read, `after` = what the write RESULTED in → `notify_modified` on its folder. A result that differs
from the target is journaled AND counted `NotFullyApplied`; a refusal with `resulted: Some` is journaled, then counted.

**Accepted TOCTOU**: a concurrent change to an item between its read and its write is overwritten. The identity check
and the backends' no-follow writes close the dangerous part (a link or another node swapped in under the name).

A target folder skipped at its read (gone, swapped, unreachable) takes what the scan listed under it with it, counted
with the same reason: those items aren't that folder's any more.

## Skips

`AttributeSkips` on `WriteCompleteEvent` (`None` when nothing was skipped), counted in `skips.rs` from the `VolumeError`
variant and the errno's `OsErrorClass`, ❌ never a message:

- `NotFound` → `vanished`; `ReadOnly` → `read_only_volume`; `NotSupported` → `unavailable`.
- `PermissionDenied`: `locked` when the item wears a lock the change kept on (Locked, append-only) or a system lock;
  else `EPERM` (`NotPermitted`) → `not_owner`, and `EACCES` or no errno (SFTP's one status) → `no_access`.
  - Windows numbers no `NotPermitted` (`cmdr-fs` `os_error/platform/windows.rs`), so there every refusal is `no_access`:
    a local one is `ERROR_ACCESS_DENIED`, and a backend's wire "not the owner" (NFS's `NFS3ERR_PERM`, ADB's `EPERM`)
    carries no code through `host_code()` (#2066). The tests assert per host (`host_numbers_eperm`).
- A transport fault (`VolumeError::transport_fault`) fails the op: the volume left, and a skip per item left would read
  as thousands of refusals. `Cancelled` stops it.
- Anything else → `other` (a bucket the plan didn't name: an unclassified refusal still needs a home).

`files_processed` counts every target item handled (folders included), `files_skipped` those left as they were
(`not_fully_applied` changed, so it isn't one). `link`, `other_drive`, `unreadable`, and `unavailable` count what the
walk never reached, so they aren't in the totals. Both, and the history's header, come from `state.endings`, which holds
each skip's `AttributeSkip` too. Analytics (`attributes_changed`) reports which skip kinds occurred.

## Progress

`Scanning` frames count items found and folders listed; `ChangingAttributes` frames count items done of items found,
bytes zero both ways (the frontend hides the byte row, and `eta.rs` falls back to the files axis). Both go through
`emit_progress_via_sink`, so rates, ETA, and raised totals come for free. Pause parks and Cancel lands at every item and
every folder the scan lists (`stop_or_park_async`).

## The dialog's summary

`summary.rs`: `Operations::attributes_summary(volume_id, items, cancel)`, what the Change attributes dialog shows before
anything changes. Top-level items only (what's inside a folder shows nowhere until the operation runs), read several at
once (16, capped by `max_concurrent_ops`), each `read_attributes` (a link is counted, never read through) then
`attribute_model_at`. The fold, pure and unit-tested:

- Bits: the mode as two masks (`mode_on`: every item with a mode wears it; `mode_mixed`: some do), each flag and DOS
  attribute as a `BitSummary` (`on` / `off` / `mixed`). DOS read-only folds over FILES only (`None` with no file), as
  `AttributeChange::target` never writes it on a folder.
- What can change: the INTERSECTION of the counted items' models, so the dialog offers only what every item takes;
  `can_change_mode` also needs an item with a mode (an SMB share has none).
- Left out: an item whose own model is `Unavailable` is counted `left_out` while others can change; with nothing else
  counted, its reason becomes the whole answer's `unavailable`. A backend with no attributes at all and a path a route
  serves answer `NotSupportedHere` without a read per item. The start counts such an item `unavailable` and changes the
  rest (§ "The start").
- `home_folder`: the start guards' own rule (`home_folder.rs`), for the dialog's caution before a recursive change.
- A cancel (the dialog closed) or an unregistered volume answers `None`; the app wraps the call in a 30 s deadline and
  cancels the token once it answers, so a detached read stops too.

## Known limits

- A backend whose listing names no node (SMB, SFTP) can't tell a swap between the scan and the read; the read's identity
  still guards the write.
- **On a network share, "never through a link" doesn't always hold**, and the change then lands on what the link leads
  to, journaled and undoable. On a share the OS mounted, without a direct connection, every link but one back up its own
  path reads as its target, and the walk goes in. Over the direct connection a link inside a folder is told apart, but
  one picked itself isn't on Samba before 4.22, nor any on a share with `wide links` that leads to the folder beside it.
  Nobody is asked first, as a delete is (`../../DETAILS.md` § "Links a share hides"): nothing is removed here. The full
  answer is the SMB3 POSIX extensions (#2062); evidence: `crates/cmdr-smb/DETAILS.md` § "Changing attributes".

## Tests

`walk_tests.rs` (reach, skips, journal rows, swaps, links), `walk_order_tests.rs` (access order and its undo),
`start_tests.rs` (refusals, cancel, pause), `skips_tests.rs`, `summary_tests.rs` (the dialog's summary),
`local_tests.rs` (the real disk; macOS: a Locked file chmodded and still Locked), and `real_image.rs` (the mount wall on
a real APFS image, `pnpm check disk-images`), plus the generated write sequences: a change and its undo, among copies,
moves, and deletes, under an interrupt at any volume call, judged by the step oracle's attributes clauses
(`crates/cmdr-operations/src/fuzzing/DETAILS.md` § "Attribute steps").
