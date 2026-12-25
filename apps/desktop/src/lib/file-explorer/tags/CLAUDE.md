# Tag editor and tag filter

The ⌃T popover at the cursor row (also "Tags…" under the right-click menu's color circles) and its rename dialog (⌘R).
Backend: `apps/desktop/src-tauri/src/file_system/DETAILS.md` § "Named tags: the tag editor".

## Module map

- `tag-editor-model.ts`: the pure rules (rows, tri-state, Space's cycle, filtering, the edits Return sends).
  `tag-key.ts`: the name key, mirroring Rust's. `tag-rename-model.ts`: the merge color and color names.
- `TagEditorPopover.svelte`, `TagRenameDialog.svelte`, `TagEditToast.svelte` (the apply's Undo), `TagEditorHost.svelte`
  (renders the two from `pane/dialogs/tag-editor-slots.svelte.ts`). `tag-editor-opener.ts`: ⌃T's read of the press.

- "Filter by tag…": `tag-filter-model.ts` (rows, order, the pattern a pick writes), `TagFilterPopover.svelte`,
  `TagFilterHost.svelte`, `tag-filter-opener.ts`. `TagOptionRow.svelte` is the row both popovers list.

## Must-knows

- **Return never creates a tag**: with text it picks the existing match, empty it applies. Creating is the explicit row
  or ⌘Return, so a typo can't make a near-duplicate.
- **Changes stay staged until Return**: one `edit_tags` call, one write per file, ONE undoable operation.
- **Dot-or-pill is ONE predicate**, `selection/system-color-tags.svelte.ts`'s `isSystemColorTag`, which the Tags cell
  uses too. ❌ Don't add a second color-name check.
- **The field's keys resolve to ONE action** (`keyAction` in `TagEditorPopover.svelte`): bare keys through a lookup,
  ⌘Return and ⌘R by their whole combo (`formatKeyCombo`), so a longer chord never fires them. A new key is a new entry,
  ❌ not another `else if`.
- **The popover counts as an explorer overlay** (`isConfirmationDialogOpen`), so the panes' keys and file commands wait.
- **The tag filter keeps no picks**: they're the pane's quick filter pattern (`../pane/DETAILS.md` § "Filtering by
  Finder tags"). It writes nothing to files, so a pick counts at once and Esc keeps it.
- The rename runs in the house progress dialog (`operationType: 'tag'`), so Stop and Undo come with it.

Depth: `DETAILS.md`.
