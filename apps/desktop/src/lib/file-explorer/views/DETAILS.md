# File explorer views details

Pull-tier docs for `apps/desktop/src/lib/file-explorer/views/`: architecture, flows, and decision rationale. Must-know
invariants and gotchas live in `CLAUDE.md`.

## Architecture

### Components

Where a symbol lives and who calls it: `codegraph_search` / `codegraph_explore`. The area's shape: the opening paragraph
of `CLAUDE.md`. Column shrink-wrapping, the column header, prefetch, cache invalidation, icon and tag-dot passes, the
date column, and `showExtensionInName` are all in § "Key decisions" below; the Git status column is in
`../git/DETAILS.md`, and `formatSizeForDisplay`'s bytes / dynamic / forced-unit modes in `../selection/DETAILS.md`.
Three things live here because nothing else carries them:

**The size column's content state (`full-list-utils.ts::getDirSizeDisplayState`).** One pure function of
`{recursiveSize, complete, stale, updating}` returns `'dir' | 'scanning' | 'lower-bound' | 'size' | 'size-stale'` (the
"honest sizes" model; see `#lib/indexing/DETAILS.md` § Honest size rendering). `FullList.svelte`'s size cell,
`SelectionInfo.svelte`'s Brief status bar, and `measure-column-widths.ts` ALL consume it, so rendered text and
pre-measured column width agree: don't re-inline the decision in any of them.

- An unknown size collapses to `'dir'` / `'scanning'` and shows the familiar `<dir>` placeholder rather than a
  settled-looking value. "Unknown" covers both not-yet-enriched and an incomplete subtree with nothing known below it
  (`complete === false` and `recursiveSize === 0`), kept distinct from a genuinely-empty `0 bytes` (`complete === true`,
  `recursiveSize === 0` → `'size'`).
- The lower-bound prefix is `LOWER_BOUND_GLYPH` (`≥`), a symbol rather than copy.
- **The hourglass SUPERSEDES the `≥`**, and the tooltip's updating line supersedes its lower-bound line: an in-flux row
  renders a plain number plus the hourglass. Two reasons, and the second is the load-bearing one. The markers say the
  same thing to a reader ("don't trust this yet"), and `≥` is a claim we can't stand behind while the number moves: it's
  derived from coverage alone (unscanned subtrees ⇒ the truth is higher) and can't express the opposite error, an index
  entry for a subtree that's already gone ⇒ the truth is far lower. A deleted worktree left `.claude` reading `≥422 GB`
  while it was on its way down to 56 KB (2026-09-07). The stale line stays beside the updating line, because it says
  something else: where the number came from, not whether it's moving.
- **The in-flux hourglass is otherwise ORTHOGONAL to the content state**, not a sixth value: `isDirSizeUpdating` rides
  on TOP of a size or the placeholder. Its two inputs are the row's own `recursiveSizePending` (a live delete/copy for
  that dir) and whether THIS row's ground is being walked. The `'scanning'` tooltip is "Sizes appear as the scan
  progresses", so a fresh install reads as quietly working rather than `Scanning...` on every row. Freshness-stale
  (`'size-stale'`) renders exactly like `'size'`: no glyph, no muting, with the staleness voiced by the per-drive
  freshness badge and the tooltip's stale line (see `#lib/indexing/DETAILS.md` § Honest size rendering). A drive paused
  for disk space is the exception: every shown folder size gets a warning glyph (`showsPausedSizeWarning`, same
  section), which the measurer reserves via `sizesPaused`. The per-dir flag rides `DirStats.recursiveSizePending`,
  copied onto entries by `updateIndexSizesInPlace` / `applyFolderSizes` / `createParentEntry` (backend:
  `indexing/read/pending_sizes.rs`). The backend already debounces it (on after 2 s of continuous updating, up for at
  least 1 s), so ❌ don't add a frontend delay on top.

**The walked-ground input is PER ROW, and the measurer contract follows from it.** `getWalkedGround(volumeId)` +
`isPathAffectedByWalk` (`#lib/indexing/walked-ground.ts`) answer whether one row's folder size can move: the volume is
being walked whole (a full rebuild, every SMB/MTP scan), or an announced branch is at, under, or ABOVE this row. Above,
because the roll-up repairs the ancestor chain, so walking `~/Downloads/big` moves the size shown for `~/Downloads` and
`~`. ❌ Reading "the volume is scanning" here is the bug the per-row answer replaced: a drive covered in phases reports
scanning for its whole first index while only one branch at a time can move anything, so every row wore an hourglass for
minutes.

The consequence for `measure-column-widths.ts`: it takes the pane's own `isSizeUpdating(entry)` function rather than a
per-volume boolean, and reserves `SIZE_ICON_WIDTH` for exactly the rows that answer true. ⚠️ Pass the same function the
size cell renders from. A per-row renderer measured against a per-volume answer clips the glyph on precisely the rows
that show it, and the column looks correct everywhere else — which is why the contract is a shared function rather than
two flags that happen to agree. `foldEntries` calls it ONCE per row and feeds that one answer to both halves of the
cell: the icon suffix, and `getDirSizeDisplayState` for the text, which needs it because an in-flux row drops its `≥`.
Measure the text without the flag and the column reserves a character the cell never draws.

