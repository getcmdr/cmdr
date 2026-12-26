# Selection display components details

Depth for the status-bar / header components. `CLAUDE.md` holds the must-knows.

## `selection-info-utils.ts` exports

- `formatSizeTriads(bytes)`: splits a byte count into digit triads, each tagged with a `tierClass`. The inter-triad
  separator follows the active locale (`getGroupSeparator` from `#lib/intl`), so byte grouping matches localized counts;
  see [`#lib/intl/DETAILS.md`](../../intl/DETAILS.md) (Decision 4, the en-US comma vs old thin-space change).
- `formatSizeForDisplay(bytes, { unit, format })`: single entry point used by views and the status bar. `unit: 'bytes'`
  delegates to `formatSizeTriads`; `unit: 'dynamic'` picks the friendliest unit per value ("1.02 MB");
  `unit: 'kB' | 'MB' | 'GB'` forces a fixed unit so a mixed-size directory reads apples-to-apples. Returns one
  tier-tagged span (or one per digit triad in bytes mode). Tier color tracks the underlying byte magnitude in every mode
  via `dynamicTierIndex(bytes, format)` from `format-utils.ts`. The kilobyte label casing (`kB` vs `KB`) follows
  `format`.
- `colorizeSize(size)`: wraps a `TieredSize` (`formatByteSizeTiered` from `#lib/units`) in its `sizeTierClasses` span,
  for HTML strings (tooltips, error copy). The tier comes with the size, never from its unit word, which is translated
  copy (`common.sizeUnit.*`).
- `formatDate(timestamp)`: Unix seconds → `"YYYY-MM-DD HH:MM:SS"` local time.
- `buildDateTooltip(entry, formatter, displayed)`: returns `{ html }`, one line per date the entry carries (Created,
  Date added, Last modified; a missing date has no line), the `displayed` one (`displayedDateColumn`, in
  `../displayed-date.ts`) labeled through `fileExplorer.dateTooltip.displayedLabel`. Labels are HTML-escaped. Each
  timestamp is rendered via the `formatter` callback (the caller passes `formattedDate` from
  `reactive-settings.svelte.ts`), its segments wrapped in age-tier `<span>`s so the tooltip picks up the active date
  palette. The callback keeps the util pure (no reactive imports); the `tooltip` action accepts `{ html }` directly. The
  Full date cell passes it as a lazy `html` function, built only on hover.
- `getSizeDisplay(entry, isBrokenSymlink, displaySize?, formatOpts?)`: returns triads array, `'DIR'`, or `null`. A
  broken symlink is the ONLY entry state that suppresses the size; nothing infers "no access" from metadata. ❌ Don't
  reintroduce a permission-denied guess from `permissions === 0 && size == null`: `FileEntry::new` defaults
  `permissions` to `0` and every non-local backend (SMB, archives, MTP, the git virtual listings) leaves it there while
  directories carry no `size`, so that shape matches EVERY remote folder. It's also unreachable in the honest direction:
  a local entry's `permissions` is `metadata.permissions().mode()`, which always carries the file-type bits (`S_IFDIR`,
  `S_IFREG`), and an entry that can't be stat'ed is dropped from the listing. Pinned by
  `SelectionInfo.zero-permissions.test.ts`.
- `isBrokenSymlink(entry)`: `entry.isSymlink && entry.iconId === 'symlink-broken'` (not filesystem flags).
- `formatNumber`, `calculatePercentage`: selection summary helpers. `formatNumber` delegates to `formatInteger`
  (`#lib/intl`), so counts group per the active locale. Count + noun formatting goes through
  [`#lib/utils/pluralize`](../../utils/pluralize.ts).
- `formatSizeText(bytes, { unit, format })`: the same answer as `formatSizeForDisplay`, joined into one plain string,
  for a surface that can't carry the tier spans. Only consumer today is the native context menu's header line (below).
- `sizeTierClasses`: `['size-bytes', 'size-kb', 'size-mb', 'size-gb', 'size-tb']`. CSS rules for these live in the
  consuming view, not here.

## Context-menu header (`context-menu-target.ts`)

