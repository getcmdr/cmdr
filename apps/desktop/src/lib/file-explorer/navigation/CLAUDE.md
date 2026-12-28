# Navigation

Back/forward history, path resolution, paged keyboard shortcuts, and the pane's volume chip.

## Module map

- History: `navigation-history.ts` (immutable stack), `history-cursor.ts` (each entry's cursor),
  `real-folder-history.ts` (newest non-snapshot entry). Paths: `path-navigation.ts`, `path-resolution.ts`,
  `root-folder.ts`, `keyboard-shortcuts.ts`.
- `VolumeBreadcrumb.svelte` is the CHIP, hosting `VolumeChooserMenu.svelte` (the switcher) and `FavoritesMenu.svelte` +
  `favorites-menu.svelte.ts` (⌃D). Plus a helper per concern (grouping, disk space, connection state, eject, labels).
- Drive status: `drive-status.ts` (the pure rules), `drive-statuses.svelte.ts` (facts and actions, one per pane),
  `DriveStatusButton.svelte` (the bar's button, its words timed by `status-dwell.svelte.ts`).
- `BreadcrumbPath.svelte`: the bar's path, also sync's.
- `row-menu.ts`: the ONE list of a row's actions, for every door. `server-row-actions.ts` runs the server ones.
- `row-letters.svelte.ts` + `RowShortcutField.svelte`: every row's A–Z letter and its capture.

## Must-knows

- **History pushes on listing success AND failure.** Drop the `listing-error` branch and a TCC-restricted folder stays
  out, so `Cmd+[` jumps back two.
- **Callers holding per-entry resources need `push()`**: only it returns `droppedEntries`.
- **`resolveValidPath` stops at a scheme path's floor and RETURNS it**, never `~`, `/`, or `null`: a remote path can
  answer no probe, so a plain walk lands on the boot disk.
- **❗ Pass `volumeId` wherever the walk should stay on the pane's volume**: without it every probe asks the boot disk
  (DETAILS § `path-resolution.ts`).
- **A volume-switch correction has two gates**: ONE global `correctionGen` (❌ not one per pane), plus its pane's token
  and position, so it never moves a pane off a later navigation.
- **The pane's volume is `pane-volume.ts::paneVolumeOf`** (DETAILS § The switcher). ❌ Never the path alone for a share.
- **Read `connectionState` through `connection-state.ts`'s predicates, ❌ never `!= null`**: four backends carry one,
  plus a `saved` row. `showsDisconnect` means REGISTERED, so both sign-in states are IN and only `saved` isn't.
- **`detachControlFor` decides EVERY detach control** (whether, word, glyph, `runDetach` action); ❌ never re-decide in
  a component (DETAILS § Eject button). It reads a SERVER by volume ID (`isServerPlaceRow`, ❌ never
  `category === 'network'`) and a PHONE by `deviceReadiness`.
- **`wordEjectRefusal(e)` words every eject refusal** from `errors.eject.*`; ❌ never `String(e)` or `diskutil` stderr.
  `wordUnmountRefusal` names holders; an empty scan ❌ never says "nothing is using this drive" (DETAILS § Eject
  button).
- **The Network group's rows are the LISTING's**, filtered by `belongsInSwitcher`, plus the Servers row this dir
  synthesizes. ❗ No `listSavedServers()` fetch: the row carries `pinned`.
- **Favorites show in TWO places from ONE controller**: ⌃D and the switcher's section both build rows with
  `createFavoritesMenu` + `FavoriteRowLabel` and open via `open-favorite.ts`; ❌ no second row builder. Mutate ONLY via
  `#lib/tauri-commands/favorites.ts` (bare ids: `stripFavoritePrefix`).
- **❗ What a drive says and offers is decided ONCE**: words in `drive-status.ts`, actions in `row-menu.ts`. The bar,
  the switcher, and the palette only show them (DETAILS § Drive status).
- **❗ The chip holds ONE `openMenu`**, the status button's counted in (`noteBarMenu`), so two can't be up: each reports
  through `onOpenChange`, and `isHeaderMenuOpen()` is the single answer the panes suppress keys on. ❌ No second source
  of truth.
- **❗ ONE `createRowLetters` per surface**, shared with its favorites controller. Read `getRowShortcuts()` by row id,
  ❌ never a row field (DETAILS § Picker letters).
- **Favorite inline editors own keystrokes**: preserve `isEditing()` and input `stopPropagation()`. The rename `<input>`
  holds four guards; drop any one and it leaks.
- **❗ EVERY menu here is the house `Menu`** (`#lib/ui/DETAILS.md` § Menu), row actions included. ❌ Never a key
  handler, highlight index, or `getBoundingClientRect` here; a chip menu's `onKey` claims only the SWAP keys.

Architecture, flows, and decisions: `DETAILS.md`. Read it before any non-trivial work here.