**A file's size cell is dual-valued (logical vs physical on disk).** Which one a row shows under each
`listing.sizeDisplay` setting (logical / physical / smart) is the BACKEND's call: `ShownSizes::of` in
`crates/cmdr-fs/src/entry/shown_size.rs` is the one copy of the rule, serialized per row as `shownSize` (on `FileEntry`,
`DirStats`, and `SearchResultEntry`) and summed for the status bar in `ListingStats` (#1357: summing each row's smart
size keeps a selection within its folder's total). `full-list-utils.ts::shownSize()` / `shownStatsSizes()` only pick the
field the setting names; ❌ never re-derive a shown size from `size` / `physicalSize`. The backend's
`shownSize.onDiskDiffers` (`cmdr_fs::entry::on_disk_differs`, shared with `cmdr://state`) says whether the two disagree
enough to warn, and a `circle-alert` `<Icon>` marks the row when they do, gated by `listing.sizeMismatchWarning`.
`buildFileSizeTooltip()` / `buildDirSizeTooltip()` / `buildSelectionSizeTooltip()` spell the pair out on hover.
`measure-column-widths.ts` takes the SAME options, so the column shrink-wraps the text actually rendered.

**`FullList`'s `staticEntries?: FileEntry[]` prop bypasses the backend-listing path entirely.** The array is mirrored
into the cache and the cache-fetch / soft-refresh / cache-generation paths short-circuit. The search-results virtual
volume is the user: it feeds full paths as the entries' `name` field, so the name cell mid-truncates via
`useShortenMiddle` (snapping to `/` when the name carries one, `.` otherwise). Unset, FullList renders identically: same
grid template, same fetch loop, same DOM.

**Both views take a `loadingOverlay?: Snippet` for a slow load.** The pane passes its `LoadingIcon` once a load outlasts
the grace period, and the view lays it over a `.row-area` wrapper around the scroller, so the header above stays. While
it's up the scroller is `visibility: hidden` (`is-covered`): the retained rows keep their layout, so scroll and
measurements hold, but neither paint nor reach the a11y tree, and the pane's own background shows through. The empty
state stays hidden too. ❗ The listbox itself is put back to `visibility: visible` (only its children hide): it holds
the pane's DOM focus, and WebKit drops a hidden element's focus to `<body>`, so a slow listing used to leave arrows and
Escape (cancel the load) going nowhere (focus watchdog, dev log 2026-11-25). It paints nothing of its own; while covered
it says `aria-busy` and points `aria-activedescendant` at nothing, since its rows are hidden. Pinned in
`../pane/file-pane-loading-header.svelte.test.ts`. ❌ Don't render the loading view in place of the list: unmounting the
list is what blinked the column header out on every slow navigation (`../pane/DETAILS.md` has the pane side).

### BriefList's siblings

- **`brief-list-cache.svelte.ts`**: Brief's twin of `full-list-cache.svelte.ts`, with the same reset / refresh /
  retained rows rules, building columns rather than rows. Kept apart for one real difference: its in-flight flag is
  `$state`, so the refresh effect re-runs when a fetch lands and catches up on a scroll that arrived meanwhile. What the
  two do alike, telling a reset from a refresh and reading a window of rows, is `list-cache-steps.ts`.
- **`brief-list-tooltips.ts`**: a row's hover text and its name's.
- **`brief-column-widths.svelte.ts`**: the backend-measured widths (§ below).
- The mousedown plan is Full's, `full-list-mouse.ts`.

### FullList's siblings

`FullList.svelte` keeps what needs the component (the props contract, the reactive readers, the `$effect`s, the DOM
refs, and the row template). Four siblings hold the rest, each with its own suite:

- **`full-list-cache.svelte.ts`** — the prefetch buffer plus the hard-refresh / soft-refresh / static-entries policy.
  `syncToProps(ready)` returns `'reset' | 'refresh' | 'none' | 'idle'`; the component reacts to `'reset'` only, by
  suppressing the width transition for one paint. A reset preserves the rendered window until its forced fetch lands,
  then swaps atomically; its epoch drops an older listing's late answer, and a fetch that arrives while another is
  running queues behind it, the latest window winning and a queued force kept. **Each dep is its own getter,
  deliberately.** Collapsing them into one `props()` bag read whole makes every method subscribe to every prop, and the
  host's `$effect`s inherit that: the `..`-row stats would refetch on every `directory-diff` tick and the static-entries
  mirror would rewrite on any prop change at all.
- **`full-list-git-column.svelte.ts`** — the repo-relative status map and its watcher subscription. `watch()` returns a
  teardown, so the host's `$effect` cancels an in-flight load when the directory changes.
- **`full-list-mouse.ts`** — the pure mousedown plan (ignore / select / drag) and the drag payload, including the
  paths-by-value flavour a static-entries pane needs. Both views plan with it, and read `plan.context()` after they
  select, so a Cmd or Shift press drags the selection it made.
- **`FullListHeader.svelte`** — the column header, rendered above the scroll container. It owns `.header-row` /
  `.header-icon` / `.header-name-ext` / `.header-git` (all self-contained: no rule reaches outside the header's own
  sub-tree), and takes a `scrollbarWidth` prop it spends on its right padding (see § Key decisions). Every pane that
  renders a file list sorts one, so there is no per-pane "is this header live" flag; what varies is
  `sortBy: SortColumn | null`, where `null` means the rows are in no column's order. All four triggers stay clickable
  then, none is active, no caret draws, and no column claims the caret allowance in the measured tracks. The one pane
  that reaches that state is the search-results snapshot in its ranked order: `../../search/DETAILS.md` § "The snapshot
  pane's row order".

  A `SortableHeader` also takes an optional `clearsSortLabel`, shown as the ACTIVE column's tooltip when clicking it
  does something other than sort by it. The snapshot pane sets it so a third click reads "Sort by relevance" rather than
  promising a sort it won't perform; every other pane leaves it unset and the tooltip stays the column's sort command
  plus its shortcut.

### Where the row styles live

The row chrome that is IDENTICAL in both views lives in `src/app-file-list.css`: the `.is-striped` fill, the
`.is-selected` fill, the `--color-selection-fg` swap for a cursor-on-selected row, the hairline between consecutive
selected rows, the `.is-under-cursor` fill + outline + radius, and the focused cursor row's text color. One copy, so the
two views can't drift apart on how a selected or cursor row looks. The restricted marker beside a row's name is
`#lib/ui/StatusGlyph.svelte`, which carries its own chrome and inherits the row's color, so it brightens along with a
selected or cursor row.

Every selector there is prefixed with `.full-list-container` / `.brief-list-container`. That's mandatory, not stylistic:
a lifted rule loses the class of specificity Svelte's scoping gave it, and a bare `.file-entry.is-selected` would tie
with `DualPaneExplorer`'s `:global(.file-entry.folder-drop-target)` and lose on source order. Full rationale and the
verification recipe: `src/DETAILS.md` § Global stylesheets.

Everything else stays per-view, deliberately:

- **FullList's column cascade** (~190 lines): `.col-name` / `.col-ext` / `.col-size` / `.col-date` / `.col-git`, the
  size-tier and date-age color rules, the rename-editor grid spans, the `.is-compact` padding, and the
  `--color-size-*-selected` collapse on a cursor-on-selected row. These are FullList's own cells; scoping is what keeps
  them from leaking, and it's what lets `css-unused` see the class as defined-and-used in one file.
- **BriefList's `.name`** rules and its `.header-row` layout, for the same reason.
- **The base `.file-entry` box.** Its `padding` / `gap` / `align-items` / `white-space` are the same in both views, but
  the rule also carries each view's `display` (grid vs flex), FullList's `transition` and `.is-compact` padding
  override, and BriefList's `overflow`. Splitting four declarations out would leave a husk in each component and put the
  base padding a file away from the override that adjusts it, so the rule stays whole in both.

**Theme cursor text** (`--color-cursor-fg`, a custom theme's `cursor-text`): on the FOCUSED, unselected cursor row every
text cell takes it, the way the selection red takes over a selected row, so a solid cursor bar keeps its text readable.
The house look leaves the token unset, and each rule reads `var(--color-cursor-fg, <the cell's own color>)`, so the
house paints exactly as before. That fallback is the mechanism, so those declarations disable stylelint's no-fallback
rule with a reason. The row's own color (names) is the shared rule in `src/app-file-list.css`; FullList points
`.col-ext`, `.size-dir`, the `≥` prefix, `.col-git`, and the five size tiers at it, and the existing "full-strength
under the cursor" rules (restricted cells, age-tinted dates) fall back to `--color-pane-fg`. A new colored cell on the
row needs the same fallback rule, or a theme's cursor bar shows it in its own color. Full's muted cells (extension,
folder size, `≥`, date) and the trailing action row read `--color-pane-text-muted`, and its container re-points the size
and date tiers to it under the None palettes, so a theme's panes keep their own muted text (`docs/design-system.md` §
Pane surfaces). Status glyphs (paused, mismatch, the accent indicator) keep their meaning colors. Token map:
`docs/design-system.md` § Pane surfaces.

Don't move the per-view cascade into a row component either: that's ~50 component instances per frame on the app's
hottest render path.

### Hidden-entry dim

**Decision**: `full-list-utils.ts::isHiddenRowDimmed(entry, { isRestricted, isSelected, isUnderCursor })` is the ONE
place that decides whether a hidden entry is de-emphasized, and both `FullList.svelte` and `BriefList.svelte` compute
their `rowIsHiddenDimmed` const by calling it, never by re-deriving the boolean inline. **Why**: the precedence has
three exclusions that are easy to get subtly wrong per view, so it lives in one tested function
(`full-list-utils.test.ts`) rather than two copies that could drift.

It also dims a later part of a multi-volume archive (a FILE named `x.part2.rar` or `x.r00`–`x.r99`:
`archive-paths.ts::isArchiveContinuationName`, mirrored in Rust and held to one shared case list), whatever the
show-hidden setting, under the same three exclusions: only the set's first part opens it, so the rest step back like
Total Commander shows them. ❌ Not `.s00` and beyond (`.s19` is a firmware file). The row's accessible name says why, as
the parenthesized aside "(part of a multi-part archive)" (`file-row-a11y.ts`). Name-only: a lone `notes.part2.rar` that
belongs to no set dims too, accepted. Enter on one opens the set from its first part when the folder holds it
(`pane/opening/entry-activation.ts`).

The one answer drives two treatments, which is why the predicate is named for the ROW rather than the name: the name
(and Ext) cell renders in the quiet `--color-pane-text-quiet` tone (`app.css`), and `FileIcon.svelte`'s whole glyph
stack renders at `opacity: 0.5` via its `dimmed` prop. **Why both**: the text tone alone reads too close to an ordinary
row, especially in light mode, and it can't go further — `--color-text-quiet` is already near the APCA Lc-45 floor in
dark mode (about 5 Lc of slack). The icon carries no text, so it's free of that ceiling and can take the weight the text
can't. `FileIcon` never reads `file.isHidden` itself; the caller owns the decision, so the two treatments can't
disagree.

- A selected row or the cursor row always renders at full strength: the row the user is standing on (or has selected)
  stays maximally legible, and dimming it would drag the nine-accent selection matrix into the contrast budget for no
  benefit.
- A TCC-restricted row (`.is-restricted`, italic + `--color-pane-text-quiet`) is NOT also dimmed: restricted wins,
  though since both treatments resolve to the same token this only matters for the italic. Hidden rows and restricted
  rows share one quiet-text token rather than each getting their own: in dark mode there's no room for two dim levels
  above the enforced APCA Lc-45 floor (the floor bites around `#9e9e9e`), so italic is the sole differentiator between
  the two row kinds.
- `--color-text-quiet` (light `#4d4d4d`, dark `#aaaaaa`) is its own token, not `--color-text-secondary`: that pair steps
  34 L* down from `--color-text-primary` in light but only 13 L* in dark, so reusing it would dim hard in light and
  barely at all in dark. Both values here step ~22 L* down instead, so the cue reads the same weight in both modes. Dark
  is the tight side against the enforced APCA Lc-45 floor (about 5 Lc of slack); see the token's comment in `app.css`
  for the measured numbers.
- Scope is the name text only (`.col-name-text` / `.col-ext` in Full, `.name` in Brief) for the hidden-dim, and the
  name/size/date cells for the restricted treatment (its existing, wider scope); neither ever reaches the row's other
  cells or the file icon: icon dimming is a deliberate follow-up, judged separately once the text-only dim has been seen
  in the app.
- Color only, never `opacity`, so the change is visible to the a11y-contrast walker: the restricted treatment used to be
  `opacity: 0.6`, which the walker's generic rule pairing doesn't fold into its check and which measured below the
  enforced Lc-45 floor in dark mode (about Lc 44 on `#1e1e1e`, Lc 41 on `#333333`, composited to roughly `#979797`). The
  row-state matrix (`row_state_matrix.go`, unselected roles) is what caught this; see its own doc for the unselected-row
  bg composition.
- A restricted row under an ACTIVE cursor (pane focused) reverts `--color-text-quiet` back to the pane's full text
  (`--color-pane-fg`, the house `--color-text-primary`, or a theme's cursor text) (italic stays) via
  `.file-entry.is-under-cursor.is-restricted` in each view. This isn't cosmetic: the row-state matrix's unselected-role
  sweep found `--color-text-quiet` composited against the accent-tinted cursor-active overlay drops below both WCAG AA
  and the Lc-45 floor for several tint combinations under the Apple Yellow system accent. `rowUnselectedVariants` in
  `row_state_matrix.go` excludes "cursor-active" from the sweep to match: extend both the CSS exclusion and that variant
  list together if a future unselected-row role needs to render there. Cursor-INACTIVE (pane unfocused) isn't affected —
  its bg is dark enough that the quiet token clears both bars — so only that one variant is excluded.

### Data flow

```
FilePane (parent)
  ├── listingId: string           (backend cache key)
  ├── totalCount: number           (for scrollbar sizing)
  ├── cursorIndex: number          (selection position)
  └── BriefList / FullList
        ├── cachedEntries: FileEntry[]   (prefetch buffer ~500 items)
        ├── cachedRange: {start, end}    (cached region)
        └── visibleFiles: FileEntry[]    ($derived from virtual window)
```

Each view holds those three in its cache: `full-list-cache.svelte.ts` (`cache.windowRows()`) and
`brief-list-cache.svelte.ts` (`cache.windowColumns()`).

Opening a row (`row-activation.ts`, shared by both views) splits by the pointer type of the row's last `pointerdown`. A
mouse opens on `dblclick` only, so the OS's double-click speed decides. A touch or pen opens on the second of two clicks
on the same row within 300 ms (Chrome's double-tap window), and drops a `dblclick` that follows, so the row opens once.
**Why**: Chrome's DevTools device mode turns a double tap into two plain clicks with no `dblclick` (seen in Chrome's
device mode, 2026-11-04; same report at github.com/Leaflet/Leaflet/issues/6777), while Playwright's touch taps do send
one. The pointer type comes from `pointerdown`, not the `click`, because older WebKit delivers `click` as a plain
`MouseEvent`. A click-timing detector that also ran for the mouse would open the row twice per double-click (`dblclick`
follows the second click). The same core (`createDoublePress`) drives the pane background's go-up gesture
(`pane/input/pane-pointer.ts`). Pinned by `row-activation.views.test.ts`, `pane/input/pane-pointer.test.ts`, and
`apps/website/e2e/demo.spec.ts`.

The double-tap detector keys its previous tap by both `listingId` and row index. A navigation can keep the component and
its old rows mounted until the replacement range lands, so an index alone is not a row identity: row zero from the old
listing followed quickly by row zero from the new one must remain two single taps. Otherwise the second tap can open the
new listing's `..` row and immediately navigate back to its parent.

A touch or pen held still on a row presses it as a mouse does: `row-activation.ts`'s `onPointerDown` hands the press to
`../drag/touch-hold.ts`, which calls the view's own `handleMouseDown` (the `hold` dep) once the finger stays put, so the
select and drag rules stay one code path. Why and how the touch drag then runs: `../drag/DETAILS.md` § Touch drags.

**Key**: Data lives in the Rust listing cache (`cmdr-listing`). Frontend fetches visible ranges on-demand via
`getFileRange(listingId, start, count, includeHidden)`.

Both views expose the window two ways, and a caller that outlives a diff wants the second: `getEntryAt(uiIndex)` reads
by index, `indexOfEntry(path)` reads by path (both delegate to the pair in `file-list-utils.ts`). The window is
refetched on a throttle while the pane's cursor is reconciled against every diff the moment it lands, so an index can
mean one row to the cursor and another to the window; a path means the same row to both. The chained rename anchors on
it (`rename/DETAILS.md` § Chaining).

### Virtual scrolling

Uses a configurable row height via `getRowHeight()` from `reactive-settings.svelte.ts` (varies by density setting:
compact/comfortable/spacious). The virtual scroll uses an `itemSize` parameter from `VirtualScrollConfig`:

1. Calculate visible window: `startIndex = floor(virtualOffset / itemSize)`, where `virtualOffset = scrollTop × ratio`
2. Add buffer above/below viewport (20 items default, configurable)
3. Render only `visibleFiles = entries.slice(startIndex, endIndex)`
4. Position via `transform: translateY(offset)`: `startIndex × itemSize` while unscaled
5. Spacer div maintains scrollbar accuracy: `height: totalCount × itemSize`, capped

**Past the browser's layout cap, the scroll is scaled.** WebKit clamps any box past 2^25 px, so a Full list taller than
`MAX_SCROLL_EXTENT_PX` (32M px, about 1.35M rows at 24 px) or a Brief list wider than it couldn't reach its last rows.
Both views share `ColumnList`'s math (`#lib/ui/scaled-scroll.ts`, argued in `../../ui/DETAILS.md` § "Virtual
scrolling"): the spacer stays at the cap, `ratio` virtual pixels per scrolled one, and `offset` is
`start × itemSize − (virtualOffset − scrollOffset)` (negative near the top, which a transform takes). Every function in
`virtual-scroll.ts` takes the REAL scroll offset and returns `virtualOffset` and `ratio`; consumers that turn a scroll
position into rows (`firstVisibleGlobalIndex`, Brief's `countVisibleColumns`) read `virtualOffset`, and the reveal
helpers take `ratio`, so cursor moves, Page Up/Down, go-to-file, and End stay exact at both ends. Full passes its bottom
gutter as `trailingGutter`, so the scroller's last position shows the last row above it. Scaled only (`.is-scaled` on
the scroller): `overflow-anchor: none`, and the spacer clips along its axis, so buffer rows translated past its end near
the bottom can't grow the scroll range. Costs: the wheel and drag auto-scroll move `ratio` rows per row's worth of
scrolling (2.25 at 3M rows). Below the cap `ratio` is 1 and every value is exactly what it was. Pinned in
`virtual-scroll.test.ts` ("past the browser height cap", "width cap").

**Prefetch buffer**: ~500 items around current position, cached in `cachedEntries`. Reduces IPC calls during scroll.

**Gotcha/Why: the browser moves the scroll offset without telling us.** When the scroll range shrinks (a quick filter
narrowing the list, a delete, a taller viewport), WebKit clamps the scroller's offset and fires NO `scroll` event. A
view that learns its offset only from scroll events then keeps the old one, and its window starts past the rows that
exist: a blank or offset pane until the next real scroll (ERR-YFPVF, 0.53.0). `FullList` re-reads
`scrollContainer.scrollTop` in an effect on `totalCount` / `rowAreaHeight` / `rowHeight`. `BriefList` heals through its
keep-cursor-in-view effect (which re-runs on the new column widths and writes `scrollLeft`) and its window math, which
clamps to the last column. Both pinned by `*.scroll-clamp.svelte.test.ts`.

Native drag auto-scroll uses the same scroll state and fetch path as keyboard/cursor scrolling, but one animation frame
at a time. `FullList.autoScrollDuringDrag(position, elapsedMs)` scrolls `scrollTop` vertically from top/bottom edge
bands; `BriefList.autoScrollDuringDrag(position, elapsedMs)` scrolls `scrollLeft` horizontally from left/right edge
bands. Both call `fetchVisibleRange()` when they move so newly revealed rows/columns can be hit-tested immediately by
the drag controller.

### Brief column widths and the font-metrics fill-in

`brief-column-widths.svelte.ts` owns the RAW backend text widths and the whole fetch policy; `BriefList.svelte` derives
what renders. `createBriefColumnWidths(deps)` returns `{ rawWidths, status, request, reset, destroy }`, and the pure
`clampColumnWidths(rawWidths, capPx, scale)` / `provisionalColumnWidth(capPx)` turn raw numbers into rendered ones. The
chrome grows with the live text scale because the row icon does (`16px × --font-scale`) while padding and gap stay
fixed; a fixed chrome left every column 3.2 px short at 120%. `get_brief_column_text_widths` answers with
`{ widths, missingCodePoints }`; a non-empty `missingCodePoints` means some characters were costed at the font's average
width, so the store calls `fillMissingFontMetrics` (which measures them off the main thread) and re-fetches once for
exact widths. The full fill-in contract lives in `#lib/font-metrics/DETAILS.md` § On-demand fill-in.

**`WidthFetchAttempt` carries one flag per recovery step (`afterFontLoad`, `afterFill`, `retries`), and each bounds only
its own recursion.** That's load-bearing three ways. A fetch that already filled won't fill again, so a code point that
stays unmeasurable (it comes back in `missingCodePoints` regardless) can't drive an endless measure-and-refetch loop.
Because the flags are separate, a fetch that waited for `ensureFontMetricsLoaded` can still fill afterwards — collapsing
them into one `retry` boolean silently strands non-Latin names at the average width on exactly the path where the font
was measured fresh. And `retries` is its own counter, so waiting for the font doesn't consume a transient-failure retry.
❌ Don't merge them, and thread `{ ...attempt, … }` through recursive calls rather than a bare literal.

### Cursor visibility never waits on measurement

Three rules keep a Brief pane usable when the width IPC is slow, fails, or never answers. Each exists because its
absence shipped a bug in which the cursor was invisible and every column filled the pane, with nothing in the logs.

1. **The cursor highlight is unconditional.** `class:is-under-cursor={globalIndex === cursorIndex}`. ❌ Never gate it on
   widths having arrived: an async IPC then decides whether the user can see where they are.
2. **An unmeasured column renders at `provisionalColumnWidth(capPx)`**, roughly 260 px, never at `capPx`. `capPx` IS the
   pane width, so a `capPx` fallback makes one column swallow the whole view — which is what made a cursor stripe drawn
   at that width look wrong enough to suppress in the first place. The constant sits between the `MIN_COLUMN_WIDTH`
   floor (100) short names bottom out at and the 400 px `listing.briefColumnWidthMaxPx` ceiling users can opt into, so a
   provisional column reads as a column.
3. **Readiness is a state (`pending` / `ready` / `degraded`), never inferred from `rawWidths.length`.** An empty
   directory legitimately measures to `[]`, so length can't tell "no columns" from "no answer".
4. **Every failed attempt logs.** Retries log a `warn` naming the listing, the `BriefColumnsErrorKind`, and the attempt
   number; giving up logs one more. The original bug was undiagnosable from production logs precisely because both bail
   paths returned silently.

**Decision**: the pane width is NOT an input to the IPC, and there is no `capPx` effect. The backend measures TEXT,
which a resize can't change, so a resize re-clamps the widths already in hand: synchronous frontend math, no IPC, no new
chance to fail. **Why**: storing CLAMPED widths made `capPx` a fetch trigger, so every pane resize spent an IPC, and
each one could fail and (pre-fix) leave the pane with nothing. ❌ Don't reintroduce a `capPx`-change refetch.

**Decision**: a response is discarded only when the listing changed under it (an `epoch` bumped by `reset()`) or a NEWER
response already landed (a monotonic `requestId`). **Why**: the earlier guard bumped a generation on the way OUT of
every fetch, so merely ASKING again threw away an answer that was already in flight — and if the newer ask then failed,
the pane kept nothing. Asking is not answering.

Transient failures (`timeout`, `listingNotFound`, `other`, a thrown IPC) get two bounded retries at 150 ms and 400 ms,
cancelled on listing change and on unmount. `invalidItemsPerColumn` is a caller bug and is never retried.

All four rules are pinned end to end by `test/e2e-playwright/brief-cursor-visibility.spec.ts`, which arms the
`fail_next_brief_column_widths` E2E command (see `docs/testing.md` § E2E env-var hooks) and then asserts the cursor is
still drawn and every column is provisional-width. The failure has to be injected in the backend because a spec can't
make a healthy listing fail from JS: Tauri defines `window.__TAURI_INTERNALS__` and its `invoke` non-writable and
non-configurable, so wrapping them from a spec silently does nothing.

## Key decisions

**Decision**: `FullList`'s column header is a **sibling above** the scroll container, and pays the scrollbar's width
itself. **Why**: a native scrollbar spans its scroll container's full height, so a header inside the scroller puts the
pane's scrollbar right next to the column labels, which no native macOS list does. The cost of moving it out is that it
no longer shares the scroller's content box: the list's classic scrollbar (below) takes its width from the rows but not
from a full-width header, and every column would drift.

`FullList` closes that gap by measuring: `scrollbarWidth = max(0, listOffsetWidth - listClientWidth)`, reported by
`useScrollBoxSize` (`#lib/utils/scroll-box-size-action.ts`) on `.full-list`. ❌ Not `bind:clientWidth`: Svelte's size
bindings observe the BORDER box, which a scrollbar appearing doesn't move, so they kept the pre-overflow numbers. The
action observes the content box, so a window resize, a font-scale change, and a listing that starts or stops overflowing
all re-measure without a manual trigger. `BriefList` reads its client box through the same action. The number reaches
CSS as `--spacing-scrollbar-width` (overridden inline on `.header-row`: the lists style their bars, so the `:root` value
`#lib/ui/scrollbar-width.ts` measures from an unstyled probe isn't theirs), and `FullListHeader` spends it as
`padding-right: calc(var(--spacing-md) + var(--spacing-scrollbar-width))`. The header's background still runs edge to
edge, over the scrollbar's column, as a native list header does. It travels as a custom property rather than a
ready-made `padding-right` so the `calc` stays in the stylesheet, and because jsdom drops an inline `calc()` containing
a `var()` (which is why `FullListHeader.test.ts` asserts on the property).

**Decision**: both lists style `::-webkit-scrollbar` (`src/app-file-list.css`), so the bar is always visible while the
list overflows and takes its own strip instead of floating over rows. **Why**: macOS overlay scrollbars fade out and
paint over the content, hiding Full's cursor edge and Brief's bottom row; styling any part switches WebKit to a classic
bar regardless of the system "Show scroll bars" setting. With `overflow: auto` the strip exists only while the list
overflows, so a short listing's layout is unchanged. Brief's rows-per-column come from the shrunk `clientHeight`, which
is why the content-box observation above matters there too: with a border-box binding, the bottom row sat under the
horizontal bar.

❌ Don't move the header back inside the scroller, and ❌ don't reintroduce a header-HEIGHT offset between `scrollTop`
and the spacer: the two differ by the gutter alone (above), and adding the header's height on top makes the clamp eat
row 0, the `..` cursor. Both halves are pinned, by `FullListHeader.test.ts` and
`test/e2e-playwright/full-cursor-page-nav.spec.ts`.

Virtual-scroll math: `.full-list`'s own `clientHeight` IS the row area, bound straight to `rowAreaHeight` and fed to
`calculateVirtualWindow` / `getScrollToPosition` / `firstVisibleGlobalIndex` / `lastVisibleGlobalIndex` /
`getVisibleItemsCountUtil`. `scrollTop` and the spacer's offset differ only by `.listbox-region`'s gutter (see the
gutter gotcha below), which `spacerScrollTop` and `scrollToIndex` convert between. A11y: in BOTH views the listbox role
sits on a `.listbox-region` wrapper around `.virtual-spacer`, never on the scroller, because the scroll content holds
non-options **beside** it: both views' rename field (`../rename/RenameOverlay.svelte`). An empty listbox passes
`aria-required-children`, a listbox holding a non-option child doesn't. The empty state (`EmptyFolderState.svelte`) sits
outside the scroller for the identical reason. ❌ Don't move any of them inside to simplify the layout.

### The empty state

Both views render ONE `EmptyFolderState` when the listing has no rows and no load is covering them: "Nothing here
matches this filter" with the quick filter on (`isFiltered`; hidden items that match win over it), "Empty folder", or,
when the folder looks empty only because hidden files are off, "There are N hidden items in this folder." plus how to
reveal them (the live `view.showHidden` binding and the View menu path, or the menu path alone once unbound). The words
come from `empty-folder-text.ts`, which the pane's status announcer reads aloud too, so screen and speech can't drift.
The count is the backend's `hiddenCount` (`crates/cmdr-listing/DETAILS.md` § "The hidden count"), nonzero only while the
pane shows no rows and hides hidden files, so the views do no hidden-file logic of their own.

- **Placement: absolutely laid over `.row-area`**, the box below the header in both views, so it sits mid-pane in Full
  and Brief alike. Inside Full's `.full-list` it sat right under `..`: that's a plain block scroller, so a flex child's
  centering did nothing. Pinned by the hidden-items cases in `full-list.a11y.test.ts` / `BriefList.a11y.test.ts`.
- `pointer-events: none`, so a click on it still lands on the list background (double-click to the parent).
- Debug > Components > Empty states shows all three variants.

**`aria-activedescendant` names a row only when that row is RENDERED.** Both views derive the id from the rows in the
virtual window (`visibleColumns` / `visibleFiles`), not from `cursorIndex >= 0`: the cursor legitimately points at
nothing rendered in an empty folder, or when the user scrolls the cursor out of the window. Naming a missing id is a
critical axe violation (`aria-valid-attr-value`) and leaves a screen reader announcing a stale row. ❌ Don't "simplify"
it back to a `cursorIndex` bound like `cursorIndex < totalCount`, which still lies in the scrolled-away case. Pinned by
the empty-folder cases in `BriefList.a11y.test.ts` / `full-list.a11y.test.ts`.

**What a row says is ONE helper, `file-row-a11y.ts`**, and both views spread its `fileRowAttributes` on every option; ❌
no per-view copy of any of it.

- Both views are listboxes. Decision/Why: Full view isn't a `role="grid"`, because Cmdr's cursor is a row, never a cell;
  a grid with an active descendant needs a focused cell (or a treegrid row model), and VoiceOver table navigation over a
  virtualized grid (`aria-rowcount` / `aria-rowindex`) is a second untested surface. Full rows say their column values
  in the row name instead, and the sort state is in the header buttons' names. Revisit only if users ask for VoiceOver
  table navigation.
- The listbox is `aria-multiselectable`; `aria-selected` on an option means MARKED (always present, `false` included).
  The cursor is only `aria-activedescendant` plus `.is-under-cursor`, so code that finds the cursor row uses the class
  (`enter-menu.ts`, `context-menu-anchor.ts`), ❌ never `[aria-selected="true"]`.
- Every option, `..` included, carries `aria-posinset` (`globalIndex + 1`) and `aria-setsize` (`totalCount`). ❗ An
  option without them gets a position VoiceOver invents from the RENDERED siblings: a left-out `..` read "Parent folder
  (1 of 8)" beside "subfolder, folder (1 of 7)" (macOS 27.0, VoiceOver 10, 2026-10-15 spike), and under virtualization
  that count is wrong anyway.
- The name (`fileRowName`) is "{name} ({kind}, {badges})" (kind: folder, symlink, package, archive; a plain file has no
  kind word, its extension is in its name; badges: sync state, restricted, archived), then in Full view the size,
  "(modified) {date}", and "{status} in git": "src (folder), 4,096, (modified) 2026-10-14 10:30, Modified in git" (the
  "in git" keeps the status from echoing the date's "modified"; no parentheses, since the Git cell has no visible text).
  `..` says "Parent folder" in place of its name, then its cells like any row, its size as "(this folder) 36,860"
  (`parentRowSize`): that cell shows the CURRENT folder's total, and bare it sounded like the parent's (VoiceOver
  listening run, 2026-10-15). The kind comes from typed fields only; "package" from `FileEntry.isPackage`, set in Rust
  from the package list or, for a visible dotted folder, from macOS (`enrich_packages`), ❌ never the `pkg:` icon-id
  prefix.
- ❗ **Label in name (WCAG 2.5.3, axe `label-content-name-mismatch`)**: the row's VISIBLE words must run through the
  name unbroken and in visible order (axe compares word tokens after dropping punctuation and parentheticals). So words
  only the name says sit in parentheses (VoiceOver doesn't speak them), the size says `<dir>` while the cell shows it,
  `formatUnitList` joins with a comma and never an "and" (CLDR's unit list ends "B und C" in German), and the Git cell
  draws its letter from CSS `content: attr(data-glyph)`, since a text "M" between the Name and Ext cells would split the
  run. `modifiedPhrase` splits the catalog's "modified {date}" around the date, so translations keep working. Known gap:
  a middle-truncated name ("verylo…ename.txt") isn't word-for-word in the full name; axe would flag it, the E2E
  fixture's names are short.
- It's the option's `aria-label`, which REPLACES the name the row's content would give, so a badge that speaks through
  content (`FileIcon`'s sync badge, the restricted and archived `StatusGlyph`s) must also be in `fileRowName`. Add a
  badge, add its words there.
- Full view hands in the strings its cells already render (`rowSizeText` over the same `sizeTriads` the size cell draws,
  `date.text`, the git column's `labelFor`), so nothing formats twice. It's a plain function per rendered row: no
  `$derived` per row, no DOM reads; cost is bounded by the virtual window.
- The inline rename field is NOT in its option: ARIA makes an option's children presentational (axe
  `nested-interactive`), so the row keeps an empty name slot and `../rename/RenameOverlay.svelte` lays the field over it
  from beside the listbox. Pinned for both views by `test-list-focus.svelte.ts`.

Speech-level expectations (`file-list.vsr.svelte.test.ts`, `@guidepup/virtual-screen-reader`) guard this markup; what
VoiceOver really says is the listening harness's job.

**Row ids are per list instance** (`fileRowId(listId, index)`, `listId` from `$props.id()`): both panes and a
search-results list render rows 0, 1, …, and `getElementById` would hand a focused right list the left pane's row. The
listbox is the focus target (`focusList()`; the inner `.listbox-region` in both views, never the scroller) and names the
cursor row only while it holds focus, through `list-focus.svelte.ts`: the id lands one frame after focus, and lands
again a frame after the cursor row's node changes under an unchanged id (a navigation's new row 0), which WebKit
otherwise never announces. A plain cursor move shows at once. Pinned by `test-list-focus.svelte.ts`, run from
`full-list.a11y.test.ts` and `BriefList.focus.test.ts`.

**Don't reintroduce a header-height shift with a `Math.max(0, …)` clamp** between `scrollTop` and the spacer offset: a
band of `scrollTop` values then collapses to the same spacer state, and PageDown × 2 → PageUp × 2 lands inside it,
hiding row 0 (including the `..` cursor). The only legitimate translation between the two is `.listbox-region`'s gutter.
The pinned regression is `test/e2e-playwright/full-cursor-page-nav.spec.ts`.

**Decision**: Virtual scroll in frontend, data in backend **Why**: Sending 50k entries over IPC = 17.4MB, ~4s transfer.
Virtual scroll fetches only visible ~50 items on demand. Backend-driven caching eliminates serialization overhead.

**Decision**: Uniform row height per density setting (no variable height) **Why**: Variable height requires measuring
every row, defeating performance gains. Uniform height allows pure math: `scrollTop / itemSize = startIndex`.

**Decision**: Row text is 13 px (`--font-size-pane`, Finder's list size; the Windows look keeps Explorer's 12 px), its
own token apart from the UI's 12 px `--font-size-sm`; the row heights stay density's (16 / 20 / 28 px) **Why**: at the
flat line height a 13 px line box fits all three (compact's padded content box is 12 px, so the line spills 1 px into
the bottom padding, unseen), and the cells' 0.2em descender padding keeps glyphs unclipped. Every width measurer
(Brief's font ID, Full's Ext / Size / date columns) measures at `paneFontPx(scale)`
(`#lib/font-metrics/pane-font-size.ts`), which reads the token the active look resolves and keeps its fraction, so no JS
constant can drift from the CSS.

**Decision**: Prefetch buffer (~500 items) **Why**: Smooth scrolling requires data ready before user sees blank space.
Buffer balances memory (small) vs. IPC latency (reduces fetches).

**Decision**: Cache invalidation via `cacheGeneration` prop **Why**: Changing sort, toggling hidden files, or resizing
window requires fresh data. Parent bumps `cacheGeneration`, triggering a forced re-fetch. Both views keep the current
window until that fetch lands, then replace it atomically; clearing first creates an empty paint between directories.
Uses `$effect()` to react. The retained rows are paint-only: each cache records the epoch its rows were fetched in, and
`getEntryAt` / `indexOfEntry` see no rows while that lags the current epoch (the `..` row still resolves). **Why**: once
the pane stops loading, keys and commands act again, but until the forced fetch lands, index N in the old rows is a
different file than index N in the new listing, so a fast Backspace-then-Enter or a rename would hit the old folder.
Retained rows also paint under the `..` row they were fetched with (each cache records the listing id and parent row of
its rows), never the new listing's: the new `..` can be one of the old rows (`/a` → `/a/b/c` makes it `/a/b`), which
repeats a key in the keyed `#each` and shifts the old rows by one. Pinned in `full-list-cache.test.ts` and
`BriefList.retained-rows.svelte.test.ts`.

**Decision**: Icon prefetching only for visible entries **Why**: With 50k files, prefetching all icons = 50k IPC calls.
Virtual scrolling renders only ~50 items, so prefetch only visible. Re-fetch on scroll. The same visible-range pass in
`fetchVisibleRange` also drives Tier-C custom-folder icons: it collects the visible directory rows' paths and calls
`prefetchCustomFolderIcons` (→ backend `get_custom_folder_icon_ids`), which runs the `kHasCustomIcon` `getxattr` only
for that bounded on-screen set and returns `path:{dir}` ids to fetch, each flagged `followsAccent` for the gold recolor.
The bulk listing never pays the per-entry syscall; packages already arrive as `pkg:` ids from `get_icon_id`. `FilePane`
evicts a directory's `path:*` / `pkg:*` icons via `evictPerPathIconsForDir(loadedPath)` when its listing ends
(navigation away / unmount), so a folder re-iconed while away is re-detected next time it's shown.

**Decision**: Finder tag dots (`TagDots.svelte`) ride the same visible-range pass as custom-folder icons, and reserve
their cluster width in the column math **Why**: Tags (`com.apple.metadata:_kMDItemUserTags`) are a per-file `getxattr`,
too costly to read inline in the bulk listing (~6× an `lstat`), so the backend defers them. `fetchVisibleRange` calls
`commands.enrichTags(listingId, visiblePaths)` right beside `prefetchCustomFolderIcons` (gated by the `listing.showTags`
setting); the backend patches the cache and emits a coalesced `directory-diff`, which re-fetches the range and
re-renders the dots. `FilePane.handleListingComplete` additionally kicks off a low-priority **background sweep**
(`sweepTagsForListing`, 500-path chunks) so off-screen rows get tags too; it's cancelable — each chunk re-checks the
pane wasn't destroyed and the listing is still current (`loadGeneration` / `listingId`). The dots cluster at the right
edge of the Name cell: in **Full** mode the Name column is `1fr`, so flexbox gives the dynamic-space behavior for free
(name `flex: 1; min-width: 0` truncates, `TagDots` is `flex-shrink: 0`); in **Brief** mode columns are
width-constrained, so `brief_columns.rs` adds a per-row `tag_cluster_width` suffix (a pure function of the colored-tag
count, mirroring `tagClusterWidthPx` in `tag-dots-utils.ts` — keep the two in sync) before taking the per-column max, or
the dots would clip the next column. Tags arrive after first paint, so the column grows once when the tag batch lands:
one accepted "settle" per directory, which is a deliberate trade against holding first paint for the xattr pass. Only
colored tags (index 1-7) draw a dot; colourless tags (index 0) are dotless but still listed in the cluster's accessible
label.

**Decision**: Brief columns shrink-wrap to the widest filename in each column, with the backend measuring widths and the
frontend rendering to those measurements **Why**: Long filenames deserve their full width while short ones let the user
scan more columns at once. The Rust backend owns the text data and the font metrics cache, so it computes the widest
filename's text width per column in one IPC call
(`get_brief_column_text_widths(listingId, itemsPerColumn, hasParent, fontId, includeHidden)`). The FE stores those raw
text widths and DERIVES `columnWidths` from them: add CSS chrome (icon + gaps + padding), clamp to
`[MIN_COLUMN_WIDTH, capPx]` where `capPx = min(usableWidth, the user's optional cap)`. A `prefixSums` array (`$derived`)
drives all virtual-scroll math: `totalSize` is the final prefix sum, `calculateVirtualWindowVariable` binary-searches
`prefixSums` for the visible range, and `getScrollToPositionVariable` looks up exact column edges (all scaled past the
width cap, § "Virtual scrolling"). Scrollbar size and cursor visibility now agree with what's actually rendered.
`transition: width 300ms ease` still animates width changes within a directory; nav resets snap via the `skipTransition`
2-rAF trick. Unmeasured columns render at `provisionalColumnWidth(capPx)` and the cursor is drawn regardless; see §
"Cursor visibility never waits on measurement" below. The initial fetch after a dir change skips the 50 ms coalesce so
that gap is as short as possible; re-fetches during resize keep the coalesce.

**Decision**: A single `$effect` keeps the cursor in view, depending on `cursorIndex`, `containerWidth`,
`containerHeight`, and `columnWidths` **Why**: With exact prefix-sum math, every input that could move the cursor's
column out of view is a state read, so one consolidated effect replaces the old height-only effect plus the implicit
width-resize gap. It re-runs naturally when `columnWidths` changes (widths arriving, or a re-clamp after a resize), so a
fast resize-drag → fetch → widths-arrive sequence ends with `scrollToIndex(cursorIndex)` settling the view exactly once.
PageUp/PageDown step distance is content-dependent, derived from `prefixSums` directly (not from the container width),
so a "page" of skinny columns moves more files than a page of wide ones. Intentional UX: the step matches what's
visible.

**Decision**: Shrink-wrap Ext / Size / date columns from the rows **currently on screen**, not the prefetch buffer or
the full directory **Why**: The name column should keep every spare pixel, so columns track live content. Pretext's
canvas measurement is fast enough to recompute on every scroll row-crossing and window resize. The 300ms
`grid-template-columns ease` transition (on both `.header-row` and `.file-entry`) smooths the resulting width changes.
Dir switches snap instead of animating (see Gotcha below). The `..` row's (often huge) recursive size only contributes
when that row is actually on screen. Otherwise the size column would stay oversized after scrolling past it.
`SelectionInfo` keeps using `measureDateColumnWidth` (worst-case sampling) because it renders a single-entry snapshot
with no "visible set" to measure from.

**Decision**: While the same rows stay on screen, the Size column grows at once but never shrinks
(`holdSizeColumnWidth`, keyed in `FullList` on listing, cache generation, visible range, and every measuring setting).
**Why**: index updates rewrite folder sizes in place, and a folder's hourglass or unit coming and going moved the width
back and forth (66 px ↔ 92 px on a pane sitting on `~`). Each move ran the 300 ms transition over every row, and the
transition resized every name cell per frame, so an idle pane rewrote name cells about 900 times a minute (measured
2026-09-23, dev build, pane on `~` with indexing on). Scrolling, resizing, navigating, or a settings change lets it
shrink-wrap again; a directory diff doesn't (a home folder takes one every few seconds, and each let the column shrink
only for the next index update to grow it back). Ext and Modified don't move on index updates and always follow.

**Decision**: The date column renders as one segment list with tabular figures, no split. **Why**: Earlier the column
split into a fixed-width date half plus a time half so the times lined up across rows despite proportional digits. With
`font-variant-numeric: tabular-nums` on `.col-date` every digit takes the same advance, and every token format (`YYYY`=4
digits, the rest zero-padded to 2) emits a fixed character count, so all dates are the same width and align on their
own. The contract: `formatDateForDisplay` (in `lib/settings/format-utils.ts`) returns a `FormattedDate` whose `segments`
is the ordered segment list; `computeFullListColumnWidths` measures the joined string once per row (tabular-aware, see
the digit gotcha below); `FullList` walks the segments, wrapping any with a non-null `ageClass` in an age-tier span.
Tooltips/MCP/status bar see the joined string via `FormattedDate.text`.

**Decision**: Column-width measurers (canvas in `full-list-utils.ts`, pretext in `measure-column-widths.ts`) cache their
measurer/context per text scale and rebuild on the **debounced** "settled" scale event from
`lib/text-size.svelte::onDebouncedScaleChange`, not on every reactive read. **Why**: the CSS layer reflows immediately
via `--font-scale`, so users see text grow live. Recomputing per-column widths on every slider step would thrash pretext
rebuilds. Coalescing to the same 1 s + idle window the font-metrics IPC uses keeps the UI smooth during drag and snaps
to correct widths once the user releases. `FullList` tracks the settle event via a local `scaleSettleTick` `$state` it
bumps from the subscription, then reads inside the column-width `$effect`. `BriefList`'s Brief-column widths come from
the backend `get_brief_column_text_widths` IPC, which uses the live font ID. The same `onDebouncedScaleChange` callback
triggers a refetch.

**Decision**: `listing.showExtensionInName` (default off) folds the extension back into the Name column and hides the
Ext column. **Why**: the Norton/Total Commander Name/Ext split confuses users who expect to see `launch.json` whole, not
`launch` with the `json` parked two columns over. Off keeps today's split. On: the Name cell renders `file.name`
verbatim (via `getNameColumnText`), and the Ext column header + cells aren't rendered. The renderer and the
width-measurer are one contract: `FullList`'s `gridTemplate` drops the Ext track and `computeFullListColumnWidths`
returns `ext: 0` in this mode, so the grid has no orphaned track and the Name column (`1fr`) absorbs the freed space.
The shared `getNameColumnText(name, isDirectory, showExtensionInName)` in `full-list-utils.ts` is the single name-text
decision both the cell and (implicitly, since name is `1fr` and unmeasured) the layout agree on.

Sort-by-extension keeps its CLICK affordance in this mode: `FullListHeader` splits the single Name-column header into
two `SortableHeader` triggers inside a `.header-name-ext` flex row (Name fills, Ext right-aligned and shrink-to-label),
both clickable, each showing its caret when active. The split lives INSIDE the `1fr` Name track, so the Ext trigger
costs the pane no column width and the measurer reserves none for it. ❌ Don't remove it: without it, `sort.byExtension`
(palette / shortcut) is the only route left. Pinned by `FullList.ext-in-name-header.test.ts` and
`FullListHeader.test.ts`.

Brief view is unaffected (it already renders `file.name` whole). The inline rename editor's span shrinks in this mode
(`renameSlotCovers` finds no Ext track) so it doesn't bleed into the Size column now that the Ext track is gone.

### Column model

**Decision**: one registry (`full-list-column-model.ts`) names Full's tracks (`ColumnId`: Name, Git, Ext, Tags, Size,
date, Attributes, in their default order `COLUMN_ORDER`; a tab's own order is § Reordering columns), which the user
toggles (`TOGGLEABLE_COLUMNS`: Tags, Size, Date, Attributes, as `ToggleableColumn`, generated from Rust's
`cmdr_menu::columns::FullColumn`), what a narrow pane drops first (`FIT_DROP_ORDER`), and what each header sorts by
(`sortColumnOf`). Every layout function and width record iterates it. **Why**: a new column is then a registry entry
plus a cell, with no ladder of per-column branches to keep in step.

- **What a row draws** is three narrowings, in `full-list-columns.svelte.ts`: the tab's `visibleColumns`
  (`TabState.visibleColumns`, default Size and Date, so tabs saved before this keep their look), then what the rows can
  fill (`wantedColumns`: no date track for a list with no dates, no Size without sizes, Ext unless
  `listing.showExtensionInName`, Git when automatic), then, in auto widths only, what fits (`fitFullListColumns`). The
  result, `present`, drives the grid, the header cells, the row cells, and the handles. Ext and Git get no toggle: Ext
  follows the setting and Git follows the repo.
- **Hiding a column keeps the sort**: visibility never touches the tab's sort, so hiding the sorted column leaves the
  rows in its order with no caret on screen; the menus still check it.
- **Persisted** as `PersistedTab.visibleColumns`, an array in menu order (`serializeVisibleColumns`); absent or
  malformed reads as the default, unknown ids drop, an empty array is "all off" (`parseVisibleColumns`). The set lives
  in tab state as a `ReadonlySet` replaced whole on every toggle, so a new tab's copy never shares it.
- **Tags and Attributes cells**: `tagsCellParts` (`tags-cell.ts`, drawn by `../selection/TagsCell.svelte`) and
  `attributesCellText` (`attributes-cell.ts`) are each the ONE source for the cell, its hover text, and
  `computeFullListColumnWidths` (which folds the visible rows through them only while the column is on, via
  `measureTags` / `measureAttributes`; off, the track measures its header label). The geometry constants
  (`TAGS_CELL_PART_GAP`, `TAG_PILL_*`) are applied inline by the cell from the same exports (what the cell draws:
  `../selection/DETAILS.md` § Tag colors, dots, and pills), and the Tags width is capped at about 24 characters
  (`TAGS_CAP_SAMPLE`) so a long list ellipsizes instead of squeezing Name. The Attributes cell is the `rw-r--r--` code
  (`s`/`S`/`t`/`T` for setuid, setgid, sticky; empty where `permissions == 0`) plus short flag letters after a space:
  user flags L, H, A, N (Locked, Hidden, Append-only, No-dump), DOS flags R, H, S, A. The letters are constants in
  `attributes-cell.ts`, fixed English initials like `rwx`, never in the catalog; the names are translated, in the
  tooltip and the screen-reader text. The bits are named in `listed-flags.ts` (`USER_FLAG`, `DOS_ATTRIBUTE`); ❌ no bare
  numbers in components. Both headers are `SortableHeader`s, and Brief's header row offers both sorts after Added.
- **Name's dots hand over to the Tags column**: `FullList` draws them only while `listing.showTags` is on AND `present`
  lacks `tags` (a column the narrow-pane fit dropped gives them back). The Name measurer (`showTags` arg) follows the
  same flag. `paneWantsTags` gets `tagsColumnShown` from the toggle (`visibleColumns`), so the sweep and fast path read
  tags exactly while something shows them. `FilePane` derives it ONCE and hands it to both lists as `wantsTags` (the
  open, `set_listing_wants`, and the visible-range fast path all read that one value); a list with no pane (search
  results) reads no tags.
- **Row names stay whole**: a row's accessible name keeps its size and date phrases whether those tracks are hidden or
  fitted out, so a screen reader hears the same row in every layout. The Tags and Attributes phrases join it while their
  column is toggled on ("(tagged) Red Work", "(attributes) rw-r--r-- L (Locked)": the visible words bare and in order,
  the spelled-out flags in parentheses). The tags phrase lists every tag in the cell's order (dots first, so "Red"
  before "Work" even when it's only a dot) and also joins while the Name cell's dots carry the tags (Tags column off,
  `listing.showTags` on), in Full and Brief alike: the dots say nothing in words.
- Pinned by `full-list-column-model.test.ts`, `full-list-column-fit.test.ts`, and
  `FullList.column-widths.svelte.test.ts` § visibility.

### Narrow panes drop columns

**Decision**: a Full pane in auto widths too narrow for every wanted column drops `FIT_DROP_ORDER` one at a time
(Attributes, then Tags, then the date, then Ext), Finder-style; icon, Name, Git, and Size always stay.
`fitFullListColumns` (`full-list-column-fit.ts`) decides from the pane's own scroller `clientWidth` (so the splitter
counts, not just the window) and the measured widths: a column stays while Name keeps `FULL_NAME_MIN_WIDTH` (120 px,
about 18 characters) × the text scale. **Why**: with the splitter at its 25 % limit (~240 px pane in a 950 px window,
~175 px at the 700 px minimum), `icon 1fr ext size date` left Name 0 px wide.

- A list whose kind says its rows carry no dates (`ListWords.rowsHaveNoDates`, a share list) wants no date track, and
  Ext fits against Name alone. One whose rows carry no sizes (`ListWords.rowsHaveNoSizes`) wants no Size, which drops it
  everywhere: its track, cells, header, and the row's accessible name. A kind whose Ext holds prose
  (`ListWords.extIsProse`) gets the measurer's `extProse`, capping Ext at `PROSE_CAP_SAMPLE` instead of
  `EXT_CAP_SAMPLE`. All default off, so a folder's layout is untouched (pinned in `measure-column-widths.test.ts` and
  `FullList.narrow-pane.test.ts`).
- A kind's trailing action row (below, § "The trailing action row") is no column's business: it spans the row as one "+"
  and its words, and no measurer sees it.
- A kind that names its date column itself (`ListWords.dateHeader`, the Servers list's "Last used") hands the words to
  the header, the measurer, and each row's accessible name ("(Last used) {date}"); the column still shows and sorts by
  `displayedDateColumn`'s date. A row's status dot (`file-list-utils.ts::rowBadgeFor`, a Servers row's or a saved
  share's) is chosen outside `FileIcon` like the sync badge, decorative, with its words in the row's name
  (`file-row-a11y.ts`). Pinned in `FullList.servers-list.test.ts`.
- A dropped Ext behaves exactly like `showExtensionInName`: `FullList`'s `extInName` (setting OR narrow) drives the
  cells, the grid template, the header's split Name/Ext triggers, the rename span, and the row name's restic host. A
  dropped date drops its cells and its header cell and menu button (the date sorts stay in the header's right-click
  popup), but the row's accessible name keeps the date phrase: a screen reader hears the same row at any pane width, and
  the conformance report's "size and date" rows stay true.
- ❌ Feed the fit the widths measured with the SETTING, never the fitted layout: a dropped Ext would measure `ext: 0`,
  fit again, and flap. The measurer still measures Ext and date while they're hidden, so nothing waits when they return.
- **A scroll never pops a column**: the fit reads `fitWidths`, `columnWidths` latched per measuring key (listing,
  generation, every measuring setting, scale). It follows along until the visible range first moves under that key, then
  freezes; a new key or a pane resize re-latches. **Why**: the tracks shrink-wrap the rows on screen, so scrolling from
  folders to `.controller` files widens Ext, and a pane near a threshold dropped the date mid-scroll. Following until
  the first move (rather than latching the first measurement) lets a navigation's retained rows hand over to the fresh
  ones. Pinned by `FullList.narrow-pane-scroll.test.ts`.
- Thresholds follow the latched widths, so they move with content and text size. The Ext floor (`MIN_EXT_WIDTH`, 28 px)
  scales with text size like the measured text (`measure-column-widths.scale.test.ts`). Measured in the demo build
  (2026-11-04, the `~` demo folder): at 100 % Ext 28, Size 46, date 113 px, so the date drops below 379 px and Ext below
  258 px; a 950 px window split 50/50 (475 px) keeps everything, and the 700 px minimum split 50/50 (350 px) drops the
  date. At 150 % (icon 24, Size 65, date 161) a 475 px pane drops the date and a 320 px one drops Ext too.
- Unmeasured (`clientWidth` 0) keeps the full layout. Pinned by `full-list-column-fit.test.ts`,
  `FullList.narrow-pane.test.ts`, and `FullListHeader.test.ts`.

### Resizable columns (#804)

**Decision**: each tab's Full view is in one of two modes, `TabState.columnWidths: ColumnWidthsState`
(`full-list-column-widths.ts`). **Auto** is everything above (shrink-wrapped Ext/Size/date, Name `1fr`, the narrow-pane
fit). **Manual** is Total Commander's: every track has a fixed width the user dragged. **Why**: long names or a wide
date format want a hand-set layout, and Total Commander users expect it; per tab so a downloads tab and a code tab
differ.

- **Modules**: `full-list-column-widths.ts` is the pure model (the state type, `layoutColumns`, `columnBorders`,
  `dragColumnWidth`, scale conversion), `full-list-column-resize.svelte.ts` the drag gesture, and
  `full-list-columns.svelte.ts` binds them to one mounted `FullList` (what shows, rendered widths, grid template,
  handles, `setAuto`, `setVisible`). `FullListHeader` draws the handles; `FullList` only wires props and the horizontal
  scroll.
- **Stored at text scale 1**: `storedWidths` divides by the effective scale on save, `renderedWidths` multiplies on use,
  so a text-size change keeps the proportions. Persisted with the tab in `app-status.json`
  (`PersistedTab.columnWidths`); `parseColumnWidthsState` requires only Name and reads every other known track when
  valid, anything without a valid Name as auto, so old tabs load in auto. A track with no stored width renders at its
  auto width (Git until sized, a column toggled on after the layout was saved).
- **Downgrade-safe**: builds before toggleable columns read a manual layout missing Ext, Size, or the date as auto, so
  every manual write goes through `withLegacyTracks` (in `full-list-columns.svelte.ts`'s commit, and in
  `seedManualWidths`), filling those three from the auto widths while hidden, at least 1 px (auto measures Ext at 0
  under "Show extension in name", and those builds refuse a non-positive width too). Extra keys (Tags, Attributes) are
  ignored by those builds. ❌ Don't drop it to "clean up" a hidden track's stored width: the user's layout would read as
  auto after a downgrade.
- **Who owns it**: the tab (`tabs/DETAILS.md`). `FullList` takes `columnWidthsState` + `onColumnWidthsStateChange`; no
  callback means the widths aren't the user's (the search-results snapshot pane, query results) and no handle renders.
  Every new tab copies the active tab's state (`tabs/DETAILS.md`).
- **Manual layout**: every track is a fixed px width, Name included (Total Commander's model), so every border drag
  shows. In a pane wider than the tracks, the spare room sits empty after the last column; the rows and the header still
  span the full width, so the stripe, selection, and cursor fills and the marked-file bar run edge to edge as in auto.
  `layoutColumns` returns `contentWidth` (row chrome + every track + gaps). Wider than the scroller, the list scrolls
  horizontally: `.full-list.has-manual-widths` turns on `overflow-x: auto`, `.listbox-region` takes
  `min-width: contentWidth`, and the header (still the sibling above the scroller, see § Key decisions) gets the same
  `min-width` plus `transform: translateX(-scrollLeft)` under the container's `overflow-x: clip`. `handleScroll` returns
  early when only `scrollLeft` moved, so a horizontal scroll never refetches rows. The narrow-pane fit is off in manual
  mode (`present` is everything wanted); visibility and `showExtensionInName` still drop tracks.
- **The drag** (`createColumnResize`): the border's handle resizes the column on its LEFT, the last one included.
  Primary button only; pointer capture; the move is rAF-throttled into an `override` the layout renders; one commit on
  pointer-up (Escape cancels). Under `RESIZE_DRAG_THRESHOLD_PX` (3 px) it's a click and commits nothing. The first
  committed drag in auto seeds manual from the widths on screen, Name included (its rendered `1fr`, floored at 1 px so a
  stored 0 never reads back as auto), so nothing jumps. While dragging, the header and rows drop the 300 ms
  `grid-template-columns` transition (`no-transition`).
- **Double-click a border** fits that column to the visible rows: every optional track takes auto's measurement
  (`computeFullListColumnWidths`), Name `measureFullListNameWidth` (the widest visible name with its icon chrome). The
  tab stays manual.
- **Min widths** (`computeFullListMinWidths`): each column's header label plus the active caret allowance (the date adds
  its menu button and fallback glyph), so a header never clips. Cells narrower than their text truncate with an
  ellipsis; the cell's existing `title` carries the full value. The renderer/measurer contract is untouched: manual mode
  renders the same cell text, it only stops sizing tracks from it.
- **Handles**: `div.column-resize-handle`, a 6 px strip straddling the border, `role="separator"`,
  `aria-orientation="vertical"`, `aria-valuenow/min/max`, labelled "Resize the {column} column". Siblings of the sort
  buttons, never inside one, and the pointerdown stops propagation, so no drag or double-click can sort. Not focusable:
  the keyboard resizes from the header.
- **From the keyboard**: on a focused header, the pane divider's keys (`pane.moveDividerLeft` / `pane.moveDividerRight`,
  matched by command, so a rebound key works) resize that column 10 px a press, and a held key repeats
  (`handleResizeKey` in `FullListHeader`, `nudge` on `createColumnResize`). A nudge starts from `currentWidths()` and
  goes through `commit`, so it leaves auto and saves as a drag does. At a limit nothing commits, and "narrower" never
  widens a column auto drew under its floor. The key is claimed at the limits too, so the divider never moves from such
  a header; where the widths aren't the user's, the divider keeps its keys. "Name" and "Ext" sharing one track both
  resize Name. The 300 ms width transition is off while the keys resize (`nudging`), as under a drag: a held key would
  outrun it, so the border would trail the key. The rows scroll along sideways, and the header with them, so the border
  being moved stays in view (`scrollLeftToShowBorder`). A screen reader hears the width once, 700 ms after the last
  press. **Decision/Why**: the hint lives in the header's tooltip, which also shows on keyboard focus and is the
  button's `aria-describedby`; a command's `description` renders nowhere, so it can't carry one.
- **The toggle**: ticking returns the tab to auto; unticking seeds manual from the widths on screen
  (`FullList.setAutoColumnWidths`). The menu check and availability: `../pane/DETAILS.md` § "Full-view columns:
  visibility and automatic widths".
- Pinned by `full-list-column-widths.test.ts`, `full-list-column-resize.svelte.test.ts`, `FullListHeader.test.ts`,
  `FullList.column-widths.svelte.test.ts`, `measure-column-widths.resize.test.ts`, and the E2E spec
  `test/e2e-playwright/column-widths.spec.ts`.

### Reordering columns (#2132)

**Decision**: each tab keeps its own order for the tracks after Name, `TabState.columnOrder: ColumnOrder`
(`full-list-column-model.ts`), a permutation of all six (Git, Ext, Tags, Size, date, Attributes), hidden ones included.
Name always comes first. **Why Name is fixed**: it's the row's identity, the `1fr` track auto widths size from (a Name
in the middle would push the fixed columns apart), and where the rename field opens. **Why every other track moves**:
Total Commander users put Ext after Size, or the date before Size, and Git and Ext are columns like any other once they
have tracks. **Why hidden ones keep a place**: a column toggled back on returns where the user put it.

- **Moves land among the shown columns** (`moveColumnAmong`): a drop slot or a key step gives an index among what's on
  screen; the column lands right before the shown column it now precedes (or right after the last), and every hidden one
  keeps its place relative to its neighbors.
- **What follows the order**: the grid tracks (`layoutColumns`' `order`), the header cells (rendered in order, so ←/→
  and a screen reader walk them as seen), and the row cells. A row keeps one DOM order and places each cell with an
  inline CSS `order` (`cellOrder` in `FullList`): its spoken name is an explicit `aria-label`, so DOM order is never
  read there, and a keyed `each` per row would cost every row. ❌ No CSS custom properties for it: stylelint refuses
  unknown properties and `var()` fallbacks.
- **What doesn't**: the narrow-pane fit's drop order (`FIT_DROP_ORDER`, a priority of what matters least, so a moved
  Attributes still drops first), the "Show … column" menus (View > Columns and the header popup list
  `TOGGLEABLE_COLUMNS`: a stable menu stays findable by habit, and it lists hidden columns, which have no on-screen
  place), and a row's spoken name (fixed, so a screen reader hears the same row in every layout).
- **The rename field** spans Name plus the Git and Ext tracks right after it (`renameSlotCovers`), whose cells give way;
  moved elsewhere, they keep drawing their cells, and the field never reaches a column past them.
- **The drag** (`full-list-column-reorder.svelte.ts`) is the tab drag's: the shared gesture, slot math, and overlay
  (`../reorder-drag/DETAILS.md`). A press on a sort button or the Git label past Name grabs that column; a press on
  Name, the date's Sort by menu button, or between headers doesn't, and nor does a lone column. Slots and the line come
  from the layout (`columnBorders`), so they match the rows' tracks; the line for the first slot sits in the gap after
  Name. Vertically, the drop zone is the header plus one header height above and below (it's one short row). A resize
  handle stops its `pointerdown`, so a press on a border always resizes; a press under the 5 px threshold is a click and
  sorts; the click after a drop is swallowed, so a drag never sorts; Esc cancels. The grabbed header stays dimmed in its
  slot.
- **The keyboard path**: on a focused header, the keys that move a tab (`tab.moveLeft` / `tab.moveRight`, ⌘⌃⇧← / → on
  macOS, Ctrl+Shift+PageUp / PageDown elsewhere, rebindable) move that column one step, claimed so the tab stays put.
  **Why those keys**: they already mean "move this along its row", and ⌥← / ⌥→ (the Menu primitive's ⌥↑ / ⌥↓ turned
  sideways) are Back and Forward, a native menu accelerator on Windows and Linux that the webview never sees. On Name
  they're claimed too and say Name stays first; past either end they're a quiet no-op, as for tabs. Focus stays on the
  moved header. The Git label isn't focusable, so Git moves by dragging or by moving its neighbors past it.
- **Announced**: every move (drag or key) speaks "Moved the {column} column to position {n} of {count}" through the
  header's own `LiveAnnouncer`.
- **Who owns it**: the tab. `FullList` takes `columnOrder` + `onColumnOrderChange`; without the callback (search
  results) nothing reorders. Persisted as `PersistedTab.columnOrder` (`../tabs/DETAILS.md` § Persistence); a new tab
  copies the active tab's. `cmdr://state` reports a reordered tab as `[columns: …; order: …]` (`TabInfo.column_order`,
  `crates/cmdr-tools/src/resources/panes.rs`).
- Pinned by `full-list-column-model.test.ts` (parse, moves, rename span), `full-list-column-reorder.svelte.test.ts` (the
  drag), `FullListHeader.test.ts` § column order (keys, announcements), `FullList.column-order.test.ts` (header, tracks,
  rows, rename), `../tabs/tab-operations.column-widths.test.ts` § column order (inheritance, persistence), and the E2E
  spec `test/e2e-playwright/column-order.spec.ts`.

## Gotchas

**Gotcha**: Rows are keyed by `createRowKeys` (path plus a count for a repeat), ❌ never by path alone. A share the OS
mounted can list two files under one path (`crates/cmdr-operations/DETAILS.md` § "Two files under one listed name"), and
Svelte throws on a repeated key in release builds too, so opening such a folder replaced the pane with its reload panel.
Anchor: `same-path-rows.views.test.ts`.

**Gotcha**: The gutter that keeps the cursor and selection fills off the pane edges lives at a DIFFERENT level in each
view, and can't be hoisted to `FilePane`'s `.content` (that insets the column header's background and leaves bare strips
at both ends). In Brief view it sits on `.brief-list`, the scroll surface itself, which is why the column math subtracts
it (`usableWidth` / `usableHeight`). In Full view it sits one level deeper, on `.listbox-region` (rows only), because
`.full-list`'s `clientHeight` is bound straight to `rowAreaHeight` and padding there would silently inflate the row-area
height the virtual-scroll math runs on. `.header-row` carries double horizontal padding to match, keeping its grid
aligned with the rows while its background stays full-bleed.

**Gotcha**: BOTH views measure their scroll surface with `bind:clientWidth` / `clientHeight`, which report the content
box PLUS the element's own padding — so any layout math that asks "how much fits" must subtract the gutter, or the
rightmost column and the last row of each column render clipped. Brief view derives `usableWidth` / `usableHeight` and
feeds those to the per-column cap, the virtual window, scroll-into-view, and items-per-column; the raw `containerWidth`
/ `containerHeight` survive only as `> 0` liveness checks.

**Gotcha**: Full view's vertical gutter shifts the virtual spacer inside the scroll content, so container `scrollTop`
and spacer offset differ by `GUTTER_PX`. **Why**: `.listbox-region`'s block padding sits ABOVE the spacer. Both
conversions are corrected — `spacerScrollTop` subtracts the gutter, and `scrollToIndex` adds it back when writing
`scrollContainer.scrollTop` (special-casing `0` so scrolling to the first row still shows the top gutter). Skipping
either drifts the cursor-into-view by a gutter at the list's ends. Each view keeps its own `GUTTER_PX`, which must stay
in sync with its element's `padding`.

**Gotcha**: Both views' header rows open with a dead `.header-icon` spacer, and their left inset is the scroll surface's
gutter PLUS `.file-entry`'s own padding. **Why**: without it the first heading sits above the file ICONS instead of the
file NAMES. Full view gets the alignment from sharing `gridTemplate` with the rows; Brief view's header is a plain flex
row, so it reproduces the row's geometry by hand (inset, icon-width spacer, `--spacing-sm` gap). `SortableHeader`'s
negative horizontal margin is what makes the LABEL, not the button box, land on the alignment point, so don't remove it
while "fixing" a 4px offset.

**Gotcha**: Both scroll containers carry a `data-file-list-surface` attribute (`.brief-list` and `.full-list`) — don't
drop it. **Why**: the pane's double-click-to-parent gesture (`pane/input/pane-background-dblclick.ts`, gated by
`behavior.doubleClickPaneNavigatesToParent`) hit-tests on it to tell "empty list background" from a row or the Full-view
sort header. It can't key off `[role="listbox"]`: in Full view the listbox spans only the rows, so the empty space below
a short listing falls outside it and the gesture silently no-ops there (the original bug). The surface fills the pane in
both views, so it covers that gap. Remove the attribute and double-click-to-parent quietly dies with no view-level test
catching it (the contract is covered in `pane/input/pane-background-dblclick.test.ts`).

**Gotcha**: `$state()` cannot live in `.ts` files **Why**: `virtual-scroll.ts` is pure functions. Reactive state must be
in `.svelte` or `.svelte.ts`. Math functions return plain objects consumed by `$derived` in components.

**Gotcha**: `full-list-cache.svelte.ts` takes ONE GETTER PER DEPENDENCY, never a single getter returning a bag of them.
**Why**: a bag is read whole, so every host `$effect` subscribes to every field in it, and an unrelated field moving
re-runs all of them — concretely, the `..` row's stats were refetched on every `directory-diff` tick. Separate getters
let each effect subscribe to only what it reads. The same shape applies to any store this file grows.

**Gotcha**: File watcher diffs shift indices while scrolled **Why**: If 20 files added before cursor, visible range
shifts by 20. Must recalculate virtual window when `totalCount` changes.

**Gotcha**: When `hasParent = true`, UI indices are 1-based **Why**: Index 0 is ".." parent entry (not in backend
cache). Real files start at index 1. Adjust: `cache_index = ui_index - 1`.

**Gotcha**: The ".." row shows the CURRENT folder's recursive size, not the parent folder's **Why**: The `..` row's size
column is otherwise wasted space. Showing the total for the folder the user is browsing (sum of everything visible plus
unloaded entries) answers "how much is in here?", more useful than "how big is the place I'd go if I pressed Backspace."
Implementation: `createParentEntry(parentPath, stats?)` in `file-list-utils.ts` takes optional stats;
`BriefList`/`FullList` fetch them via `getDirStatsBatch([currentPath])` on dir change, then take the pushed `currentDir`
from `listing-index-sizes-changed` (`applyIndexSizes`, no IPC); a `full` change re-reads through
`updateIndexSizesInPlace(cachedEntries, currentPath)`.

**Gotcha**: Scroll position must use `transform`, not absolute positioning **Why**: Absolute positioning causes full
layout recalc. `transform` uses GPU compositor for 60fps.

**Gotcha**: Cache re-fetch during scroll uses range expansion **Why**: If visible range is [100, 150] but cached is [0,
200], don't re-fetch. If scrolled to [250, 300], expand fetch to [0, 550] to include buffer. `shouldResetCache()`
handles this.

**Gotcha**: The Size and Modified columns render with `font-variant-numeric: tabular-nums`, but canvas/pretext can't
measure that OpenType feature (the canvas `font` shorthand has no slot for it). **Why**: `measure-column-widths.ts`
models it by substituting every digit with the font's widest digit (`tabularize`) before measuring, so the
shrink-wrapped column matches what the DOM draws. Without it, a row of narrow digits (`11/11/1111`) renders wider than
measured and ellipsizes. If you drop tabular figures from a numeric column, drop its `tabularize` call too.

**Gotcha**: `HEADER_CHROME_ACTIVE/INACTIVE` in `measure-column-widths.ts` are tied to `SortableHeader`'s flex gap +
caret glyph (4px gap + 8px caret = 12px active, 0px inactive). The button keeps 4px horizontal padding for hover-state
breathing room, but an equal negative margin (`margin: 0 calc(-1 * var(--spacing-xs))`) pulls it back out so the label
still lines up with the data cells below. Only gap+caret count toward the track width. **Why**: If you change those CSS
values or the caret size/markup, update the two constants or column widths drift. The values aren't derived from the
live DOM because pretext measurement runs without a reference element. Everything is computed from the pre-known chrome
formula. `HEADER_FALLBACK_GLYPH` (18px: 4px gap, `StatusGlyph`'s 2px margin, 12px icon) mirrors the date header's
fallback glyph the same way, and `HEADER_DATE_SORT_MENU_BUTTON` (20px: `DateSortMenuButton`'s 12px icon, its padding
canceled by an equal negative margin, plus `.header-date`'s 8px gap) the Sort by menu button that always shares the date
track.

**Decision**: The Full date header carries a Sort by menu button (`DateSortMenuButton.svelte`), left of the caret in a
`.header-date` wrapper so the grid keeps its tracks. It opens the native date popup
(`src-tauri/src/menu/header_sort_menu.rs`) anchored under itself on click, Enter, or Space; a right-click anywhere on
either view's `.header-row` opens the same popup at the pointer (`onSortMenu(null)`). The menu button comes BEFORE the
date header in DOM order, so pane chrome's ←/→ walk the row left to right, and it's a plain button (❌ no `tabindex`,
`pane/DETAILS.md` § Pane chrome). Its Enter / Space open the menu in `keydown` with `preventDefault`, ❌ never a
synthesized click, which would bubble to the pane and pull focus back to the list. `aria-expanded` holds while the show
command is in flight (`popup()` blocks in Rust until the menu closes). Opening and picking go through
`pane/sorting/sort-operations.ts` (`openHeaderSortMenu`, `pickSortColumn`): the menu checks the pane's REQUESTED column,
and picking it does nothing. **Why native**: like every row, tab, and breadcrumb menu, a muda popup is OS-native,
VoiceOver-ready, and keyboard-anchored through `MenuAnchor`. **Why the menu button is Full's only**: Brief already shows
a button per date, so it gets the right-click alone, which keeps the two views' header gestures alike.

**Decision**: The Full date column shows ONE date, `displayedDateColumn` (`../displayed-date.ts`) of the sort its rows
were fetched under (`full-list-cache.svelte.ts`'s `rowsSort`, captured with the rows like their `..` row). Cells, the
header label and fallback glyph, the measured width, the row's accessible name, and the cell's lazy date tooltip all
read it. **Why**: the pane takes a new folder's effective column at `listing-complete`, one fetch before the new rows
replace the retained ones; read live, those old rows would show the new folder's date. The header still sorts by (and
lights up for) the REQUESTED date (`dateHeaderSortColumn`). Pinned in `FullList.displayed-date.svelte.test.ts`. What
VoiceOver hears from the date header, a fallback's reason included, is `SortableHeader`'s name
(`../selection/DETAILS.md` § "`SortableHeader.svelte`"); it is a "menu button" by its `aria-haspopup`.

**Decision**: Brief's header has a button per sort column (Name, Ext, Size, Modified, Created, Added), and in a date
fallback the REQUESTED date's button carries the `fallbackNote` glyph
(`pane/sorting/sort-fallback.ts::sortFallbackNote`, the same sentence Full's date header uses). Brief rows show no date,
and their accessible name stays the bare name: the date reaches sight and VoiceOver through `SelectionInfo`'s visible
date line, which reads `displayedDateColumn` of the same `effectiveSortBy` the list gets
(`listing-presentation.svelte.ts`). Six `flex: 1` buttons ellipsize their `.label` in a narrow pane; the glyph is
`flex-shrink: 0` so it never does. Pinned in `BriefList.date-headers.test.ts`.

**Gotcha**: Width transitions would "slide" on dir switches, because the header (FullList) and columns (BriefList)
persist across navs **Why**: When `shouldResetCache` fires, both lists set a `skipTransition` flag and clear it after
two `requestAnimationFrame` ticks (one to paint with `transition: none`, one more before re-enabling). FullList also
holds widths while `cachedEntries` is empty so the brief post-nav gap doesn't collapse to header-only floors. Combined,
nav = snap; within-dir scroll/resize/stream-in = animated.

**Gotcha**: CJK / complex-script filenames may be slightly mis-measured **Why**: The frontend canvas measurer
(`#lib/font-metrics/measure.ts`) iterates explicit Unicode ranges covering Latin, BMP-printable characters, and common
emoji (U+1F300–U+1FAFF). The backend stores those widths per code point and falls back to the cached `average_width` for
anything outside the measured set, so column widths for CJK, Arabic, and rare-symbol filenames are approximate. Emoji is
fine (measured). Latin is fine (measured). Expanding the measured set is a follow-up.

**Gotcha**: Index-size refresh (`refresh_listing_index_sizes`) triggers a column-width refetch through the existing
cache-reset path, not a separate trigger **Why**: When `recursive_size` enrichment lands, the listing may re-sort; the
existing `cacheGeneration` bump propagates into BriefList's reset-cache effect, which calls the width store's `reset()`
(dropping the widths and every in-flight response) then `request()`. Don't add a separate trigger: it would
double-fetch.

**Gotcha**: No `will-change: transform` on `.virtual-window` (`FullList.svelte`). **Why**: it force-promoted a permanent
GPU compositor layer that WebKit kept re-backing on every scroll/content change, ballooning `IOAccelerator` (GPU) memory
to 1+ GB under heavy re-render; the `translateY` scroll still composites on demand. Don't re-add it, and don't reach for
per-row `contain: layout paint` either (it backfires: one retained backing store per row). The full
GPU/compositor-memory investigation — findings, the reclaimable-not-a-leak conclusion, the measurement methodology and
its gotchas, and kick-off context for any future high-memory report — is in
`docs/notes/performance/high-memory-gpu-compositor-investigation-2026-07.md`.

## Unit-testing a view

Both views compute their virtual window from the scroll surface's measured `clientHeight`, and the unit-test DOM
(happy-dom) has no layout engine, so that height is `0` and the window is zero rows wide. The list then renders no rows
at all — no error, no warning, and the data path can't complain either, because `fetchVisibleRange` swallows every
throw. A spec written without a viewport therefore asserts against an empty DOM and passes.

`mountFullList()` (`test-full-list.ts`) closes that. It installs a measured surface through `installLayoutMock()`
(`#lib/test-layout`, the generic mechanism), points `getFileRange` at an in-memory entry array serving the exact
`(start, count)` range asked for, fills in the twelve required props, and returns `rowNames()` / `hourglassRowNames()` /
`settle()` plus the `layout` handle for resizing and scrolling mid-test.

It also refuses to hand back a list that never rendered: on a listing with entries it waits for the FIRST BACKEND ENTRY
and throws naming it, so the original bug now fails at the mount instead of at no point at all (pinned by
`test-full-list.test.ts`). ❌ The wait is a condition, never a count of flush rounds — the number of hops from mount to
first painted row is an implementation detail, and a guessed count puts every spec back over an empty DOM the day one is
added. ❌ And not "some row rendered" either: the `..` row is synthetic and paints immediately, a full IPC round-trip
before any real entry. `settle(until, reason)` applies the same rule to a mid-test `resize` / `scroll`.

What it renders is what the app renders: nothing in the window math is stubbed, only the measurement feeding it. A 400
px surface at the 20 px test row height renders 20 rows plus buffer, and `layout.scroll(…, 200)` lands on the row
production lands on, gutter correction included. Pixel geometry is NOT faithful — `getBoundingClientRect` and
`scrollHeight` stay at zero — so drag auto-scroll, hit-testing, and anything reading a rect belong in Playwright.

The module stand-ins live one file over, in `test-file-list-mocks.ts`, and that separation is load-bearing: a `vi.mock`
factory that reaches back into a module the mounted component also imports deadlocks the run (the spec's top-level
import is mid-flight when the factory awaits it). Keep the mocks file free of component imports. Its other job is
completeness — one missing export or one absent numeric setting (which turns the fetch range into `NaN`) empties the
list silently, which is the same wrong-reason pass in a different costume.

## Wording a git portal row

A row inside the virtual `.git` portal has no byte count to show, so the backend ships a typed fact on
`FileEntry.gitMeta` (`GitEntryMeta`: a count, an ahead/behind pair, a tagged or pinned commit, a branch name) and
`wordGitMeta` in `full-list-utils.ts` turns it into the cell text plus the tooltip that doubles as the aria-label. Keys
live under `fileExplorer.git.size.*` (cell) and `fileExplorer.git.tooltip.*` (tooltip); the three rows whose tooltip
would only repeat the cell point at the cell's key.

Every count goes through the catalog's `plural`, which is the whole reason the fact travels typed: each language picks
its own forms. English switches noun at one, Hungarian never switches it, Chinese has a single form, and Portuguese
carries a `many` category English has no use for.

**Gotcha**: a commit id crosses IPC in FULL, and the cell shortens it to `SHORT_ID_LENGTH` (seven) characters. **Why**:
the tooltip names the whole id, so shipping the short form too would mean shipping both. Seven is a display choice,
which is why it lives here rather than in the backend.

❌ Never let the width measurer word a cell itself. It calls `wordGitMeta`, so a copy edit or a locale switch can't move
the rendered text and the measured text apart.

## Wording a restic snapshot row

A snapshot folder's name carries only its time and short id, so the backend ships the backup's host, tags, and paths as
facts on `FileEntry.resticMeta` (`ResticSnapshotMeta`), on the dated rows and `latest` alike.

- **The host shows in the Ext cell**, through `extCellText` (`full-list-utils.ts`), which the renderer and the measurer
  both call. **Decision/Why**: a folder's Ext cell is otherwise empty, and with several machines backing up to one repo
  the host is what tells two snapshots apart at a glance. The Size cell already holds the snapshot's real size, so this
  differs from git's choice of the Size cell. The cell is capped and middle-truncated like any extension.
- **`wordResticSnapshot` words all three** (`fileExplorer.restic.snapshot.*`), one line each, a line left out when the
  snapshot recorded nothing for it. Full hovers it on the Ext cell and on the name (name, blank line, facts, so a
  `showExtensionInName` user still reaches it); Brief, with no Ext cell, puts it above the folder's size tooltip.
- **The row's accessible name says the host** right after the name, as "(Backed up from) testnas" (WCAG 2.5.3: the Ext
  cell is visible text), and only while the Ext column shows.

## The trailing action row

A pane's kind may end its list in one action row, the `..` row's mirror image: the Servers list's "Add server…"
(`../pane/servers/list-kind-words.ts::trailingRowFor`). Both views take it as the generic `trailingRow` prop (label,
command id, MCP name; `trailing-row.ts`) and draw it as `TrailingActionRow.svelte`; ❌ no view knows which kind asked.

- **Decision**: it lives in the views, ❌ never as a listing entry. **Why**: an entry would be sorted, filtered, and
  type-to-jump-matched by the engine's one comparator and filter point, so pinning it last would need a special case
  there. Outside the engine, sort, the quick filter, and type-to-jump can't touch it by construction, and a filter that
  matches nothing still leaves it as the next step.
- **Its index is the entry rows' count** (`..` included): `parentOffset + rowCount`. Every consumer reads the counts
  from `trailing-row.ts` (`cursorRowCount`, `trailingRowIndex`, `trailingRowWithin`), ❌ never its own `+ 1`: the
  virtual scroller's total and Full's spacer, Brief's column count and the column that draws it, the key ranges (↓, End,
  PageDown, Brief's →), `aria-setsize` on every option, and the visible range reported for the MCP mirror. The prefetch
  window stays over the entries (Full's `entryWindowEnd`): it's nothing to fetch.
- **The cursor reaches it, and that's all a press does**: its mousedown is a plain `onSelect({ index })` (a ⇧- or
  ⌘-click selects nothing), and `row-activation.ts`'s activate calls `onActivateTrailingRow` for it, ❌ never
  `onNavigate`. It carries no `data-drop-target-path` and starts no drag. `renderedCursorRow` names it as the active
  descendant (key `''`: no entry's path is empty).
- **The pane's side** is `../pane/servers/trailing-row-pane.ts`: the cursor's row count, selection's end
  (`selection-state.svelte.ts`'s `getSelectableEnd`, so Space, Insert, ⇧-ranges, ⌘A, invert, and the Selection dialog
  never take it), Enter and MCP `open_under_cursor` running its command through the pane's `onCommand`, `move_cursor` by
  its MCP name, and the cursor across a re-sort (`clampCursorAcrossRebuild`: a cursor on it stays on it, a vanished row
  never lands on it). A `directory-diff` keeps a cursor on it by itself: every change is above it.
- **MCP**: `pane-mcp-sync.svelte.ts` lists it last at its screen index, only once the mirrored window holds every entry
  before it; `totalFiles` never counts it. Its `PaneFileEntry.action` (the command id) renders as
  `kind=action command=…`, and `PaneFileEntry::is_action` keeps every MCP file tool off it, by cursor and by name.
- **Brief's widths** come from the entries only, so in a column of its own it takes the provisional width, and in the
  last entries' column its words may clip to that column's width.
- Pinned by `trailing-row.views.test.ts`, `TrailingActionRow.a11y.test.ts`, `../pane/servers/trailing-row-pane.test.ts`,
  `../selection/selection-state.trailing-row.test.ts`, and `../pane/file-pane-trailing-row.svelte.test.ts` (a stub
  kind).
