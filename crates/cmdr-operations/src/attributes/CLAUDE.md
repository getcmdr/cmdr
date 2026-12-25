# Change attributes

`Operations::start_change_attributes`: a managed, journaled, undoable change of the mode, macOS flags, or DOS attributes
of the selected items and, with `AttributesConfig::inside`, of what's inside the selected folders. The per-bit change
and each item's exact target are `cmdr_fs::metadata::AttributeChange`'s (`crates/cmdr-fs/DETAILS.md` § "Changing
attributes"); the undo is `cmdr-operation-log`'s (§ "An attributes change restores the exact prior state").

## Files

- `start.rs`: the up-front refusals (unregistered volume, a routed path, a selection where NO item can change) and the
  managed lifecycle. `scan.rs`: the Scanning phase. `walk.rs`: the access-ordered write, journal, notify, progress.
  `skips.rs`: a refusal's typed skip. `summary.rs`: the dialog's read of the selection before anything changes.

## Must-knows

- **A link is counted, never followed or changed; another drive inside (a mount point, or what
  `Volume::leads_to_another_drive` says: an SMB DFS link) is counted (`OtherDrive`) and never entered.** Descend only
  `EntryKind::Directory` (❌ never `is_directory`); where `listings_mark_links()` is false, ask `entry_kind`.
- **Access order**: a folder its owner can't enter (no `r` or `x`) is written BEFORE its contents, then listed; every
  other folder AFTER them. ❗ Rows go to the history in write order: the undo's `seq DESC` is only access-safe that way.
- **Recorded a chunk ahead** (`journal::IntendedWrites`), ❌ never after its write: a crash would lose the undo. ❗ Read
  each item AGAIN right before its write, since the rest of the chunk, or a pause, sits between.
- **A refusal is a counted skip** (`AttributeSkips` on the completion), mapped from the `VolumeError` variant and errno
  CLASS plus the item's read state (`EPERM` on a Locked item is `Locked`, else `NotOwner`), ❌ never a message. Only a
  transport fault (the volume left) fails the op.
- **What resulted is journaled**: the write's re-read, also on a refusal that reports `resulted: Some`.
  `Volume::write_attributes` never notifies, so the walk calls `rollback::notify_modified` after every change.
- **Cancel keeps what changed** (`RollbackSupport::AttributeChange`); History undoes it.

Depth: `DETAILS.md`.
