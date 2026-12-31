# Change attributes dialog

TC's "Change attributes": the mode grid, macOS Locked and Hidden, the DOS four, "Also change what's inside". The
operation itself is `crates/cmdr-operations/src/attributes/CLAUDE.md`.

## Files

- `ChangeAttributesDialog.svelte` the dialog; `PermissionGrid.svelte` the 3×3 grid (one Tab stop, arrows inside).
- `attributes-form.ts` the pure state model: tri-state controls, octal and symbolic readouts, the change to send, and a
  tool's prefill (`withPrefill`, `parseChangeRequest`).
- `overview-read.ts` how the dialog reads its selection (`OverviewRead`; `overviewReadForPress` binds a pane's press).
  `attributes-copy.ts` the "nothing can change here" sentence per answer.
- `attributes-outcome.ts` what a finished run says (count, then one sentence per skip reason), for the toast and the
  done state; `attributes-undo.ts` + `AttributesCompleteToastContent.svelte` the toast's Undo.
- Entry and run (outside this folder, DETAILS § "Entry points"): `file.changeAttributes` (also from the
  `initiate_change_attributes` MCP tool, prefilled) → the pane's opener → its dialog slot → the progress dialog
  (`transfer-dispatch.ts` routes `attributes` to `changeAttributes`).

## Must-knows

- **Only touched controls change anything.** Each control is `untouched | on | off` over a tri-state start; a box
  clicked back to its start is untouched again. ❌ Never send a bit nobody touched: two files' different modes must
  survive.
- **The frontend never computes a file's result.** It sends the per-bit change; Rust applies it per item.
- **The boxes are CONTROLLED by the form**, ❌ never `bind:checked`: Ark can't cycle back to mixed. `onCheckedChange`
  ignores Ark's boolean and cycles the form a microtask later (`#lib/ui/DETAILS.md` § Checkbox).
- **The read is Rust's aggregate** (`get_attributes_summary`): ❌ never a state per item over IPC. The dialog owns WHEN
  (mount, cancel on close); its opener owns WHAT (`read`).
- **The run is a transfer-shaped operation**: `TransferOperationType` `attributes`, items counted (folders included), no
  bytes. ❗ Every op-type `select` in the catalogs and every op-type `Set` falls through SILENTLY to another op's words
  (a missing arm titles the progress "Moving to trash…"): a new arm is a grep, pinned by tests. DETAILS § "The run".
- **Return presses Change only through `isDefault`**: ❌ no dialog-wide Enter handler (it would confirm from a focused
  Cancel). Pinned by `ChangeAttributesDialog.return-safety.svelte.test.ts`.

Depth (the octal rules, the mixed rendering, the cautions): `DETAILS.md`.
