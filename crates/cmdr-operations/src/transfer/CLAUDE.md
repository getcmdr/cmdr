# Transfer (copy + move)

Up: `../../CLAUDE.md`. Frontend: `apps/desktop/src/lib/file-operations/transfer/CLAUDE.md`.

Local: `copy/`, `move_op/`, `copy_strategy.rs`. Cross-volume facade: `transfer::volume::<item>` (`volume/CLAUDE.md`).
Drivers: `transfer_driver/CLAUDE.md`. Depth: `DETAILS.md`.

## Streaming, cancel, and diagnosis

- **EVERY write stages, local included**: bytes land on a `.cmdr-tmp-<uuid>` SIBLING, then one same-directory rename.
  Local-FS uses `overwrite::stage_and_land_file` (❌ never straight to the destination); cross-volume asks
  `resolve_staging`. A non-overwrite landing REFUSES an occupied destination, a move's renames included
  (`move_op::rename_onto_free_name`); ❌ only a name the CALLER claimed earns `land`'s clear-and-rename
  (`staged_write::LandingName`).
- **An explicit leaf (`TransferLeaves`) applies before conflict/identity checks**, on every engine; never copy then
  rename. DETAILS § "Named destinations".
- **A source that would land on ITSELF is a duplicate, ❌ never a conflict**: settled by `dev+ino` per TOP-LEVEL source.
  DETAILS § "Self-collision".
- **A symlink is a LEAF to a same-volume move (across volumes a move follows most, a copy carries or leaves it:
  `links_left_out.rs`, `volume/link_carry.rs`) and to every copy's DESTINATION**: ask `validation::is_real_directory` /
  `Volume::entry_kind`, ❌ never `Path::is_dir` / `Volume::is_directory`. DETAILS § "Symlinks are opaque to a move".
- **An Overwrite by a link asks where it leads** (`../removal/replace.rs`): ❌ never bypass the resolvers.
- **A ledger entry carries its landed identity, ❌ not the source's date** (`../ledger.rs`): local = size + `(dev,ino)`,
  volume = size, landed date, version. DETAILS § "What the in-flight ledgers record".
- **A reversal RECHECKS each entry right before acting, ❌ never a batch** (`../reversal.rs`): changed or unprovable ⇒
  leave it, report it on `write-cancelled`; a move-back never overwrites an occupied source. The `Drop` net rechecks by
  itself; ❌ don't route it through `reversal.rs` (module cycle). § "What a reversal does with that identity".
- **A move's source delete removes the LEDGER of what it copied, ❌ never the tree** (`source_sweep.rs`; DETAILS §
  Durability): what arrived mid-move keeps its original (`AppearedDuringMove`), as do one saved over since
  (`../removal/stamp.rs`, `../mounted_dates.rs`) and one that failed (`../carry_on.rs`).
- **❌ No `._name` merges ahead of `name`, no bare `remove_dir`** (`merge_sidecars.rs`).
- **A MERGED move is NOT rollbackable, and a cross-FS move journals FINAL paths, never staging ones**
  (`note_not_rollbackable`; `JournalDestUnder` rebases, created-dir rows included).
  `crates/cmdr-operation-log/DETAILS.md` § "Why a directory merge isn't reversible".
- **Created-dir rows journal on EVERY terminal path**: a cancel keeps the dirs it filled. ❌ A new `copy/` arm commits
  through `commit_journaling_created_dirs`, never bare; `move_with_staging` is the ONE exception. DETAILS § "Who may
  commit a `CopyTransaction` bare".
- **Cross-volume copy parks and yields between chunks** (`CheckpointStream`), ❌ no release/reopen. TWO opt-ins, ❌
  don't merge: SOURCE read-yield (MTP + SMB) is unbounded, DESTINATION write-yield (SMB) is capped, and a single-shot
  write is exempt from its floor.
- **Every phase announces itself to `transfer_probe.rs`, on ALL THREE streaming paths**: ❌ no `.await` without a phase,
  ❌ never derive a stall from FE timing. A new streaming path owes BOTH `register_operation` and a `CURRENT_TASK_PROBE`
  scope, plus a `MergeCtx.probe` if it opens a `FileWindow`. DETAILS § "The stall signal".
- **Cancel has TWO tiers, and ❌ nothing a user clicks reaches tier 2.** Tier 1 travels via `on_progress` so the BACKEND
  deletes its own partial; ❌ never race a write against it. Tier 2 (`backend_abort`) skips cleanup. A cancel AND the
  concurrent driver's first failure fire `state.stop_work` (it DRAINS, ❌ never drops); only the intent tells them
  apart. DETAILS § "Two tiers of cancel".
- **Retry is per-FILE** (`retry.rs`, reset only by its own NEW bytes): ❌ never higher, ❌ never on a `Cancelled`;
  cut-off landings RESUME. Lost servers and busy sync apps are WAITED for (`volume_outage.rs`); ❌ only re-runnable
  calls use `through_outages`. Volumes: `WriteOperationState::volume`. **The stall watchdog is GATED** (liveness `Dead`,
  SMB only, AND `STALL_ABORT_AFTER`): ❌ never collapse the AND.