The file context menu's first line names what the menu is about to act on (`photo.jpg · 2.1 MB`, or `3 items · 3.2 MB`
when the right-click landed inside the selection). Rust decides WHICH of those two shapes to draw, from the one fact it
owns — how many paths the menu will act on — and this module supplies every word and digit that goes in. Backend side:
`apps/desktop/src-tauri/src/menu/context_menu_header.rs`, which also carries the IPC struct `ContextMenuTarget` this
fills.

- `contextMenuSizeBytes(rows)`: the byte total for rows the caller HAS, each counting its backend `shownSize` under the
  size setting (what its Size cell shows). `null` for no rows, for any folder among them, or for any row whose size
  hasn't arrived — see the decision below.
- `contextMenuSelectionSizeBytes(stats)`: the same answer for a right-click inside a normal pane's selection, off the
  `ListingStats` the status bar already reads. A pane can't hand over its rows (a 500k-row listing lives outside
  reactivity by design), so the backend's totals stand in, under the same folder rule. Honours
  `listing.sizeDisplayMode`, so the header agrees with the selection summary.
- `contextMenuSizeText(bytes)`: `formatSizeText` plus the two live settings, or `undefined` for "show no size" — which
  is what `showFileContextMenu`'s `target.sizeText` means when omitted.
- `contextMenuCountText(count)`: the count worded for the active language, from `fileExplorer.contextMenu.itemCount` (an
  ICU plural) with `formatInteger` supplying the grouped digits. `undefined` below two, mirroring Rust's own rule that
  one row shows its filename instead.

Callers, and what each can answer: `pane/input/pane-pointer.ts` (this row's size, or the pane's selection total through
the `getSelectedFilesTotalSize` dep), `pane/search-results/SearchResultsView.svelte` (its snapshot holds its own rows,
so `snapshotContextMenuRows` feeds `contextMenuSizeBytes` for both the one-row and the multi-row case), and
`search/SearchDialog.svelte` (always one row, so it sends no count text).

**Decision**: every number in the header crosses IPC ALREADY RENDERED — the count as well as the size — and Rust formats
neither. **Why**: all three things a reader would notice are locale-dependent and all three live on this side. A size
needs `appearance.fileSizeFormat` (binary vs SI) and `listing.sizeUnit` (dynamic or fixed), which only
`#lib/units/byte-size.ts` honours. A count needs the active locale's grouping separator (`12,345` against `12.345`) and
its plural category, which `#lib/intl` has and `crate::intl`'s `menu_t` deliberately does not: it is a table lookup with
no ICU and no number formatting, and a native label that seems to need a plural is a label to reshape. Composing either
half in Rust would be a second, worse implementation drifting from the pane's own status bar and size column with both
on screen at once — and the plural gap is not hypothetical: "two or more needs no distinct form" happens to hold for the
11 locales shipping today and breaks the moment a Slavic one lands, since Polish and Russian both need a separate paucal
form for 2–4. What stays in Rust is the COUNT ITSELF, `context_paths.len()`, because the number of targets is what
decides filename-vs-count and it has to be the number the menu's actions will use. A `countText` is the wording for that
branch, never the reason to take it.

**Decision**: when no wording arrives for a multi-row menu, the header falls back to the bare number (`3 · 3.2 MB`).
**Why**: it is a defensive branch no caller should reach, so the bar is "never wrong" rather than "always pretty". The
bare number keeps the one fact the line exists for — that the menu acts on more than the row under the pointer — and
can't be mistaken for a filename. ❌ Not the primary filename, which would restate the exact ambiguity the header
removes; ❌ not the size alone, which would drop the count silently.

**Decision**: no size at all rather than a stand-in, whenever the answer wouldn't be honest. **Why**: a folder's size is
its subtree's, which the index may still be walking — the pane deliberately shows `<dir>` rather than a number for
exactly that reason, and a header that guessed would contradict it on screen. Same for a row whose size hasn't arrived,
and for a selection holding a folder: a partial sum understates the pile silently, and `0` reads as "empty". The header
then shows the name or the count alone, which says less but nothing false.

## `TagDots.svelte` + `tag-dots-utils.ts`

The colored Finder-tag cluster shown at the right edge of the Name cell in both views (and gated by the
`listing.showTags` setting). `TagDots.svelte` is pure presentational; all logic is in `tag-dots-utils.ts`:

