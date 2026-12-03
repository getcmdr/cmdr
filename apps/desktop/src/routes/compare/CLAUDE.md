# Compare window

"Compare by content" (⇧F3) in its own `compare-*` window: an IntelliJ-style side-by-side text diff in one of two
layouts, or a byte compare for binaries. The diff is computed in Rust (`crates/cmdr-viewer/DETAILS.md` § "Compare by
content"); this route only draws what `compare_*` answers. The opener and the which-two-files rule are
`lib/file-compare/`.

## Module map

`+page.svelte` is the window shell. `CompareTextPane` owns the view state, navigation, and the shared data
(`compare-data.svelte.ts`), and mounts `CompareConnectedView` (two scrollers, ribbons) or `CompareAlignedView` (one
scroller, fillers). Pure math: `compare-sync.ts`, `compare-ribbons.ts`, `compare-aligned.ts`. Inventory: `DETAILS.md`.

## Must-knows

- **Every coordinate is a ROW on an axis** (`left`, `right`, or `aligned`), not a line: folds and long-line
  continuations are rows. Line numbers ride on the lines. ❌ Never infer one from a row index. (§ "Segments")
- **Segments tie the axes together**; every mapping goes through `compare-sync.ts` (`mapRow`). A side row sits at the
  top of its aligned segment (fillers after it). ❌ Don't map by row count. (§ "Segments")
- **A modified block can be several segments sharing one `change`** (pairs and gaps, for the aligned layout). Anything
  that means "the block" reads `data.segments.blocks`, ❌ never one segment per change. (§ "Segments")
- **Connected: the side the person scrolls leads**, the other follows (`followerTop`). `CompareScroller.setTop` reports
  `user: false`; ❌ never sync on a non-user scroll, or the sides chase each other. (§ "Scroll sync")
- **A short answer is normal** from `compare_get_lines` and `compare_get_segments`: walk on from what it reached, stop
  on an empty one.
- **Inline ranges are UTF-16 units** and go through the viewer's `segmentLine`, ❌ never sliced by hand.
- **Never color alone**: screen-reader words on every changed row, `−` / `+` / `~` under Differentiate without color.
  Ribbons and scrollbar ticks are `aria-hidden`. Tokens: `docs/design-system.md` § "Text diff colors".
- **An ignore option drops `expandedFolds`** (a fold's id is its first hidden left line, which a re-diff can move), and
  a fold click while one re-diffs is dropped. "Show all lines" keeps them. (§ "View changes")
- **A re-layout keeps the reading position by line number** (`compare-reading-line.ts`), ❌ never by row index.
- **Rust installs only the newest view change**: apply each `compareSetView` success unless a later one was; on failure
  restore `appliedView`. (§ "View changes")
- **Jumps run one at a time** (latest queued press wins), from the current change, or the top row once a hand scroll
  took it off screen (§ "Change navigation").
- **Inner boxes of a scroller clip with `overflow: clip`**, ❌ never `hidden` (a WKWebView wheel can latch onto one).
  The scroller moves itself for the wheel. (§ "Scrolling details")
- **Keys are registry commands** in the `Compare window` scope (`compare-keyboard.ts`), ❌ never raw key matching.
- **Each pane's top bar IS the title bar** (`data-tauri-drag-region`, `--titlebar-height`, a 72 px overlay gutter).
- **"Align changes" persists through the restricted-window allowlist** (`compare-layout-pref.ts`), ❌ never the store.
- **Close the session on teardown** (`compareClose` in `onDestroy`); the backend also closes it on `Destroyed` for
  `compare-*` labels (`app_lifecycle.rs`).
