# Delete and trash (frontend)

Delete or trash: confirmation, scan preview, and progress (`TransferProgressDialog`). Backend counterpart:
`crates/cmdr-operations/src/delete/CLAUDE.md`.

## Files

- **DeleteDialog.svelte**: the confirmation (list, scan stats, banners, a trash switch hidden wherever permanent is
  forced), confirm, and Shift-hold. Role: `dialog` (trash) or `alertdialog` (permanent).
- **delete-scan-state.svelte.ts** (+ test): scan preview, online-only answer, home-folder refusal.
- **delete-dialog-utils.ts** (+ test): pure title, path, and symlink-notice helpers.
- **TrashCompleteToastContent.svelte** + **trash-undo.ts** (journal rollback, worded; `edit.undoTrash`) +
  **go-to-trash.ts** (toast button + `file.goToTrash`).
- **already-gone-toast.ts** + **AlreadyGoneToastContent.svelte**: the note for items already gone. DETAILS § Edge cases.
- **ask-finder.ts** + **AskFinderOffer.svelte** + **TrashRefusedToastContent.svelte**: "Ask Finder to delete" (#164).

## Must-knows

- **F8/Shift+F8 only set the INITIAL mode; the user flips it in-dialog.**
  `DualPaneExplorer.openDeleteDialog({ permanent })` reads `supportsTrash` off the source `VolumeInfo`.
- **Holding Shift over an F8 dialog upgrades it to permanent until release; Shift NEVER demotes**, and a Shift+F8 dialog
  ignores the hold. Keep `blur` clearing the hold, or a window switch strands the dialog on "Delete permanently", and ❌
  keep the `keydown`/`keyup` listeners in the CAPTURE phase: `ModalDialog`'s overlay stops keydown, so a bubble-phase
  listener never sees the hold. DETAILS § Shift-hold upgrade.
- **F2 / Background only TRASH, ❌ never delete**: shown only while the FINAL `isPermanent` is false;
  `onConfirmInBackground` takes no mode. People press `confirmFromUser`. `../transfer/DETAILS.md` § "Starting in the
  background".
- **`DeleteDialog` must forward `sourceVolumeId` into `startScanPreview`**, or a non-local volume (MTP, SMB) runs the
  local-FS walker and sticks at "0 files".
- **`supportsTrash` drives the mode** (per volume, DETAILS § "Which volumes have a trash"). When false, the dialog
  forces permanent with a banner. So does "Use the trash" off, set once in
  `../../file-explorer/pane/dialogs/trash-preference.ts`, ❌ never in an opener.
- **Online-only cloud content opens the PERMANENT delete, with its own banner** (`cloudOnlineOnly`: `'all'` or
  `'mixed'`): trashing an evicted file downloads it first, so `openDeleteDialog` asks `trashRoutingForPaths` and drops
  `supportsTrash`. ❌ That rule is Rust's (`delete/cloud_trash.rs`); an answer that never lands keeps the trash. A
  FOLDER's verdict arrives MID-SCAN (`cloudFolderMayHoldOnlineOnly` → `onlineOnlyFound`), always as `'mixed'`: the
  dialog flips live, and a confirm pressed first WAITS, then hands the dialog back, saying so. DETAILS § Cloud storage.
- **Confirm AWAITS `startScanPreview`**; Cancel stays live; ❌ a cancelled confirm never deletes. DETAILS.
- **A permanent delete waits for the WALK in the BACKEND** (`scan_bridge::await_claimed_preview`), consuming the cached
  result. **Trash is the one operation that doesn't wait**: `trashItemAtURL` is atomic per top-level item, so
  `trash_files_start` frees the preview outright, and the FE renders no bar from the scan's expected totals. DETAILS §
  Scan-preview detail.
- **A trash is undoable, a delete never is.** Its toast carries Undo and "Go to trash", both needing the journaled op id
  (no id → plain sentence). ❌ Never add a permanent delete there: it shows after EVERY trash, one misclick from the one
  op no rollback reverses. "Skip confirmation" skips a TRASH dialog only
  (`../../file-explorer/pane/dialogs/confirmation-skip.ts`).
- **A partly refused trash never reads as a clean success**: `refused` on the completion drops the toast to `warn` and
  raises a second naming what stayed (`composeTrashRefusedToast`). ❌ Nor a failure: what went IS trashed, and Undo must
  stay reachable.
- **The trash is PER VOLUME** (`get_trash_dir`). Reveal through `revealFileInBestPane`: a trashed dotfile with hidden
  files off makes `moveCursor` throw. DETAILS § Undo and go-to-trash.
- **`TransferProgressDialog` is shared** (`'delete' | 'trash'`).
- **Items a delete can't remove whole get no Delete** (`scan.blockedSources`). DETAILS.
- **After delete, the cursor keeps its row**, or its index (clamped) once the row is gone
  (`pane/listing/listing-diff-sync.svelte.ts`).

## Backend touchpoints

`delete/trash.rs`, `delete/walker.rs` + `delete/volume_walker.rs`, `delete/cloud_trash.rs` (routing). The MCP
`initiate_delete` tool opens this dialog (`delete-confirmation`).

Depth: `DETAILS.md`.