- `tagDotsModel(tags)` → `{ dots, overflowCount, label }`. Drops colourless tags (color 0) from the dots but keeps every
  tag name in `label` (the cluster's `aria-label` / `title`). Up to three colored tags show that many dots; beyond that,
  two dots plus a `+N` chip (`N = colored − 2`).
- `tagColorVar(color)` maps index 1-7 to the `var(--color-tag-*)` token (`app.css`, light + dark); each dot draws a 1px
  `--color-tag-border` ring so a pale fill (yellow) reads on white and the cluster survives the selection highlight.
- `tagClusterWidthPx(coloredCount)` is the reserved pixel width (gap + overlapping dot slots + optional chip), a pure
  function of the colored count. Brief mode is width-constrained, so `brief_columns.rs::tag_cluster_width` mirrors these
  constants to reserve room per row; Full mode needs no width math (Name is `1fr`). **Keep the two in sync.** The
  geometry constants (`TAG_DOT_SIZE`, `TAG_DOT_OVERLAP_OFFSET`, `TAG_CHIP_EXTRA`, `TAG_CLUSTER_GAP`) are exported and
  duplicated in the CSS literally; the dots overlap via negative margin, leftmost on top via descending inline z-index.

The circles are drawn by `TagDotCluster.svelte` (`aria-hidden`; the Tags column draws the same cluster from
`dotClusterModel`); `TagDots` wraps it with the accessible label and the hover tooltip. The wrapper takes the pointer (a
click still bubbles to the row) so the tooltip can show.

**Decision**: the Name cell's tooltip and label list EVERY tag by name, color tags included ("Red, Work"). **Why**: with
the Tags column off, every colored tag collapses into a dot (a named one in its own color), and a `+N` chip hides some
of them; only a full list recovers which tags those are. It's what Finder lists, and a screen reader or voice user needs
the words; "named tags plus a color count" would hide which colors. The row's spoken name carries the same list
(`../views/DETAILS.md`).

## Tag colors, dots, and pills (`tag-colors.ts`, `TagsCell.svelte`)

- **The rule**: `adjustTagColor(base, mode)` moves a base color by the least OKLCH lightness (hue and chroma kept) until
  `TAG_INK` (`#1a1a1a`) on it clears WCAG 4.5:1 AND APCA |Lc| 45 (the app's text floor) and it clears 3:1 against the
  pane (`--color-bg-primary`, `TAG_SURFACE`). A color that already passes stays. Light mode moves most (yellow darkens
  to `#b88f0c`; purple, blue, and red lighten so the dark ink reads); dark mode already clears all three.
- **Pinned in one place**: `app.css` holds the result as literal `--color-tag-*` tokens (the checker and the browser
  read CSS), and `tag-colors.test.ts` fails when a token drifts from `adjustedTagColors(mode)`. The Go checker also
  gates the WCAG parts (`non_text_states.go`: each token 3:1 on the pane, `--color-tag-ink` 4.5:1 on each token).
- **Pills**: 16px tall (`TAG_PILL_HEIGHT`), vertically centered on the dots' middle line, 1px `--color-tag-border`, 4px
  side padding, the name inside the color in `--color-tag-ink`; a colorless tag is a neutral pill
  (`--color-bg-tertiary`, `--color-text-primary`). The name uses the pane font, so `tagPillWidthPx` is the measurer's
  width. The last pill ellipsizes first when the track is narrow.
- **Dot vs pill** (`isSystemColorTag` in `system-color-tags.svelte.ts`, the one predicate the cell and the tag editor
  share): color 1-7 AND the name is that color's system name, in English ("Gray" or "Grey"), the UI language
  (`menu.tag.*`), or ANY language macOS ships. Finder writes the name in the macOS language at tagging time and keeps
  it, so "Piros" from a Hungarian Mac stays the red dot after either language changes. The every-language names come
  from Finder's own string table, read once at startup (`get_system_tag_color_names`; source and evidence:
  `crates/cmdr-file-tools/src/tag_editor/platform/macos_color_names.rs`), together with red's name on this Mac today
  (`currentRedTagName`, for the search dialog's `tag:` example). A named tag at a color ("Urgent" at red) is a pill.
- **Order**: dots first (capped to three, then two plus `+N`, like the Name cell), then pills; each group keeps Finder's
  order. The native menu's `SWATCHES` (`src-tauri/src/menu/tag_row/model.rs`) are NOT adjusted: they sit on the menu's
  surface and carry no text.

Data flow and the enrich/sweep wiring live in `../views/DETAILS.md` (the Finder-tags decision).

## `SelectionInfo.svelte` display modes

Four `$derived displayMode` values, each with its condition:

- `empty`: `stats.totalFiles === 0 && stats.totalDirs === 0`. Only the free-space readout shows; the left side stays
  blank, since the list's own empty state (`../views/EmptyFolderState.svelte`) already says why the pane is empty.
  Exception: a kind with `ListWords.countsEmptyList` (the Servers list) keeps its `countRows` line ("0 servers,
  networking is off"), the one thing its empty state can't say.
- `selection-summary`: `selectedCount > 0` (any view mode). Directory recursive sizes are included when available (from
  the drive index). The `hasOnlyDirs` branch shows size triads when `totalSize > 0`; when sizes are unavailable
  (indexing off), it falls back to dir count and percentage.
- `no-selection`: no selection, and Full mode OR no entry under the cursor: total file/dir counts. The second arm is
  Brief on a row with no item behind it (the Servers list's "Add server…" trailing row): with no name, size, or date to
  show, it says the count line rather than going blank. It keys on `entry === null`, ❌ never the list kind, so any kind
  with such a row gets it; the feed answers `null` there without an IPC (`selection-info-feed.svelte.ts`, a cursor past
  the entries). Pinned by `SelectionInfo.no-item-row.test.ts`.
- `file-info`: Brief mode, no selection, an entry under the cursor (`..` included): name, size triads, date.

A narrow pane drops the free-space readout first (`hidesFreeSpace`, measured by `useInlineSize`): under 440 px in
`file-info`, whose name, size, and date need the room, and under 300 px in every mode. It's the lowest-priority readout,
and the volume chip's menu still shows it. Why: at the 700 px window minimum (#1601) a file row pushed it past the pane
edge.

Stale-size hourglass detail: it flags possibly incomplete DIRECTORY sizes only (a file's size is always exact). In
`selection-summary` mode it keys on `isVolumeScanning(volumeId)` plus a selected directory. In `file-info` mode the
shared `getDirSizeDisplayState(recursiveSize, complete, stale, updating)` drives it, where `complete`/`stale` come from
the entry's `recursiveSizeComplete`/`recursiveSizeStale` and
`updating = isVolumeScanning(volumeId) || isVolumeAggregating(volumeId) || recursiveSizePending`, scoped to the pane's
own `volumeId` (a scan on another drive must not flag this pane's folders). An unindexed or never-listed dir shows the
unknown state; a settled partially-scanned one is a lower bound (`≥`), and the `updating` flag adds the "Size not ready
yet" hourglass on top — replacing the `≥` rather than joining it, since a moving number has no floor to promise
(`../views/DETAILS.md` § the size column's content state). The per-folder `recursiveSizePending` flag lives only on
`DirStats` (not `get_file_range`), so `FilePane.fetchEntryUnderCursor` overlays it onto the cursor entry via
`updateIndexSizesInPlace([entry])` (skipping `..`, whose entry path is the parent folder), and `applyFolderSizes` writes
each pushed `listing-index-sizes-changed` reading onto it in place, so the hourglass tracks a storm live.

Symlink hint: in `file-info` mode an `info` glyph sits by a directory's size when `entry.recursiveHasSymlinks` (set by
indexing, `recursive_has_symlinks`, surfaced through enrichment), explaining a symlink-heavy folder's `0 bytes`: Cmdr
matches `du` and Finder and doesn't count a link's target twice.

The `file-info` date line and its tooltip show the date `displayedDateColumn(effectiveSortBy)` picks
(`../displayed-date.ts`), the one Full's date column would show, ❌ never a derivation of their own. `FilePane` passes
`listingPresentation.effectiveSortBy` (a search pane: its snapshot's), the column paired with the listing on screen, and
the feed drops a cursor read that lands after the pane left its listing (`selection-info-feed.svelte.ts`), so the footer
never shows the old folder's file in the new folder's date kind. `..` carries no dates, so it shows none. Pinned in
`SelectionInfo.displayed-date.test.ts`.

Other layout: filename truncation uses `useShortenMiddle` with `preferBreakAt: '.'`. Date column width is computed via
`measureDateColumnWidth(formatDateTime)` to stay in sync with FullList; `formatDateTime` comes from
`reactive-settings.svelte`.

Three props exist for the search-results pane, which shows the same footer over a snapshot instead of a folder:

- `showVolumeSpace` (default `true`) switches the free-space text off. It's a separate prop rather than "pass no
  `volumeSpace`", because `null` there already means "not fetched yet". Who passes what:
  `../pane/chrome/pane-footer.ts`.
- `totalMatches` turns the `no-selection` line into "No selection, 10,000 of 34,512 matches." whenever the search found
  more than the pane holds (the row cap, or a walk still filling it). Equal or absent, the line counts files and dirs as
  usual. The numbers themselves come from `../pane/search-results/snapshot-stats.ts`, a fold over the snapshot's rows
  that stands in for the stats IPC.
- `showInFolderHint` adds the compact localized “Show in folder” clue with a live `nav.parent` `ShortcutChip`, so a
  Settings rebind updates it in place; with `nav.parent` unbound the clue goes away (`commandHasShortcut`).

## Phone-storage hint (MTP)

On a phone reached over USB (MTP), the disk-space readout reports the whole device userdata partition, but Cmdr can only
browse the shared-storage subtree; apps and system data make up the rest and aren't reachable over MTP. So the visible
folders add up to far less than the space reported as used, which reads as a Cmdr bug. A hover hint closes that gap.

- The copy lives in `fileExplorer.navigation.spaceMtpHint`. `FilePane` resolves it to the `mtpSpaceHint` prop only when
  `caps.kind === 'mtp'` (the kind discriminant, not a volume-id string); it's `undefined` for every other kind.
- Both surfaces that show the figure carry it: `SelectionInfo` tooltips the visible free-space text (the number users
  read), and `FilePane` passes the same string as the third arg of `formatBarTooltip` for the disk-usage bar, appended
  after the size/level sentences. One catalog key, so the two never drift.
- It rides on `use:tooltip`, so it's hover-only: a touch/keyboard user reading the footer text never sees it. Making the
  footer text itself focusable is the honest a11y fix if that matters later.

## `FileIcon.svelte`

Props: `file: FileEntry`, `syncStatus?: SyncStatus` (picks the sync badge's image and name), `imageIndexBadge?`,
`dimmed?`, `statusBadge?`, `openableBadge?`.

- Primary: `<img>` from `getCachedIcon(file.iconId)`.
- Fallback (cache miss only): bundled macOS default folder/file icon (`static/icons/default-folder.png` /
  `default-file.png`, extracted from the system `GenericFolderIcon`/`GenericDocumentIcon`), chosen by `isFolderIcon`.
  The URL goes through `$app/paths`' `asset()`, so it holds under any SvelteKit base (the browser demo serves at
  `/demo`); vitest aliases `$app/paths` to `apps/desktop/src/test-app-paths-shim.ts`.
- Symlink badge: the `link` glyph via `<Icon>` (size 10, `--color-accent-pop`, a mode-aware higher-contrast accent),
  bottom-right by default, moving to top-left when a sync badge is present.
- Sync badge: 10×10px `<img>` at bottom-right; image and name come from `getSyncIconPath` / `getSyncStatusLabelKey`
  (`../views/file-list-utils.ts`), which cover the same statuses. The online-only cloud is filled light blue (`#7dd3fc`,
  outline `#38bdf8`): it's the state with a consequence (opening downloads the file), and an outline-only grey cloud all
  but vanished at 10px, worst on a coloured icon. Light blue, not the accent, and not the transfer badges' `#3b82f6`, so
  "only in the cloud" never reads as "downloading now". In light mode a `<picture>` source swaps in
  `sync-online-only-light.svg` (`getSyncIconLightPath`): one solid, slightly deeper light blue (`#38bdf8`, fill and
  outline alike, about 2.1:1 on white where the dark-mode fill is 1.7:1), so it still reads as light blue but holds its
  shape on a white document icon. A darker outline met 3:1 but read as a dark-blue ring, which David rejected. Its
  volume-row twin is `cloud-drive.svg`.
- **Both badges name themselves** (the symlink one `role="img"` + `aria-label`, the sync one its `alt`), since they say
  something the row's text doesn't. A row's accessible name is built from its content, so the names fold into it
  ("Symlink, Synced, report.md, …"; WCAG 1.1.1). The file-kind icon and the image-index badge stay unnamed: the first is
  #437's job, the second's tooltip is a sentence too long to repeat on every row.
- Reactivity: subscribes to `$iconCacheVersion`, re-renders when the cache is populated.
- **Stacked ids** (`#lib/stacked-icons.ts::stackedIconBase`): a server's share (`network:share`) draws its base `dir`
  icon twice at 80%, the back copy top-right and the front bottom-left, so it reads as "folders" in the platform's own
  folder style (Windows' and Linux's too: it's their `dir` icon). Every rule here (cache lookup, gold recolor,
  cold-cache fallback) runs on the BASE id, and a stacked row never asks for a Finder custom icon. `prefetchIcons` swaps
  the base in, so the OS is never asked for `network:share`. The lookup is its own module because dozens of view tests
  mock `#lib/icon-cache.js` wholesale. Pinned by `FileIcon.stacked.test.ts`; the Debug "Graphics" catalog's Row icons
  section shows it.
- **Glyph ids** (`#lib/glyph-icons.ts::glyphIcon`): a Servers row's server is one of the app's own glyphs, an SMB server
  (`network:server-smb`) the filled monitor in `--color-server-icon`, any other (`network:server`) the server glyph; an
  S3 bucket's row in its account's bucket list (`network:bucket`, `cmdr-s3`'s `BUCKET_ICON_ID`) the bucket glyph.
  `prefetchIcons` never asks the OS for one. Its own module for the stacked ids' reason.
- **Status dot** (`statusBadge`, from `../views/file-list-utils.ts::rowBadgeFor`): a Servers row's or a saved share's
  `ConnectionDot`, shrunk at the icon's bottom-right, `aria-hidden` with its words as a tooltip; the row's accessible
  name says them.
- **Openable badge** (`openableBadge`, from `../pane/opening/openable-badge.ts::openableBadgeFor`, passed by both list
  views): the full-color `zip-badge` on an archive, `package-badge` on a document or app package, 11 px at the icon's
  bottom-right, top-left when the symlink or sync badge holds that corner. `aria-hidden`: the row's kind word
  ("archive", `../views/file-row-a11y.ts::fileRowKind`) already says it. Its tooltip is a lazy `html` builder, so
  settings and shortcuts are read only on hover, never per row render. Pinned by `FileIcon.openable-badge.test.ts`.

### Cmdr-gold folder recolor scope

When the app color is "Cmdr gold" (`getIsCmdrGold()`), folder icons get the `.gold-folder` CSS filter
(`grayscale(1) sepia(1) hue-rotate(3deg) saturate(2.5) brightness(0.95)`). Because it starts with `grayscale(1)`, the
folder's baked-in tint is discarded first, so a folder macOS rendered in any system accent re-tints to the same gold.

`isFolderIcon` gates which ids get it, and the scope is a deliberate contract (pinned by
`FileIcon.gold-recolor.test.ts`):

- **Included**: `dir` / `symlink-dir` (the generic folder) and `special:*` (the standard folders macOS badges with a
  white glyph: Downloads, Desktop, Documents, Movies, Music, Pictures, Public, Trash, home). Without `special:*`, those
  keep the raw OS bitmap, whose folder tint is the macOS _system_ accent, so they'd leak through non-gold while every
  generic folder is gold. (The glyph goes gold-on-gold rather than white-on-color; accepted as consistent-over-crisp.)
- **Excluded, on purpose**: `pkg:*` (full-color `.app`/bundle icons the grayscale+sepia filter would flatten into a gold
  blob) and `path:*` (folders with a user-assigned Finder custom icon we must not override). ❌ Don't widen the gate to
  either; a "make all folders gold" refactor is exactly the regression the test guards.

## `PictureTile.svelte`

A file's picture for a tile nobody asked to open: Search's image grid and the bulk rename review. Props: `path`,
`thumbnail` (what `mediaIndexThumbnailToken` answered), `iconSize`, `badgeId?`, and a `fallback` snippet.

- **`picture`** loads `cmdr-media://<token>`, **`onlineOnly`** draws the type icon (`ext:heic`, from the icon cache)
  with the file list's cloud badge, and **`noPicture`**, or no answer yet, draws the caller's fallback.
- **The backend decides, and decides again.** A tile loads its picture when it scrolls into view, so the provider can
  free the file after the mint. The request then answers 404 without reading it (`crates/cmdr-fs/DETAILS.md` § "Reading
  only what's on this device"), and the tile asks ONCE why: the cloud badge, or the fallback for a format this webview
  can't draw.
- **The caller owns its token.** The tile drops only the one it minted to ask.

## `SortableHeader.svelte`

Props: `column`, `label`, `currentSortColumn`, `currentSortOrder`, `onClick`, `align?` (`'left'` default, `'right'` for
numeric columns), `isFocused?` (`true` default; pass the pane's focus state), `clearsSortLabel?`, `fallbackNote?`.

Renders a `<button>` with a sort-direction triangle (▲/▼). The triangle is `display: none` on inactive columns so it
doesn't reserve width (`FullList` shrink-wraps column widths; `opacity: 0` would bake ~12px of dead space into every
unsorted header). Handles `onclick` and `onkeydown` (Enter/Space). The tooltip carries the sort command's name plus its
current keyboard shortcut as a `<kbd>` chip: the command id derives from `column` via the internal
`columnToCommandIdMap`, the shortcut from `getFirstShortcutReactive` (`#lib/shortcuts/reactive-shortcuts.svelte`), so a
rebind updates live. The shortcut shows only when `isFocused` is true (truthfulness rule), and the tooltip action
live-updates so a focus flip or rebind mid-hover is reflected immediately.

Its accessible name carries the sort state, "Size, sorted descending" / "Name, not sorted"
(`fileExplorer.columns.sortState`): `aria-sort` needs a `columnheader`, and this is a plain button. With a
`fallbackNote`, the note follows the state in parentheses (`fileExplorer.columns.sortStateFallback`, so translators own
the join): "Added, sorted descending (This location doesn’t record …)". The name always starts with the visible label,
so voice control still finds it by what's on screen (WCAG 2.5.3), and the note reaches VoiceOver even though its glyph
is `aria-hidden`. Full's date header says the SHOWN date there ("Modified, sorted descending (…)"), Brief's requested
button its own label; pinned in `../views/full-list.a11y.test.ts` and `../views/BriefList.a11y.test.ts`.

`align: 'right'` (numeric columns: the Size header, and the Ext trigger inside `FullList`'s combined Name+Ext header)
does more than push the button's content right: it flips the row to `flex-direction: row-reverse`, so the caret lands on
the label's LEFT and never sits between the label and the column's right edge, where the digits below line up. Under
`row-reverse` the packing keyword inverts too, hence `justify-content: flex-start`. Width is unaffected — same flex gap,
same caret — so `measure-column-widths.ts`'s `HEADER_CHROME_*` constants still hold.

`fallbackNote` (a date sort the location can't honor, so the rows follow Modified) draws an `info` `StatusGlyph` after
the label, inside the button, wrapped `aria-hidden` and with `tooltip={null}`: the button's `aria-label` replaces its
content's name anyway, and a second tooltip would stack on the button's. The note leads the button's tooltip instead,
above the command name. The measurer mirrors the glyph's width as `HEADER_FALLBACK_GLYPH`.

## Decisions

- **Size readout follows the `listing.sizeUnit` setting** (`Dynamic` default / `Bytes` / forced `kB`/`MB`/`GB`), all
  flowing through `formatSizeForDisplay`. Dynamic is friendliest; bytes lets power users compare exactly; forced units
  put every row on the same scale (David's case). Tier coloring is preserved across all modes (tracking byte magnitude,
  not the displayed unit). Tooltips on file/dir/selection size always show both formats.
- **Middle truncation via `useShortenMiddle`**, not CSS ellipsis, to preserve file extensions (`very-lon….txt`). Pretext
  gives pixel-accurate measurement with no DOM reflow.
- **`SelectionInfo` derives display mode from props** so the mode-determination logic isn't duplicated in every parent.
- **`isBrokenSymlink` checks `iconId`** rather than re-statting, keeping the frontend consistent with what's rendered.
- **Stale indicator only when directories are selected during scanning**: file sizes are always accurate; directory
  sizes come from the recursive scan and may be incomplete.

## Dependencies

- `../types`: `FileEntry`, `SortColumn`, `SortOrder`.
- `../views/full-list-utils`: `measureDateColumnWidth`.
- `#lib/icon-cache`: `getCachedIcon`, `iconCacheVersion`.
- `#lib/units`: `formatByteSize`, `formatFileSizeWithFormat`, `fixedUnitFor`, `dynamicTierIndex`.
- `#lib/settings/reactive-settings.svelte`: `formatDateTime`.
- `#lib/indexing/index-state.svelte`: `isVolumeScanning`, `isVolumeAggregating` (keyed on the pane's `volumeId`).

## Image-index overlay (`FileIcon.svelte`, top-right)

A subtle gray glyph over an icon's top-right corner, no background fill (bottom-right = sync, top-left =
symlink-with-sync are already taken). One badge shape, `ImageIndexBadge` (`{ icon, tooltipKey? , tooltip? }`), serves
BOTH the per-FILE image status and the per-FOLDER coverage; `FileIcon` renders whichever the row resolves. The badge
carries EITHER a static `tooltipKey` (files, one message per state) OR an already-resolved `tooltip` string (folders,
which interpolate the `accounted/eligible` counts and so can't key a static message); `FileIcon` shows the `tooltip` if
present, else `tString(tooltipKey)`.

- **File state → badge**: the pure `getImageIndexBadge(state)` in `../views/file-list-utils.ts` (unit-tested, exhaustive
  over `FileIndexState`): `indexed` → `circle-check`, `pending` → `circle-dashed`, `stale` → `rotate-cw`, `failed` →
  `circle-x`, `excluded` → `circle-slash`, `onlineOnly` → `circle-dashed` like `pending` (the row's own cloud badge says
  where the photo is; the tooltip says why it isn't indexed). `notApplicable` (non-media, incl. folders) and an absent
  state → `null` (no badge). Returns `{ icon, tooltipKey }`.
- **Folder coverage → badge**: the pure `getFolderCoverageBadge(coverage, t)` (also unit-tested): `null` when coverage
  is absent or `eligible === 0`; all-indexed (`accounted >= eligible`) → `circle-check`; some-pending
  (`accounted < eligible`) → `circle-dot` (a distinct hollow-with-center glyph, quieter than the file `pending` dashes).
  A folder with photos only in the cloud (`onlineOnly`) is never all-indexed, and its tooltip counts them. It resolves
  the `accounted/eligible` tooltip via a passed-in `t` (`tString`), counts preformatted as `*Text` params.
- **Data flow mirrors `syncStatusMap`**: `FilePane` owns `indexStatusMap` (path → `FileIndexState`) AND
  `folderCoverageMap` (path → `FolderCoverage`), populated by `mediaIndexFileStatus` / `mediaIndexFolderCoverage` for
  the visible paths via the views' `onIndexStatusRequest` / `onFolderCoverageRequest` (same visible-range channel as
  sync status; folder coverage runs for the visible DIRECTORY rows only). Both maps thread to `FullList` / `BriefList`,
  which resolve per row: `file.isDirectory ? getFolderCoverageBadge(...) : getImageIndexBadge(...)`, and pass one
  `imageIndexBadge` to `FileIcon`.
- **Gating**: the FILE overlay is fetched + rendered only when `mediaIndex.enabled` AND `mediaIndex.showFileStatusIcons`
  are on AND the pane is local; the FOLDER overlay (and the drive dot) drop the file-badge setting — they're inherently
  sparse and always on when `mediaIndex.enabled` AND the pane is local (index paths == OS paths). Read reactively via
  `getMediaIndexEnabled` / `getMediaIndexShowFileStatusIcons` (`reactive-settings.svelte.ts`). Turning a gate off clears
  its map at once; the listing loader clears both on navigation (`clearIndexStatusMap` / `clearFolderCoverageMap`).
- **Refresh triggers** (event-driven, no poll): the per-visible-range fetch on listing change, plus a debounced refetch
  of the known file paths + folder paths on `media-enrich-progress` for this volume and a final refetch on
  `media-enrich-terminal`.
