# Delete + trash

Local and volume deletes, and OS-native trash.

Shared state, cancel, ETA, and settle contracts: `../../CLAUDE.md`. Copy + move: `../transfer/CLAUDE.md`. Frontend:
`apps/desktop/src/lib/file-operations/delete/CLAUDE.md`.

## Files

- **`walker.rs`** (local) and **`volume_walker.rs`** (any `Volume`, its scan in `volume_scan.rs`), routed by
  `../local_start.rs`. The volume scan asks `authoritative_listing` before every `list_directory`; deletes batch per
  `delete_batch_size`. DETAILS § "Volume-delete internals".
- **`outage.rs`**: waits out a dropped share. ❗ A re-run re-checks the entry (kind, size); a mismatch stops the delete
  (`ChangedWhileDisconnected`). ❌ No `through_outages` around a delete. DETAILS § "Waiting out a dropped share".
- **`trash.rs`**: the batch (per-item progress, cancel; a refused item emits `Failed`); the OS arms in `trash/platform/`
  (❌ keep macOS's `trash_dir_for_path` ancestor walk, DETAILS § Where a trash is).
- **`cloud_trash.rs`**: `routing_for_selection()` behind the `trash_routing_for_paths` command. DETAILS § "A trash of
  online-only cloud content becomes a delete".
- **`volume_start.rs`**: a volume delete's managed `async` lifecycle. DETAILS § "The volume delete's own lifecycle".
- **`packed_sweep.rs`**, `packed_trash.rs`: a compress's originals (`packed_by`), ❌ by no walker: only what its archive
  holds. `undated_originals.rs`: a move's, on a person's word (❌ no path from outside).
- **`already_gone.rs`**: an already-gone item is done, ❌ never `SourceNotFound`: top-level, past a preview
  (`MissingSource`), mid-walk (only a POSITIVE `NotFound`). DETAILS § "An item that's already gone is done".

## Must-knows

- **Files first, then directories deepest-first**, so `remove_dir` always finds an empty one. **Not rollbackable**:
  Cancel stops further deletes.
- **Both walkers reuse the scan-preview cache via `config.preview_id`** and emit identical events; on a hit an initial
  `phase: Deleting` event keeps the FE's denominator right.
- **A `preview_id` alone authorizes nothing.** The LOCAL walker deletes `scan_result.files` as is, so bind with
  `take_cached_delete_scan` (sources AND a delete-purpose walk); ❌ never skip it.
- **A symlink is a LEAF to the volume walker**: descend only an `EntryKind::Directory` (`EntryKind::of`,
  `Volume::entry_kind`), ❌ never `is_directory` or a preview's word (both follow links); ❌ nor a listing that hides
  links (`../share_links.rs`). DETAILS § "A link is a leaf".
- **A delete reaching a mount point refuses WHOLE, up front** (`MountedVolumeInside`), in both walkers and the delete
  preview, and right before deleting. DETAILS § "A mount is a wall".
- **Never the person's home folder or one holding it** (`../home_folder.rs`). DETAILS § "The home folder stays".
- **What can't go refuses the delete WHOLE, up front** (`unwritable_folders.rs`), in both walkers.
- **An item in the trash is never trashed** (macOS says "done"): `trash::move_to_trash_with`, ❌ not `platform`'s.
- **❌ Never resolve a top-level source's type with `.unwrap_or(false)`.** Hand the `Option` to `scan_volume_recursive`,
  which propagates a failed probe.
- **Trash has no scan phase**: it's atomic per top-level item, so progress tracks items. A PARTLY refused batch still
  COMPLETES, carrying `refused` (each reason counted), ❌ never `None`. `may_be_deleted` is gone, ❌ not refused.
- **ONLINE-ONLY content (`SF_DATALESS` in `~/Library/CloudStorage/<domain>/`, Windows' Cloud Files recall bit) trashes
  as a permanent delete**: trashing an evicted file DOWNLOADS it first. ❌ Never route on the folder alone (routing an
  ordinary file is data loss), ❌ never on the refusal; all-or-nothing. A FOLDER is answered by the scan preview's walk
  (`OnlineOnlyWatch`), ❌ no second walk. DETAILS.
- **A refusal carries a typed `TrashRefusalKind`, from the OS's CODE**, ❌ never its words. ❗ Windows' Shell DELETES
  what it can't recycle: ❌ keep all three walls (DETAILS § Windows).
- **A cloud drive refuses our trash** (#164, #166): iCloud's own trash first, CarbonCore (❌ not online-only: it
  downloads), Finder ONLY with `FinderFallback::On`. ❌ No `TrashNotWritable` for a missing Trash. DETAILS.
- **A test that really trashes holds `testing::TrashCleanup`** (`docs/testing.md`).
- **No `fsync` here; ❌ never a global `sync(2)`**.
- **A scan bailing with `Err(Cancelled)` emits no `write-cancelled`; its top-level caller does**
  (`emit_cancelled_if_aborted`).

Depth: `DETAILS.md`.
