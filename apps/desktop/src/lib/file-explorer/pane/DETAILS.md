# Pane subsystem details

Pull-tier docs for `apps/desktop/src/lib/file-explorer/pane/`: architecture, flows, and decision rationale. Must-know
invariants and gotchas live in `CLAUDE.md`.

Per-pane orchestrator: cursor, scroll, focus, dual-pane coordination, tab state, selection state, type-to-jump, dialog
lifecycle, drag handling, volume tinting, and navigation primitives.

`DualPaneExplorer.svelte` is the root: it owns both panes, the unified key/command dispatch, the dialog manager, and the
MCP-exposed surface. `FilePane.svelte` is one pane: it owns its listing, cursor, selection, view mode, type-to-jump
buffer, rename flow, and the alt-view rendering ({#if/elseif} between `RemoteConnectView`, `SearchResultsView`,
`ListingStalledView`, `ErrorPane`, `VolumeUnreachableBanner`, and the regular list).

## File map

Where a symbol lives and who calls it: `codegraph_search` / `codegraph_explore`. The folders, one feature each, named
after the UI or the backend they talk to:

- `pane/` itself: the two components, `PaneBoundary`, the explorer store, `PaneAccess` and the accessors,
  initialization, nav-state persistence, the pane command bodies, the announcers, and the FilePane-level suites
  (`file-pane-*.test.ts`).
- `listing/`: the listing loader, the diff sync, row state, liveness, the "what I'm showing is gone" recoveries, the row
  badges (mirrors `crates/cmdr-listing/`).
- `navigate/`: the `navigate()` transaction, its commit / refusal / return-point halves, history cursor sync, and the
  edge flows that follow a moved root, place, or server.
- `alt-views/`: the views that stand in for a listing (`ErrorPane`, `ListingStalledView`, `RemoteConnectView`,
  `VolumeUnreachableBanner`). `SearchResultsView` lives in `search-results/` with the snapshot pane's other parts.
  `ErrorPane` scrolls when it's taller than the pane, and takes the keys of `nav.up` / `down` / `pageUp` / `pageDown` /
  `home` / `end` for it (`handleErrorScreenKeyDown` in the key router), claimed like the list's.
- `connect/`: the dialers behind a remote wait (saved place, phone, SMB reconnect, share mount, live retry) and the one
  typed state `RemoteConnectView` renders.
- `chrome/`: the location bar (`LocationBar.svelte` + `breadcrumb-bar.ts`), pane chrome keys, the status footer's rules
  and its disk-usage edge, the function key bar, and `PaneNote.svelte`: the one quiet line above the list that says
  something true of what the pane shows. Inside an archive holding files no pane can show, that's how many
  (`listing/unlisted-files-text.ts`), in every folder of it. The count is Rust's `unlistedCount`
  (`crates/cmdr-listing/DETAILS.md` § "The hidden count"), and `listing-presentation.svelte.ts` keeps it through a load,
  or the line would blink and jump the rows. ❌ Never the names: they're untrusted.
- `dialogs/`: `DialogManager` and the dialog state machine (`dialog-state*.ts`), the unlock prompt.
- `file-operations/`: the copy / move / delete / paste / duplicate / trash entry points and the operation-start gate
  (mirrors `crates/cmdr-operations/`).
- `input/`: key dispatch and the per-pane key router, the pane's mouse handling.
- `layout/`: the divider, the pane split, first-run layout, swap.
- `mcp/`: the pane and tab mirrors behind `cmdr://state`.
- `opening/`: what opening a row does (activation, the archive Enter policy, default app, editor, Get Info), and the
  "Open with" menu (§ "The Open with menu").
- `search-results/`, `servers/` (the Servers list and a share list), `sorting/`, `type-to-jump/` (with the quick
  filter), `volume/` (capabilities, archive paths, disk space, tint).
- Pane-side controllers of a feature with its own sibling folder live in that folder, so its `CLAUDE.md` autoloads with
  them: the rename flow in `../rename/`, the drag-drop and promise-drop controllers in `../drag/`, the selection state
  and its readers in `../selection/`, `tab-operations` in `../tabs/`, the repo sync in the git folder, and the Quick
  Look follow in `../quick-look/`.

What the mechanisms DO is in § Conventions and § Gotchas below: the focus contract, type-to-jump, the snapshot pane,
volume capabilities, `PaneAccess` and the command-body factories, the explorer store, `FunctionKeyBar`, self-drag
identity, dialog lifecycle, live disk space, the `navigate()` transaction and `Location`, the listing loader's token
model, nav-state persistence, the five edge flows, and the `..` parent offset. Only the layout facts that none of those
carry live here:

- **`FilePane.svelte`'s `.content` div is the single wrapper every view kind mounts inside** (Full, Brief, Network,
  search results, error, and SMB panes) and owns the pane's one background layer (`--color-pane-bg`, the volume tint
  over `--color-pane-base-bg`) and its default text color (`--color-pane-fg`); both are theme hooks
  (`docs/design-system.md` § Pane surfaces). It does NOT own the side gutter: each list view owns that, because the
  column header has to keep spanning edge to edge while the rows inset. See `views/DETAILS.md`.
- **`listing-diff-sync.svelte.ts` runs the `directory-diff` handler at two rates.** Cursor/selection reconciliation
  fires IMMEDIATELY (it has to stay exact; it also follows `move`d rows by identity, see `../DETAILS.md` § Operation
  lifecycle), as does the event's snapshot `totalCount`, while the visible-listing refetch (soft-refresh tick, stats,
  brief column widths, and the MCP mirror push) is coalesced by a leading + trailing `createThrottle` at
  `INDEX_LISTING_UPDATE_MIN_INTERVAL_MS` (250 ms, ≤4/sec). Under heavy churn the backend `diff_emitter` only collapses
  to ~50 ms (~20/sec), and each unthrottled refetch re-renders the range into fresh WebKit compositor surfaces (1+ GB
  GPU under a storm), so the throttle is the demand-side cap. The index-SIZE path (`listing-index-sizes-changed` →
  `FilePane.applyIndexSizes`) is a separate source, paced by the backend (`src-tauri/src/listing_index_sizes/`: only
  rows whose shown values moved, at most one per listing per 2 s, none while the window is hidden), and applied with no
  IPC but the status-bar totals.
- **`git-browser-sync.svelte.ts::cleanup()` has to drop the SETTING listeners too**, not just the repo subscription, or
  they leak per pane.
- **Two independent MCP mirrors, so a change to one doesn't cover the other**: `pane-mcp-sync.svelte.ts` mirrors pane
  state for every kind whose caps say `syncsToMcp` (all of them today, the Servers list and a search snapshot included),
  while `tab-mcp-sync.svelte.ts` debounce-mirrors each pane's tab structure via `updatePaneTabs`. ❌ Don't drop the pane
  push from the diff throttle: a rename or size change keeps the row count and the visible range, so nothing else
  re-pushes, and `cmdr://state` kept the old names until the count moved (#1343). Pinned in
  `listing-row-safety.svelte.test.ts`.
- **Two drags, two controllers, and they never meet**: `drag-drop-controller.svelte.ts` is the native FILE drag (Tauri's
  drop events), while a TAB drag is `../tabs/tab-drag-controller.svelte.ts` on plain pointer events. `DualPaneExplorer`
  creates both, hands each `TabBar` its `forPane()` face, and mounts `ReorderDragOverlay` (`../reorder-drag/`, shared
  with Full view's column-header drag); a tab drop lands in `tab-operations.ts::handleTabDrop`. ❌ Don't grow tab logic
  into the file controller. Detail: `../tabs/DETAILS.md` § Moving a tab.
- **A drop from another app that hands over promises, not files (a browser image), is its own small controller**:
  `promise-drop-controller.ts` (listeners, toasts, actions) over the pure `promise-drop.ts` (accept verdict, drop/event
  pairing, the dialog's source line), created by `drag-drop-controller.svelte.ts`, which hands it empty-paths drops and
  gets the received files back through `handleFileDrop`'s `promised` arm. The dialog shows `sourceDisplay` instead of
  the drop folder, and a cancel releases the folder (`confirm-dialogs.svelte.ts::handleTransferCancel`). Detail:
  `../drag/DETAILS.md` § "Drops from other apps".
- **The pane mirror fetches its visible range in ONE `getFileRange`**, capped at `MAX_MIRRORED_ROWS`. A row at a time
  was ~100 IPC round trips per sync, and the app stopped answering IPC on a big directory
  (`docs/notes/listing-row-fetch-quadratic-2026-08-22.md`). ⚠️ The gate is `syncsToMcp`, a pane-KIND capability, so this
  runs for every local pane whether or not MCP is enabled or an agent is attached — nothing here may assume an idle
  path.
- **`debug-emitters.svelte.ts` is dev-only**: its `$effect`s no-op outside DEV and in tests.
- **`pane-background-dblclick.ts` is scoped to list views by construction.** `isFileListBackgroundClick` requires a
  `[role="listbox"]` ancestor and a non-`.file-entry` target, so error / network / search panes (no listbox) can never
  fire the double-click-to-parent gesture.

### The FilePane controller modules

`FilePane.svelte` keeps only what needs the component: the lifecycle `$state` slots many concerns read (`listingId` /
`loading` / `totalCount` / `error` / `cursorIndex` / …), the `FilePaneAPI` exports (Svelte instance exports can't live
anywhere else), the DOM/component refs, the factory wiring, and the template. Everything else is a sibling with its own
suite:

- `row-overlays.svelte.ts`: the cloud-sync, image-index file, and folder-coverage badge feeds (maps, fetchers, live
  setting gates, idle poll, enrich-driven refresh). A cloud drive's pane asks `root`'s image index, which holds its
  photos: under the drive's own ID, none of them would wear a badge.
  - **The 3 s sync poll skips a folder holding no cloud files.** `unknown` is what a plain local file reports and it
    cannot become a live cloud status without the file moving, which re-lists and re-fetches anyway. Without the skip
    every pane re-asked the provider about every visible row every three seconds forever: measured at two batches of 267
    and 377 paths every 3 s on an idle prod session, each path costing two `stat`s plus a synchronous XPC round trip
    into `fileproviderd`. One cloud file keeps the whole folder polled, since its neighbours ride the same batch.
  - **Both image-index fetches are COALESCED (`createCoalesced`), one in flight per pane, newest request wins.** They're
    driven by things that arrive in storms: every visible-range render, every listing swap, every enrichment tick. The
    400 ms enrich debounce bounds how often work STARTS and nothing else, so once a call outlasted that window the calls
    simply stacked — a burst of watcher-driven refreshes during a large transfer reached hundreds of concurrent backend
    queries, took the whole blocking pool, and froze the panes and the volume picker until restart. `cleanup()` cancels,
    or a queued fetch fires for a destroyed pane. The sync fetch stays UNcoalesced on purpose: the backend already
    batches it and joins concurrent requests for overlapping paths, where it has more information than a pane does.
- `selection-info-feed.svelte.ts`: the entry under the cursor and the listing stats, with their debounce/throttle and
  the search-results snapshot mirror. `parent-entry.ts` builds the synthetic `..` row it and `entries-snapshot.ts`
  share. `snapshot-stats.ts` is the fold it uses in place of the stats IPC on a snapshot pane (§ Conventions).
- `sort-fallback.ts`: the date-sort fallback's toast (raised only when a user-picked NEW column lands in Modified) and
  `sortFallbackNote`, the one null-safe header note Full and Brief share. `sort-menu-sync.svelte.ts`: the ONE deduped
  `$effect` pushing the focused pane's requested sort to View > Sort by's checkmarks, and whether its folder has a sort
  of its own (which `folder-sort-label.svelte.ts` keeps for the palette's row). Both read the pane's `effectiveSortBy`,
  the column its rows really follow: `../DETAILS.md` § Sorting, "Requested vs effective column".
- `folder-sort-pins.svelte.ts`: the folders with a sort of their own, and which sort a folder shows: `../DETAILS.md` §
  "A folder's own sort".
- `pane-footer.ts`: which parts of the status footer a view kind renders. Two answers, because they differ on two panes:
  a search-results pane and a server's share list count their rows like any folder but report no free space.
- `restored-landing.svelte.ts`: a tab's one-shot landing, the row its next listing of one folder selects by path: a
  restored share-list tab's server row (§ "A server's share list (kind-from-path)"), and the row `..` out of a server's
  top folder came from on another volume (§ "`..` out of a server's top folder"). `servers-list-pane.svelte.ts`: the
  Servers list's discovery hold and a just-added server's selection.
- `pane-key-router.ts` / `pane-pointer.ts`: keyboard routing and mouse handling for a focused pane.
- `entry-activation.ts`: what opening an entry does (redirect, archive Enter policy, browse, viewer, a later RAR part's
  first part, OS default app). `opening-toast.ts`: the two-second "{file} is opening in {app}…" toast beside every
  OS-default-app launch. The app name is a LaunchServices lookup by EXTENSION (`default_app_name`), never by the file's
  URL, so a slow share can't delay it; the price is that a per-file Get Info "Open with" override isn't seen.
  `default-app-open.ts`: the default-app open itself, and `view-in-app.ts`: View in app (§ "Opening a file in its
  default app"). `selection-open.ts`: Enter with several files selected (§ "Enter on a selection");
  `selected-entries.ts` reads the rows, `closed-files.ts` words what stayed closed, and `open-many-prompt.svelte.ts`
  holds the question before a big one. `viewer-selection.ts`: what F3 opens and the selected files it steps through, and
  `viewer-step-follower.ts`: the cursor going along (`src-tauri/src/file_viewer/DETAILS.md` § "Stepping through a
  folder").
- `breadcrumb-bar.ts`: the displayed path plus the segment-click, context-menu, and volume-switch handlers. A Windows
  drive or share reads like Explorer's address bar, its whole path from the root (`C:\Windows`, the root alone as
  `C:\`), with the root as the first, clickable segment; every other volume reads relative to its mount point.
- `deleted-dir-poll.ts` / `mtp-disconnect-watch.svelte.ts`: the two "what I'm showing is gone" recoveries.
- `snapshot-selection-sync.svelte.ts`: a search-results pane's cursor and selection remapped by PATH whenever its
  entries array is replaced. It exists because the selection is a set of INDICES and a snapshot pane has no listing to
  diff, so `listing-diff-sync` never runs for it: delete rows 2 and 3 of five and the selection still reads `{2, 3}`,
  now naming the fifth row and nothing, and the next F8 takes a file nobody picked. The rules match the diff path's — a
  surviving row keeps its selection at its new index, a vanished one leaves it, the cursor follows its own row or slides
  to whatever took its place. ❌ Not a widened `sourcePaneStillShowsBirthFolder` (below): that gate only sees deletes
  this pane started, and the array also shrinks when another window deletes the same file, when a move purges its
  sources, and when a result is trashed from a normal pane. It needs `FilePane`'s `searchSnapshot` to read the store's
  mutation tick, which also keeps `effectiveTotalCount` (Cmd+A, cursor clamping) honest after a purge.
- `history-cursor-sync.svelte.ts`: the pane's half of per-history-entry cursor memory, reporting each cursor move with
  the listing it happened in and parking a Back / Forward destination's cursor until its rows land. Created AFTER
  `snapshot-selection-sync`, so a snapshot restore runs after that remap in the same flush. The model and the leak it
  guards against: `../navigation/DETAILS.md` § "Cursor memory per entry".
- `path-sync.ts` / `hidden-files-resync.ts`: the prop-driven reload truth table, and the cursor follow after the
  hidden-files toggle. ❗ A pane view with no listing (search results, a phone being opened) still COMMITS the new path
  (`sync-path`): skipping the commit left a pane that came from a share on that share's path, and its header read
  "Servers ▸ /Volumes/public". ❗ A switcher pick commits its path itself (`breadcrumb-bar.ts::handleVolumeChange`), so
  the effect sees no change and that handler's load is the only one: it skips only a device-only phone. The Servers list
  is a listing and loads there; skipping it left a share's rows under the Servers columns (QA 2026-11-26). The resync
  first tells the backend the setting (`setListingIncludeHidden`), which picks the row space of the pane's
  `directory-diff`s and which changes reach it at all (`crates/cmdr-listing/DETAILS.md` § "Diffs speak the pane's
  rows"). It runs whenever a listing lands, not only on a toggle, and spans three IPC round trips, so it can be
  OVERTAKEN: by a navigation (which ends the old listing in the same tick it clears the pane's id) or by a newer resync.
  An overtaken run stops at its next await and writes nothing, and a read that rejects once overtaken is the expected
  gone-listing refusal (`ListingLookupError::Gone`), swallowed. ❗ Overtaken is read off the pane's current listing id
  plus a per-pane run counter (`createHiddenFilesResync`), ❌ never off the rejection's message; a failure on the
  listing the pane still shows keeps rejecting.
- `entries-snapshot.ts`: the Selection dialog's entry list and the operation's selected-names snapshot. Both adapt a
  search snapshot's rows; the Selection list keeps the search engine's BASENAME in `name` (a mask like `*.txt` has to
  mean the filename), unlike `SearchResultsView`'s own adapter, which synthesizes the `~`-shortened full path for the
  Name column. `SearchResultEntry.parentPath` is home-relative too, so it is display text and never a path to join onto.
- `selected-paths-read.ts`: the selection as paths for copy-path / copy-filename (§ Copy-path below).
- `selection-attachments-read.ts`: Ask Cmdr's "Ask about selection", the WHOLE selection (or cursor row) as attachment
  refs from the backend listing, capped with a typed `leftOut` count (`../../ask-cmdr/DETAILS.md` § Attachments by
  reference).
- `pressed-rows.ts`: `readPressedRows`, the one revision-checked read of a press's rows, waiting out a busy folder (§
  Compare directories).
- `settled-rows.ts`: the other direction, a NAME turned into a row number and written to the pane only while it still
  names that file (§ Compare directories).
- `snapshot-source-volume.ts`: which real volume a search-results pane's rows live on, for the delete and transfer
  openers. ❌ Never assume `root` there — any volume with a persisted index is searchable, SMB and MTP included.
- `trash-availability.ts`: `paneOffersTrash`, the one answer to "can this pane trash rather than delete" (the volume's
  `supportsTrash`, plus the archive boundary), shared by the delete opener and the rename conflict dialog. A volume
  missing from the list answers YES on purpose: a refused trash is honest and reversible, a permanent delete isn't. A
  caller with its own reason to force permanence (an online-only cloud file) folds it in on top.
- `items-can-leave.ts`: `paneLetsItemsGo`, whether a pane's items can be removed at all (a tar, a snapshot, and a
  read-only mount keep theirs).
- `cloud-trash-routing.ts`: `cloudOnlineOnlyRouting`, the one question "would a trash here download online-only cloud
  files first", shared by the delete opener and the compress move-out below.
- `compress-move-sources.ts`: "Move into the archive"'s follow-up, which hands a completed compress's originals to the
  ordinary delete flow, or keeps them and says why (`../../file-operations/transfer/DETAILS.md` § "Move into the
  archive").
- `share-list-pane.svelte.ts`: a pane's side of a server's share list (Enter mounts, a door's arrival lands, a sign-in
  refusal asks once, the error screen's friendly label), with `share-list-arrival.svelte.ts` (what a door queued, per
  pane), `list-kind-words.ts` (the list's words and the F-key bar's on the kind), and `NetworkOffNote.svelte` (the
  Servers list's "networking is off" line, `../network/DETAILS.md`). § "A server's share list (kind-from-path)". Its
  open seam runs `network-row-open.ts` first: a row on the `network` volume that leads off it (a Servers row's place, an
  S3 account's root, a saved share's place) goes there before any generic open. `mcp-row-name.ts`: a row's facts as
  `cmdr://state` name tokens. `trailing-row-pane.ts`: the pane's every answer about a kind's trailing action row (cursor
  rows, selection's end, Enter, `open_under_cursor`, `move_cursor` by name, the cursor across a rebuild, its MCP line),
  `../views/DETAILS.md` § "The trailing action row". The Servers list's seams together: `../network/DETAILS.md` § "The
  Servers list as a listing".
- `share-mount.svelte.ts`: mounting a share from a server's share list (the wait, Cancel, the sign-in a refused mount
  asks for, the refusal, and its `mountErrorInfo` for the MCP mirror), rendered by FilePane through `RemoteConnectView`
  (§ "The connect views").
- `top-folder-parent-pane.svelte.ts`: `..` out of every server's top folder, the pane's ONE seam (whether the row shows,
  where Go to parent and the row's Enter lead). § "`..` out of a server's top folder".
- `context-menu-anchor.ts`: where a keyboard-opened context menu pops (cursor row, else the scroll surface), as a pure
  rect → point function plus a DOM reader over it. § Keyboard context menu.
- `rename-move-dialog.ts`: a rename chain's one Move dialog for a rename that copies on S3, held until the editor closes
  (`../rename/DETAILS.md`, "In a chain, the Move dialog waits").
- `rename-neighbour.ts`: the row beside the rename editor for a chained arrow step, anchored on the editor's own file
  (`../rename/DETAILS.md` § Chaining).
- `rename-flow.svelte.ts`: the whole inline-rename flow (activation, save, the arrow-key chain). Its two siblings take
  what came out whole: `rename-dialog-answers.svelte.ts` (the extension and conflict dialogs' state and answers) and
  `rename-tool-commit.ts` (the MCP `dialog_confirm`). All three live in `../rename/`, documented in
  `../rename/DETAILS.md`.
- `rename-in-place.ts`: a single-item Move confirmed inside its own folder goes to the SOURCE pane's
  `startRename({ commitTarget })` instead of a transfer. Why: `../../file-operations/transfer/DETAILS.md` § "Single-item
  destinations".

**Where a factory is CREATED matters when it owns `$effect`s.** Svelte runs effects in creation order, so a factory
whose effects interact with the component's own (`selection-info-feed`, which feeds the MCP push and the menu-context
effect) is created at the spot its effects used to occupy, not with the other factories at the top. Ones whose effects
touch only their own state (`row-overlays`) sit wherever reads them best.

**Deps are deferred closures**, so a factory can be created before the state it reads is declared. That's what lets the
listing loader (created near the top) reach `caps`, `hasParent`, and the feeds declared hundreds of lines below.

### Easy-navigation gestures (GitHub #33)

Two mouse conveniences, both routed through the normal pane navigation (so Back/Forward history and the error pipeline
come for free):

- **Clickable breadcrumb segments.** Each path piece in the breadcrumb is a button that navigates to that ancestor. The
  breadcrumb shows a DISPLAY path (volume prefix stripped, home collapsed to `~`); reconstructing the real target is the
  pure `navigation/breadcrumb-navigation.ts` (`enrichBreadcrumbSegments`), unit-tested. The current folder (last
  segment), the empty root marker, and search-results panes (whose "path" is a query label) are non-clickable. The path
  fits the bar by middle-truncating its widest segments (`navigation/DETAILS.md`, the `breadcrumb-fit.ts` bullet).
  Segments draw their focus ring INSIDE (`outline-offset: -2px`): `.path` clips at their hit area's edges. A clickable
  segment is at least 26px wide (`SEGMENT_MIN_HIT_WIDTH_PX`, WCAG 2.5.8), so one-letter folders take a little more room
  than their text; names past about three letters don't move. The FIRST segment is flush left, so it can't center its
  text in that floor: a short one (`C:`, `~`) sat indented with a gap before its separator (seen on Windows). Its floor
  is an overlay instead (`.path-segment:first-child::after`, zero layout room, `segmentLayoutFloor(0)` is 0) that
  reaches rightward over the separator; every segment is `position: relative`, so the next one paints over the overlay
  and keeps its own clicks.
- **Double-click the empty pane background → parent folder** (Directory Opus-style), gated by
  `behavior.doubleClickPaneNavigatesToParent` (default on). The `ondblclick` lives on the `.file-pane` root (which
  already carries `role="region"`, so no new a11y exposure); `isFileListBackgroundClick` filters to genuine list
  background. A touch or pen goes up on a double tap instead, counted from the root's `onclick` by the shared
  `createDoublePress` core (`views/DETAILS.md` § opening a row), keyed by `listingId`. The first time it fires it raises
  a one-time INFO toast (`DoubleClickPaneHintToastContent`) and flips `behavior.doubleClickOnPaneNotificationSeen` (a
  row in Advanced's "Hints and warnings" card) so the hint shows once. "Never do this again" turns the gesture off from
  the toast.
- **Right-click the function key bar → "Hide function key bar".** The bar builds its own one-item native menu
  (`show_function_key_bar_context_menu`), and the click comes back as the payload-less `FunctionKeyBarHideRequested`
  event, wired in `routes/(main)/listener-setup.ts` to `function-key-bar-hide.ts`: it turns off
  `appearance.showFunctionKeyBar` and raises an INFO toast whose inline link deep-links to that row
  (`['Appearance', 'Listing']` + `settingAnchorId`). Two details that look like tidy-ups and aren't: the toast runs 8 s
  rather than the 4 s default because it carries a link to read and click, and `button:disabled` in
  `FunctionKeyBar.svelte` sets `pointer-events: none` because the buttons tile the whole bar and WebKit dispatches no
  mouse events on a disabled control, so without it the menu would open on some pixels of the bar and not others. The
  bar's own handler deliberately doesn't `preventDefault()`; the document-level suppressor in `+page.svelte` already did
  (`routes/(main)/DETAILS.md` § Right-click ownership).

### The error screen's ways out (`ErrorPane.svelte`)

Every listing failure renders through the one `ErrorPane`, so its action row is where "the user is stuck" gets solved
for all ~60 error reasons at once. Only two reason-groups carry a CTA of their own (`Try again` for `retryHint`,
`Open System Settings` for `actionKind === 'open_privacy_settings'` on macOS); the rest have none, which is why the row
always renders at least one way out. All five buttons share ONE `.cta` row, above the Technical details disclosure. The
last is "Send error report…" (`ReportOffer`): it reports `FriendlyError.listingReason`, the typed reason
`renderListingError` keeps from the wire, so the note never has to be parsed out of the title. A refusal from the far
side (a phone, a server, a share, a storage account) offers no report (`offersErrorReport` in `listing-error.ts`):
nothing in Cmdr broke, and the report would say only what the screen does.

- **`Try again` keys on `retryHint` ALONE.** That flag is the backend's "retrying might help" signal and is set across
  categories on purpose: `friendly_error/errno.rs`'s `serious` helper carries it (`diskReadProblem`,
  `unexpectedSystemResponse`, `deviceProblem`), as do `couldntReadUnknown` and `io_serious`, and the NeedsAction
  `emptyRootICloud` sets it alongside `OpenPrivacySettings` so the user can re-list after granting access. ❌ Don't
  re-add a `category === 'transient'` condition: it silently swallowed those six buttons, including the one
  `empty_root.rs`'s own doc comment promises.

- **`Go to home folder` always renders.** It calls the same `onOpenHome` prop the unreachable banner uses, so both land
  through `edgeFlow.handleOpenHome` (default volume + `~`, clearing `tab.unreachable`).
- **`Go back` renders only when `canGoBack`.** `DualPaneExplorer` derives it from the active tab's history
  (`canGoBack(getActiveTab(tabMgr).history)`). The gate is load-bearing, not cosmetic: history is per-tab and is NOT
  persisted across sessions, and `createHistory` seeds a single entry, so on a first-paint error (restored path fails to
  list, or a freshly opened tab) `nav.back` is a silent no-op (`navigate.ts` returns `SETTLED_NOOP` — no toast, no
  feedback). A button that visibly does nothing is worse than no button.
- **Both labels carry a live `ShortcutChip` in `commandId` mode**, so a rebind of `nav.back` / `nav.goHome` shows up
  immediately. `clickable={false}` because the chip sits inside a `<Button>` (a nested click target would
  double-activate).

**⌘D opens Technical details, and deliberately outranks any user binding on ⌘D.** `ErrorPane` registers a CAPTURE-phase
`document` keydown listener while mounted, which runs ahead of both the explorer container's `onkeydown` and the
document-level command dispatcher. `errorPane.toggleTechnicalDetails` is therefore a `fixedKey` command (registry +
`FIXED_KEY_COMMAND_IDS` + `DispatchExemptId`): rebinding it would be a no-op illusion, and releasing the key would
falsify the "Technical details ⌘D" hint the screen itself advertises. The listener is gated on `isFocused` so two
simultaneous error panes don't both toggle. Its `Main window/Error screen` scope is a SIBLING of `Main window/File list`
(an error screen renders instead of the file list), so the shadowing isn't reported as a conflict in Settings.

### Tests

Colocated with the code they pin (a directory listing shows them; every alt-view component carries an `*.a11y.test.ts`
axe sweep). Four splits the layout doesn't explain for itself:

- **The `navigate()` headless seam suite is split by WHAT it's pinning**, sharing the fake per-pane harness from
  `navigate.test-fixtures.ts`: `navigate.commit.test.ts` (WHEN a commit lands — the P4 optimistic-vs-not ordering, the
  background-correction token/generation bookkeeping, `commitPathFromListing`'s stale-listing drop policy, and the
  same-token self-re-entry rule), `navigate.arms.test.ts` (WHICH arm handles an intent — the pinned-tab fork,
  `{ snapshot }`, the `'fallback'` edge-flow source, `{ history }`, `{ location }`, and `{ volumeId, path }`
  volume-(re)select), `navigate.return.test.ts` (the return point and the `{ returnTo }` arm, § "Escape during a load"),
  and `navigate.refusals.test.ts` (every refusal kind's `message`, byte-for-byte, L12).
- **The listing loader suite is split by what it covers**, sharing `makeHarness` and `deferred` from
  `listing-loader.test-fixtures.ts`: `listing-loader.test.ts` (the generation / drop-foreign token model and the
  unguarded async-tail lock), `listing-loader.outcomes.test.ts` (a listing error, an MTP failure, a cancel, and the
  pending-load promise), `listing-loader.navigation.test.ts` (the walk-up fallback, a cancelled load, the parent step),
  and `listing-loader.teardown.test.ts` (swap adoption, cleanup, abandoned listings). The `vi.mock` blocks stay
  DUPLICATED per file: vitest hoists them per module, so they can't move into the shared fixtures.
- **`volume-tint.svelte.fallback.test.ts` sits beside `volume-tint.svelte.test.ts`** because the two force opposite
  `hasColorMix` branches: the main file pins it `true` to assert the `color-mix(...)` string, the fallback file forces
  the JS sRGB-mix branch and asserts hex (stubbing `getComputedStyle`, since jsdom doesn't resolve CSS custom
  properties).
- **`integration-test-utils.ts`, `navigate.test-fixtures.ts`, and `listing-loader.test-fixtures.ts` are scaffolding, not
  suites** — they carry no tests of their own.

## Conventions

**Focus contract.** Exactly one pane is focused (`focusedPane: 'left' | 'right'`). The flag lives in the explorer store
(`explorer-state.svelte.ts`), with `setFocusedPane` its single mutator; `DualPaneExplorer` reads it via a `$derived` and
calls the mutator on pane switch. Key dispatch in `DualPaneExplorer` resolves which pane handles a keystroke via this
state, then delegates to `FilePane.handleKeyDown`. Pane-switch (Tab) clears type-to-jump and rename mode on both panes
(see "Reset triggers" in parent § "Type-to-jump").

**Focus model.** DOM focus sits on the focused pane's file list (the `role="listbox"` element), whose
`aria-activedescendant` names the cursor row, so VoiceOver follows the cursor and `Tab` moves it between the panes'
lists. `active-pane-focus.ts::focusActivePane` is the one seam (`PaneAccess.focusActivePane`, the dialog `onRefocus`,
`switchPane`, `handleFocus`, `refocus()`): the pane's list via `FilePaneAPI.focusList()` (Brief, Full, or search
results; `preventScroll` always), else the `role="group"` container when the pane shows no list. Keys don't care which
of the two holds focus: they bubble to the container's handlers and route by the store's focused pane. The guard
(`key-dispatch.ts`) sends container focus and stray focus (the other pane's list, Full view's scroller) to the same
seam. A mouse pane switch happens on the PRESS for rows and empty list space (the row's `mousedown`, the pane's
`handlePaneMouseDown` in `pane-pointer.ts`), before the browser's focus default runs, so the guard lands that focus on
the new pane's list; elsewhere in the pane (chrome) it's the click (`handlePaneClick`). Gotcha/Why: with the switch on
the click alone, a real click on the unfocused pane's empty list space bounced focus through the old pane and never
switched (VoiceOver run, 2026-10-15). The id lands a frame after focus and again after the cursor row's node is replaced
(`../views/list-focus.svelte.ts`). Focus that falls to `<body>` (its element unmounted) comes home when the focused
pane's list mounts, unmounts, or lands a new folder's cursor row (same file; a Brief/Full toggle, a tab close, Backspace
on a focused path segment). Any OTHER focused element that unmounts (the corner hourglass) is
`#lib/stranded-focus.ts`'s: `lib/ui/DETAILS.md` § Focus restore. ❌ Never focus a row: rows unmount under virtualization
and focus drops to `<body>`. Gotcha/Why: an `$effect` that calls `focusActivePane` must call it `untrack`ed. A
`.focus()` runs every focus handler synchronously inside the effect, so each `$state` they read (the menu bar's `active`
in its `focusin`) becomes the effect's dependency. The startup "focus after initialization" effect tracked that way, so
the bar taking the keyboard re-ran it and pulled focus out of the text field the bar was opened from: the inline rename
ended and Edit > Cut cut the file, or File > Delete trashed it (#1464, reproduced on the Linux E2E lane at about 9 in
100 runs, pinned by `DualPaneExplorer.test.ts` § "focus it does not own"). The Ask Cmdr composer's focus effect had the
same shape (`AskCmdrComposer.menu-bar-focus.test.ts`). `cmdr/no-tracked-focus-in-effect`
(`apps/desktop/eslint-plugins/`) flags the class: in a `$effect` body that runs synchronously, any `.focus(` /
`.select(` and any call whose name has `focus` or `select` as a camelCase word (`focusActivePane`, `refocus`,
`selectAll`), unless it's inside `untrack`, deferred (`tick().then`, `setTimeout`, `queueMicrotask`,
`requestAnimationFrame`), a handler, a stored callback (`set…`, `on…`, `register…`), or the cleanup. Readers (`is…`,
`get…`) and `register…` names aren't moves. A name heuristic, since the original bug went through `focusActivePane`; opt
out per line with `// eslint-disable-next-line cmdr/no-tracked-focus-in-effect -- <reason>`.

**Focus nobody at the keyboard asked for** goes through `followFocusedPane` (`active-pane-focus.ts`): a tool's
`switchPane`, `swapPanes`, and `moveCursor`, and the cancel flow's landing. It moves focus only while it's the
explorer's to move, on its lists or adrift (`focus-restore.ts::focusMayFollowThePanes`), and leaves the rail, a dialog,
or a text field alone. The store's focused pane still moves. Why: `switch_pane` used to call `focusActivePane`, so
someone mid-sentence in the rail typed into a pane, where Enter opens a file with no Ask and F8 trashes one, both as
`user`. The other App state tools never touch DOM focus (`setFocusedPane` is store-only), and a list's remount only
comes home from adrift. A person's own command runs the same handler and takes focus through `focusActivePane`:
`PaneMoveBy` says which, and the tool's road names itself (`mcp-switch-pane`, `mcp-swap-panes`, `cursor.moveTo`), so an
absent payload is a person. A click, or `returnFocusToPane`, moves focus the same way.

Decision/Why, the focus model: the active descendant sits on the element that really has focus, and that element is the
composite itself, the same shape as the house menu, the command palette, and the onboarding pickers, which VoiceOver
already read in this WKWebView. Rejected: `aria-activedescendant` on the container (whether WebKit honors it on a
wrapper and announces an option inside an unfocused listbox was unverified, and the row would lose its list's context);
roving `tabindex` or real focus on rows (rows unmount under virtualization, every cursor step becomes a focus/blur storm
through the guard, the watchdog, and the rename editor, and `focus()` scroll-into-view fights the virtual scroller). The
container is `role="group"`, ❌ not `role="application"`: an application wrapper around standard listboxes is the
classic anti-pattern, and with it VoiceOver said "File explorer web application… You are currently on a web application"
at launch (0.52.0); neither 2026-10-15 listening run heard it after the change.

**Pane chrome.** Each pane's tab bar (`TabBar`), location bar (`FilePane`'s `.header`, a `role="toolbar"`: volume
button, eject, path segments, drive status button, repo chip), sort header (both views' `.header-row`, a toolbar too),
and the error screen's action row (`ErrorPane`'s `.cta`, in place of a list) carry `data-pane-chrome`, inside the pane's
`data-pane-chrome-scope` wrapper. `pane-chrome.ts` owns it. The guard leaves focus there, so VoiceOver's "keyboard focus
follows the VoiceOver cursor" can rest on a control. While focus is in chrome, `key-dispatch` forwards nothing to the
pane and runs no type-to-jump: ←/→ walk the group's controls, Home/End jump to its ends, ↑/↓ hop to the same pane's next
group, Escape returns to the list (`focusActivePane`), and the global resolver leaves Enter, Space, the arrows, and
Home/End to the control (`paneChromeOwnsKey`). `Tab` stays `pane.switch`, and modifier shortcuts still run. The keyboard
way in is `pane.focusControls` (default ⌃F5), landing on the volume button. Activating a segment, a tab, or the volume
button clicks it, and the click bubbles to the pane's (or the tab bar's) `onclick` (`handlePaneClick` / `onPaneFocus` →
`focusActivePane`), so focus lands back in the list; a menu opened from a focused control takes focus and gives it back
to that control on close (`#lib/ui/focus-restore.ts`, `home-control`), or home when the control is gone. A sort button
handles Enter/Space itself without a click, so focus stays on it for the next press (ascending, then descending).
Decision: arrow-key focus, ❌ no roving `tabindex`. `Tab` never walks the page here, so `tabindex` would only matter to
WebKit, which makes a button with an explicit `tabindex` mouse-focusable on macOS
(`HTMLFormControlElement::isMouseFocusable`, WebKit main, source-read 2026-10-15): a click would leave focus on chrome,
and the next arrow would walk the toolbar instead of moving the cursor. The repo chip opts in with `tabindex="-1"` (a
status pill, `role="img"`), so a click focuses it for a moment, until the click reaches the pane.

**Pane announcer.** VoiceOver never speaks a listbox's own name, neither at launch nor on `Tab` (macOS 27.0, VoiceOver
10, 2026-10-15 spike, even with distinct names and the active descendant held back up to 1.2 s). So each `FilePane`
mounts ONE polite live region (`#lib/ui/LiveAnnouncer.svelte`, tagged `data-pane-announcer`), and
`pane-location-announcer.svelte.ts` says "{Left|Right} pane, {folder}" through it when the pane takes focus and when the
focused pane settles on another folder (the volume's name at its root, "Search results" for a snapshot pane); never on a
listing batch in the same folder, never for the unfocused pane. The same string is the lists' `aria-label`, for
VO-cursor browsing. Row first: the message waits for the list's `onCursorRowLanded` (the deferred active descendant
landing), with a 400 ms fallback when no row lands. An arrival in an empty folder says "Left pane, Downloads, empty
folder", and one that only looks empty says the hidden-items text the screen shows ("Left pane, Downloads. There are 3
hidden items…"); the line above the list, which no focused element says, comes after that: `paneArrivalMessage`, the
announcer's `message`, read when it goes out. The status announcer, which speaks when an empty pane's hidden count
changes, re-baselines on the arrival, so it's heard once (`pane-arrival.svelte.test.ts`). Every other pane message goes
through the same region, ❌ never a second one: a region inserted together with its message announces nothing. In the AX
trace the row posts 5–15 ms before the announcer every time (VoiceOver 10, macOS 27.0, 2026-10-15); whether VoiceOver
cuts the row off is a question for the ear (`docs/notes/accessibility-audit-2026-10.md` § VoiceOver checks, V2), not a
timing knob.

**Pane status announcer.** `pane-status-announcer.svelte.ts` speaks about changes IN PLACE, for the focused pane only:
"3 selected" / "Nothing selected", the quick filter's "3 names contain “re”" / "No names contain “zz”" and, when it
clears, "Filter cleared, 8 names" (the cursor row alone can't say it: it often keeps its name and only its position
moves, and VoiceOver drops the repeat), the empty state's words when the last entry goes or an empty pane's hidden count
moves ("Empty folder", or "There are 2 hidden items in this folder." plus how to see them, from
`../views/empty-folder-text.ts`), and "Loading…" when a load outlasts 1 s. It re-baselines silently on focus, folder
change, and load end, so arriving never repeats what the location message said. Chatty-safe: one message, 750 ms after
the changes pause, so a held ↓ while marking or a filter typed letter by letter says only its end state; when several
things moved at once the cause wins (the filter's count or clearing over the selection it dropped or brought back). With
a tag filtering, the count reads "3 items match “tag:red report”", and where a tag filters nothing, the badge's hint is
said instead. `TypeToJumpIndicator` is visual only: it mounts with its text, so as a live region its first message would
drop. A jump speaks through the cursor row it lands on.

**Type-to-jump factory.** One `createTypeToJumpState` instance per pane, inside `FilePane`. Reset triggers (ESC, arrows,
Page/Home/End, Enter, Tab, Backspace with no jump on, rename entry, context menu, drag start, pane switch, tab switch,
dir change, re-sort, listing replace) all call the factory's `clearJumpState()`. Backspace mid-jump edits instead
(`backspace`, shared with the ⌃S Jump session): it drops the last character, re-jumps, and restarts the reset timer, and
emptying the buffer ends the jump. The generation counter discards stale async match responses. Backend match runs in
`crates/cmdr-listing/src/fuzzy_jump.rs`. The Servers list and a share list are listings, so they jump the same way.

**A held Backspace belongs to the pattern it started on** (#1642). Once a Backspace keydown edits a pattern (filter,
jump, or either ⌃S kind), the pane's claim (`isBackspaceHoldClaimed`) makes `routeTypingKey` swallow that hold's
auto-repeats after the pattern empties, so going up takes a fresh press. The claim ends on the Backspace keyup
(`releaseTypingKey`, from `key-dispatch.ts`) and on any non-repeat keydown, which covers a keyup lost to a focus change.
**Why**: nothing told a repeat from a fresh press, so holding Backspace to clear a pattern climbed the folder tree. A
hold that starts with no pattern still repeats into `nav.parent`: climbing on purpose keeps working. The Quick Look
panel forwards no keyups, so `QuickLookKeyEvent` carries `repeat` (`NSEvent.isARepeat`) and the next fresh press ends
the claim.

**Quick filter (Filter typing mode, the default).** `fileExplorer.typeToJump.mode` picks what typing does: `filter`
(Total Commander's quick filter) or `jump`, and the network views always jump (`typingFilters`). `routeTypingKey`
(`type-to-jump-keys.ts`) is the one intercept for both, and in Filter mode `routeFilterKey` sends letters and digits to
`quick-filter-controller.svelte.ts`; Backspace edits and Esc clears while a pattern is on; arrows and Enter fall
through, so you navigate the filtered list. The filtering is the backend's (`crates/cmdr-listing/ DETAILS.md` § Quick
filter), and everything the pane reads (count, rows, selection, diffs) is the filtered row space.

- **Other printable keys follow the typing burst** (`quick-filter-typing.ts`). While a pattern is on, Space, `-`, `*`,
  and the rest type into it during the burst (each pattern edit renews it, up to
  `fileExplorer.quickFilter.typingWindow`, 1500 ms) or when no command is bound to them, read live so a rebind counts.
  After a pause a bound one runs its command, so Space selects what the filter left. A cursor move ends the burst at
  once: a navigation key with any modifiers, or a row click (`pane-pointer.ts`'s `setCursorIndex`). **Why**: Space has
  to select once the person is done typing, and a wildcard typed after a short pause should still reach the pattern,
  hence a window longer than the jump delay. Mirrors Jump mode's reset timeout, so one rule covers both.
- **The first key that runs its command instead raises a once-ever toast** (`quick-filter-typing-hint.ts`): what
  happened and how to type it. It stays until closed, and `fileExplorer.quickFilterTypingHintSeen` in Settings >
  Advanced > Hints and warnings brings it back.

- **One call in flight, latest pattern wins**: keystrokes that land mid-call only move `pattern`, and the loop sends
  whatever stands when the call returns. Successful bursts stay batched; refused growth is replayed one character at a
  time so only unmatched characters disappear, not the valid prefix. Esc, Backspace, and reset cancel replay; appended
  characters follow it. A navigation invalidates old responses even if its listing ID is reused.
- **The answer starts a diff sequence** (`QuickFilterApplied.sequence`); the pane's row-state gate installs it, so a
  late diff numbered before the switch, which speaks the old rows, is skipped (the backend half: § The quick filter and
  in-flight diffs, in the listing `DETAILS.md`).
- **Filter requests share `pane-row-state.ts` with sort, hidden visibility, and watcher reconciliation.** The gate
  captures the applied revision for guarded backend selection remapping, retries typed `Changed` refusals after draining
  batches, and installs the response before new-space batches drain. Generation changes invalidate async selection
  reads; compare and operation snapshots require settled rows. Counts come from committed batches, so a trailing UI
  refresh never restores an old count. `listing-filter-sync.svelte.test.ts` pins both delivery orders.
- **The pattern belongs to its listing and its mode**: a new listing starts unfiltered (`reset()`, no IPC), and leaving
  Filter mode clears it, so a switch to Jump starts with every row. Moving onto search results resets it too: the pane
  keeps its `listingId` there, so the snapshot id is the other trigger (**Gotcha/Why**: without it, the folder's badge
  followed quick find onto the results and Backspace edited a pattern that filtered nothing).
- **⌃S (`pane.quickFilter`) opens a session** (`quick-filter-session.svelte.ts`, the rules are in its header): the badge
  with a caret after the pattern, then each press switches that pattern between Filter and Jump, in a cycle. It sits
  above the setting for this pane until Esc, the ×, or the folder changing, and it has to survive the jump reset
  triggers, so on Jump the buffer is HELD (`hold` in `type-to-jump-state.svelte.ts`): no timers, and `clear` is a no-op
  until `release`. Both kinds take `routeFilterKey`, so Backspace edits and arrows navigate either way; Backspace on an
  empty badge closes it, and a held one's later repeats stop there (the held-Backspace claim above). The network views
  open on Jump and stay there; a load or search results ignores the key.
- **Decision: the caret is drawn, ❌ not a text field.** A real input would take DOM focus off the list (the focus model
  above) and the arrows with it, and moving around while the pattern stays editable is the point of ⌃S. So edits happen
  at the end only. It doesn't blink, which would keep the compositor awake while a badge is up.
- **Seen from outside**: the "Filter: …" badge (`TypeToJumpIndicator kind="filter"`) carries a × that clears by mouse
  without taking focus; MCP's pane state carries `quickFilter` while one is on; the first filter ever shown raises a
  once-ever toast (`quick-filter-intro.ts`, stamped on the way up) saying what happened, that Esc brings every file
  back, and offering Jump or the Settings row.

**Filtering by Finder tags.** `tag:red report` filters by a tag and a name, and "Filter by tag…" (`pane.filterByTag`, or
a click on the badge) is a popover over the same pattern. The quick filter's `pattern` is the ONLY state: the popover
rewrites its tag part (`pick`), and typing, the badge, MCP's `quickFilter`, and the announcer read it.

- **Where things live** (`type-to-jump/`): `tag-filter-grammar.ts` parses and writes the pattern (its header is the
  grammar); `pane-tag-filter.svelte.ts` is one pane's wiring; `listing-tags.svelte.ts` reads which tags the rows carry;
  `filter-badge-model.ts` decides what the badge draws and the one hint after it; `PaneBadges.svelte` is the corner both
  badges sit in, and the popover's anchor. The popover itself is in `../tags/`, its slot is
  `dialogs/tag-filter-slot.svelte.ts`.
- **Only a whole tag name filters.** The backend ignores a tag no row carries and answers it in `unknownTags`, so
  `tag:re` shows every row and the badge names what fits. The badge says why whenever the rows can't. Once a file here
  gets a tag typed earlier, the pattern goes out again, so the rows follow the badge. `nameFallback` lets `t`, `ta`, and
  `tag` through where no file name holds them.
- **Typing can't empty the pane, a pick can**: `pick` goes out unrefused and ahead of what's typed after it, and the
  list then says "Nothing here matches this filter" (`isNarrowing`; hidden items that do match win).
- **The tags are read first.** `tag:` or an open popover makes the pane want tags (`tags-wanted.ts`). A pattern that
  names one waits, OUTSIDE `changeView`, until `getListingTags` answers, under the "Reading tags…" cover (the pane's
  second `createSortHold`, `isFilterHeld()`): the row-state queue is serial, so waiting inside it would hold a sort
  behind the tags. Typing goes on meanwhile. Esc ends the wait and clears the filter. The popover says it in place, with
  no cover.
- **Space inside an open quote types** (`isFilterQuoteOpen`), past the typing burst too, or `tag:"To do"` would select a
  file.
- **Jump and tags coexist.** With typing set to Jump, `tag:` jumps by name and only the popover filters; Esc ends the
  running jump, and the next one clears the filter. ⌃S to Jump moves only the name into the buffer and leaves the tags
  filtering; ⌃S back puts the two together (`split`). ⌘⇧F carries only the name.
- **Where tags can't be stored** (`rowCanHoldTags`, or no `colorTags`), the grammar is off: `tag:` is plain text, the
  badge is no button, the menu row is greyed, and the palette hides the command.

**Active-jump key widening.** `isTypeToJumpChar` (letters/digits in any script, `\p{L}\p{N}`) STARTS a jump. Once one is
active (`isJumpActive()` — buffer non-empty, before the reset-timeout empties it), the intercept widens to
`isPrintableJumpContinuation` (any single printable key, Shift allowed), so `-`, Space, etc. extend the buffer instead
of firing their own single-char command (deselect, toggle-selection). After the reset timeout the buffer empties and a
lone `-` is a command again. A bound ⇧Space (Quick Look by default) is the exception and goes to its command, since it
types the same space plain Space does; an unbound one stays a space. Both the DOM intercept
(`DualPaneExplorer.handleKeyDown`) and the Quick Look panel mirror (`pane-commands.ts` `routePanelKey`) apply the same
widening — landmine L9, keep them identical. These two class-of-key matchers are the one exception to the whole-combo
rule (`cmdr/no-raw-key-match`, parent `src/CLAUDE.md`): they classify a key, they don't test a combo.

**Quick find escalates what was typed, and neither intercept knows.** `takeTypedPattern()` (FilePane → `pane-commands` →
`DualPaneExplorer` → `ExplorerAPI`, rule in `type-to-jump/typed-pattern.ts`) hands the `search.quickFind` handler the
quick filter's pattern when one is on, else the jump buffer, read and cleared in one step so the indicator goes and the
next keystroke can't extend a buffer already spent. A ⌃S session's pattern lives in one of the two, so it's covered. The
filter stays on: the results pane is a listing of its own, and a search that finds nothing leaves the filter where it
was. Both badges carry a hint naming the key (`TypeToJumpIndicator`, a `ShortcutChip` in a `<Trans>` tag) while they
hold only a name; with a tag in the filter the hint is about the tag. The escalation combo needs no intercept change:
both `isTypeToJumpChar` and `isPrintableJumpContinuation` bail on a command modifier, and `routeFilterKey` lets a
modified key fall through, so ⌘⇧F bubbles to the global dispatcher untouched: landmine L9 stays a two-line mirror. What
happens after the handler (the prefill, the auto-promotion into a snapshot pane in the CURRENT tab,
`openSearchSnapshotInPane(…, { inPlace: true })`) is `apps/desktop/src/lib/search/DETAILS.md`.

**"Up" out of a snapshot pane walks Back.** `navigateHistory`'s `'parent'` arm delegates to `navigateToParent()`, which
can only no-op on a `search-results://<id>` path: `navigateSnapshot` commits the snapshot url as both path and
volumePath, so there is no parent to compute. On a snapshot pane the arm takes the `'back'` branch instead, which is
what Backspace, `⌘↑` and MCP `nav_to_parent` all mean there: leave the results, return to the folder they came from.
Fixed in the one place all three route through, not per caller.

**Open / parent keys are FilePane-local, not registry-dispatched.** `handleOpenOrParentKey` (in `FilePane`, above the
view-mode split so every view inherits it) handles Enter → open (`nav.open`), `⌘↓`/`⌃PgDown` → Browse inside
(`nav.browseInside`), `⇧⏎` → Open in app (`nav.openInDefaultApp`), and Backspace/`⌘↑` → parent. Every one is ALSO bound
in the registry for Settings display and palette/MCP, so the local handler `stopPropagation`s them — without that, the
document-level dispatcher runs the command a SECOND time (`⌘↑` → grandparent, `⌘↓` → double-open). The search-results
pane claims `⌘↓` too, and hands `⇧⏎` and View in app's `⌥F3` to the dispatcher (`search-results-keys.ts`), whose
handlers act on its cursor row. Browse inside and Open in app ignore the archive Enter setting (§ "Enter-behavior
policy"). `⌘Backspace` is deliberately excluded from the parent branch so it falls through to `file.delete` (`⌘⌫` = move
to trash, alongside `F8`).

**Selection moves the cursor on SELECT only.** `FilePane.applyIndices` reveals the first freshly selected row on an
`add` and leaves the cursor put on a `remove`: there's nothing new to reveal on a deselect, and yanking the cursor onto
a just-deselected row reads as wrong. The target comes from `firstSelectedIndex` (`first-selected-index.ts`), never
`idxs[0]`, because `selection.applyIndices` skips index 0 under `hasParent` (it never selects `..`) and the cursor must
land on the same first row it actually selected. Both sides apply the identical skip, so an `idxs` still carrying a
leading `0` can't park the cursor on the synthetic `..` row.

**Snapshot pane (`volumeId === 'search-results'`).** EIGHT integration points that MUST stay coupled, and skipping one
gives an off-by-one selection, a stuck `search-results` path, a delete on rows nobody picked, an MCP delete refused by
stale pane state, a folder re-sorted from a pane that isn't showing it, or a footer that counts nothing:

1. `computeHasParent` returns `false` (no `..` row, via the `hasParentRow` capability).
2. Opening a real entry from the result rows leaves the snapshot volume (below).
3. `snapshot-selection-sync.svelte.ts` remaps the pane's index selection BY PATH whenever the snapshot changes — no
   listing diff does it, because the rows aren't a directory listing (§ File map).
4. The pane mirrors to MCP off the snapshot rather than off a backend listing (§ File map, `mcp-sync`).
5. Its column header sorts the SNAPSHOT in the store (`sort-operations.ts::snapshotPaneId` returns before any
   `setPaneSort` or `resortListing`), because every consumer resolves the index the user sees against
   `snapshot.entries[i]`. The header itself reads no capability (below).
6. The status footer's numbers are folded from the snapshot (`snapshot-stats.ts`), since `getListingStats` has no
   listing to answer for. The feed's search branch is unthrottled and re-reads the snapshot itself, so the count follows
   a walk that's still filling the pane. Without it `stats` stays `null`, and a null `stats` costs more than the footer:
   the native context menu's header line loses its size and count too (§ "The context menu's header line").
7. `nav.parent` reveals the cursor result in its real containing folder, as does the snapshot-only “Show in folder”
   context item. Both pass the result's absolute `path` to `revealSearchResultInPane`; `parentPath` is display text and
   must never navigate. The context-menu event carries its primary right-clicked path through Rust, so a click outside
   an A/C selection still reveals B rather than rereading cursor or selection state.
8. Results opened over a folder end that folder's listing and drop its selection (`listing-loader.ts::leaveListing`).
   While the listing stayed, its selection's row numbers marked results nobody picked, a change in that folder moved
   them, and an agent's `select` by name found its row in the folder and took it among the results. Tools resolve names
   on this pane from the snapshot (`mcp/result-rows.ts`), and refuse one that several results share.

`FilePane.handleNavigate` gates the second on the `isSearchResultsView` capability (the `caps.kind === 'search-results'`
classifier, never a raw id compare), resolves the entry's `Location` (`resolveLocationOrToast`, shared with the other
nav edges), and bubbles it via the `onGoToLocation` callback → `navigate({ to: { goTo } })`, whose switch arm changes
volume (a different volume than `search-results`). An unresolvable entry shows the shared friendly toast. Skip the
resolve+switch and the pane is poisoned with `volumeId === 'search-results'` + a real path. `onGoToLocation` (go to a
location) and `onVolumeChange` (deliberate volume-(re)select) are the two distinct intents — `Location` carries no
`volumePath`, so the location-only callback is the clean seam.

**The status footer (`pane-footer.ts`).** `paneFooterVisibility` answers two questions from the view kind, and they part
company on the snapshot pane:

- `selectionInfo` — the counts and the selection summary. A search-results pane gets them: "how many hits, and how big
  are the ones I picked" is the question a search exists to answer, and until it did, the pane's footer was blank.
- `volumeSpace` — the free-space text plus the usage bar above it. The snapshot pane gets neither. Its rows all live on
  ONE volume (`snapshot-source-volume.ts`), so a figure would be computable, but the pane isn't sitting IN that volume:
  a free-space readout there answers a question nobody asked and would follow the user around their history.
  `SelectionInfo` takes this as its own `showVolumeSpace` prop rather than inferring it from a `null` space, which
  already means "not fetched yet" and keeps the empty bar track. A server's share list renders as a `normal` view but
  gets no space either (the `network` volume answers no space query), decided from the routed kind the input carries, ❌
  never a `volumeId` check.

**One footer height everywhere.** The band from the list's bottom edge to the function-key bar measures the same in a
folder, a search-results pane, a disk image, the Servers list, and a share list, so switching between them never makes
it jump. Two shared pieces carry it: the `--pane-footer-*` tokens in `app.css` (the band body's block padding, font
size, and min height, read by `SelectionInfo`; horizontal insets stay per component) and the `.pane-footer-edge` class
in `app-file-list.css` (the 2px top edge). The edge renders whenever the footer does: the usage bar fills it with its
track where a total exists, and anywhere else it stays a plain border-colored rule with no role, so it can't read as "0%
full". The min height is the text's own line box, so an empty readout (an empty folder with no space figure) keeps the
height too. Pinned by `pane-footer-band.test.ts` (the sources read the shared metrics); the heights themselves were
measured in the running app.

The snapshot pane also passes `totalMatches` (the snapshot's `totalCount`). When the search found MORE than the pane
holds — the 10,000-row cap, or a walk still filling it — the no-selection line reads "No selection, 10,000 of 34,512
matches." instead of claiming the rows are everything. Equal counts fall back to the normal "No selection, 112 files."
It renders `viewMode: 'full'` regardless of the pane's own view mode, because `SearchResultsView` is always a full list.
It also passes the reactive display binding for `nav.parent`; `SelectionInfo` renders that beside the localized “Show in
folder” footer hint, so a shortcut rebind updates the clue without remounting the pane.

**Volume capabilities (`volume-capabilities.ts`; the per-ROW gates in `row-capabilities.ts`).** Guard logic branches on
a `VolumeCapabilities` record, ❌ never on a volume-id string. The record has two halves, and which half answers is the
whole design:

- **Rust answers "what can it do."** `Volume::capabilities()` publishes `backendCanWrite`, `canExport`, `canShareLinks`,
  `canBeIndexed`, `renamesCanCopy`, `canStoreXattrs`, and `canChangeAttributes` per volume; they ride on
  `VolumeInfo.capabilities` and land on the record under `canWrite` / `canBeSource` and their own names via
  `withBackendCapabilities`. `renamesCanCopy` (S3) makes the Move dialog scan a same-volume move
  (`file-operations/transfer/DETAILS.md`). `canShareLinks` gates "Copy share link" (S3): the context menu asks
  `rowCanShareLink` (a file, not inside an archive), the palette asks it through `capabilitiesForPane` for the focused
  pane. `canChangeAttributes` gates Change attributes the same two ways (`rowCanChangeAttributes` per row; the File menu
  item and the palette row per focused pane, through `volume/focused-pane-availability.svelte.ts`, the ONE rule per
  place-gated command, which also greys Open terminal here). `canBeIndexed` gates the switcher's index affordances
  (`navigation/drive-index-manager.svelte.ts::isDriveRow`), and its per-kind default carries real weight for a phone,
  whose row is clicked before it's dialed and so before any backend has published. Canonical:
  `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` § "Trait capability model".
- **This module classifies "what is it."** `volumeKindOf` picks a closed `VolumeKind` (`local` / `smb` / `sftp` /
  `webdav` / `mtp` / `adb` / `network` / `search-results`), which keys a frozen, by-reference table of per-kind defaults
  carrying the per-namespace UI structure Rust has nothing to say about (`hasBackendListing`, `hasParentRow`,
  `syncsToMcp`) plus the fallback write/source answers. It's NOT a `Record<string, boolean>` bag — `kind` is the
  discriminant. The two ROUTED kinds (`archive`, `git-portal`) are in the same table but come from the PATH, resolved
  one layer up in `capabilitiesForPane`.

- **❌ Never source KIND from the backend.** An OS-mounted SMB share that hasn't been upgraded to a direct smb2 session
  is served by `LocalPosixVolume`, so a backend-published kind would say `local` for a share that's plainly SMB to the
  user, flipping its tint, its view, and the search-indexing wording. Kind is about the storage; capability is about the
  backend.
- **The table is a FALLBACK, not a duplicate.** It stands where Rust has no volume to ask: the two virtual kinds (no
  `VolumeInfo` at all), the two routed kinds (kind-from-path over the parent drive's volume, whose routed volume never
  enters FE state so it has no `VolumeInfo` either — and `ArchiveVolume` itself declares `backend_can_write: false`,
  because zip editing is the app's managed archive-edit rewrite), a favorite id, and the window before a discovered
  volume's backend registers. Where the backend HAS answered, its answer wins.
- **Per-KIND vs per-VOLUME.** The other per-volume runtime flags (`mountIsReadOnly`, `supportsTrash`, `connectionState`,
  `deviceReadiness`) stay on `VolumeInfo` and layer on top. `mountIsReadOnly` is a claim about the MOUNT and
  `capabilities.backendCanWrite` a claim about the BACKEND, so they're separate on purpose; both combinations occur (a
  writable backend on a read-only mount, a read-only backend on a writable disk), which is why the names say which is
  which. Only the transfer-destination guard reads `mountIsReadOnly` today.
- **One classifier, not two.** `volumeKindOf` is the SUPERSET of `volume-tint.svelte.ts::volumeKindFor`: it checks the
  two virtual ids first, then DELEGATES to `volumeKindFor` for the real kinds, overriding its `'other'` fall-through
  (favorites + real-but-unclassified) to a `'local'` default so the kind → table lookup is TOTAL (no input can miss the
  table; `capabilitiesFor` never returns `undefined`). The tint classifier keeps its own body and output, so tint stays
  byte-stable — this module never feeds its `'local'` default back into tinting.
- **`capabilitiesFor(volumeId)`** is the store-reading entry point: it resolves the `VolumeInfo` once, classifies from
  it, and folds in whatever the backend published. It returns the frozen row by reference when backend and default
  already agree (every ordinary volume), so the hot path stays allocation-free.
- **`capabilitiesForPane(volumeId, path)`** is the layer every write guard uses: it resolves the three ROUTED kinds from
  the path first (archive by suffix, git portal by `isVirtualGitPath` gated on the live `showVirtualGitPortal` toggle,
  restic by the first `Browse snapshots` component), taking the LEFTMOST boundary when they nest, as the backend's
  `resolve` does, and otherwise defers to `capabilitiesFor`. ❌ No routed branch folds in the parent drive's published
  capabilities: those answer for the drive, and the pane is inside something ON it. A fourth routed kind, `share-list`,
  is checked first and only on the `network` volume (§ "A server's share list (kind-from-path)").
- **A question about a PANE asks `capabilitiesForPane`, ❌ never `capabilitiesFor(volumeId)`**: on `network`, the
  volume's own row is the Servers list's, so a share-list pane would read as the Servers list. `capabilitiesFor` stays
  where the VOLUME is the question (the terminal and search gates, the transfer dialog's `renamesCanCopy`,
  `confirmation-skip.ts`'s S3 check, MCP `select_volume`'s landing, which is always the Servers list) and where no pane
  path exists.
- **`deleted-dir-poll.ts` drops an answer about a folder the pane has since left**: a share that mounted back elsewhere
  moved the pane mid-poll, and the old path's "missing" walked it off the share.
- **`deleted-dir-poll.ts` trusts the backend's "missing" for `/` too**: a pane on `/` that hears it twice walks up (the
  walk never probes `/` itself, and the fallback asks the same disk about `/` before `~`) and lands on `~`. So every
  host must answer its root "there"; the browser demo's `InMemoryVolume` once didn't (`crates/cmdr-fs/DETAILS.md` §
  "`InMemoryVolume` honors the contracts data safety leans on").
- **`paneFolderIsPolledForDeletion(volumeId, path)`** gates `deleted-dir-poll.ts`, which exists only for FSEvents' blind
  spot (macOS doesn't report a watched folder's own deletion). Two halves: the kind's `pollsForDeletedFolder` (true for
  `local`, `smb`, and `archive`; false for the `.git` portal, whose snapshot folders never exist on disk, and for every
  kind with no OS mount), AND `isPlainFilesystemPath(path)`. ❗ The path half is what holds once a pane's row is gone:
  an unplugged phone keeps its `adb://` path, and a removed server's stale id classifies as `local`. Before this gate a
  phone or server pane polled the boot disk with its scheme path (`root_anchored` makes it `/adb:/…`, which never
  exists), so it escaped a walk-up only because the volume root "missed" too, and once the row left the list the
  `volumePath` fell back to `/` and the poll re-listed the gone place every few seconds. Whether a phone or server pane
  should notice its folder being deleted on the device is an open product question, not something this gate answers.
- **`deleted-dir-poll.ts` asks the pane's OWN volume (`getVolumeId`), ❌ never the boot disk**, for the folder, the
  volume root, and the walk-up's `resolveValidPath` (with `connectionState`, so a live session's rungs get the session
  wait). The `smb` kind polls whether the share is on the kernel mount or a direct session, and a direct pane's path is
  the server's own bytes, which smbfs can't always resolve: an NFD folder name (common on a Synology a Mac wrote to
  through AFP, Synology Drive, or Photos) isn't listed by smbfs and `stat`s ENOENT in both spellings, and a name smbfs
  looked up and missed stays invisible for 2–5 s (once over 20 s) after another client creates it. Asking the boot disk
  read those as "deleted" twice and bounced the pane to the parent 2–4 s after entering (#1338; verified on the Docker
  `smb-consumer-unicode` fixture against a plain `mount_smbfs`, macOS 27, 2026-11-23). A local or kernel-mounted volume
  still answers with a local `stat` (`LocalPosixVolume` has a `local_path`); a direct `SmbVolume` answers with
  `Volume::presence`, byte-exact.
  - **Cost on a direct share**: one smb2 `stat` compound (CREATE + two QUERY_INFO + CLOSE, ONE round trip) every 2 s per
    pane showing a folder there (at most two panes), on the existing session (`clone_session` leases it, no new
    connection); the volume root needs no round trip. Under `io_budget` a stalled server gets 10 s
    (`SESSION_IO_TIMEOUT`), then "couldn't tell", which resets the miss counter; a refusal or a dropped session is
    "couldn't tell" too, so a slow or flaky NAS can't cause a bounce. The kernel `stat` it replaces went over the wire
    as well, through smbfs.
  - **It skips its tick while the main window is hidden** (`isMainWindowVisible` in
    `routes/(main)/main-window-visibility.ts`: minimized, app hidden, another Space, fully covered) and checks once the
    moment the window shows again (`onMainWindowShown`), so a hidden Cmdr spends no round trips. ❗ Visible but not
    frontmost keeps polling: that's exactly when Finder or another client deletes the folder. Not polling direct SMB
    panes at all would lose "deleted by another client" detection, since the share's `CHANGE_NOTIFY` reports that
    removal only to the PARENT's listing.
- **`rowIsOsVisible(volumeId, rowPath)`** answers ONE row's "is there a real file behind this", the gate behind the
  context menu's `Share` (see § "Sharing a row" below). ❌ It is NOT `capabilitiesForPane`: that one uses the WIDE
  archive check, so it would call a `.zip` FILE unshareable, and sharing a freshly-made archive is the point.
- **F4 (edit) goes through `editor-open.ts`**: `openInEditorOrExplain(volumeId, rowPath)` hands a file to
  `#lib/text-editor`'s `openFileInEditor` only when its path is a plain filesystem path AND `rowIsOsVisible` holds, and
  otherwise shows `fileExplorer.edit.notOnThisMacWithKey` (a camera that takes no writes, an archive’s insides, the
  `.git` portal), pointing at View’s live key (`viewShortcut`), or `notOnThisMacWithoutKey` naming the View command once
  none runs it. A file on a server that opens by working copy (`workingCopyVolumeOf`; a phone too) goes to
  `openFileInEditor` with its volume before that gate, and `apps/desktop/src/lib/remote-edit/DETAILS.md` § "Opening" has
  the rest. The guard lives here because it's a pane question; WHICH app opens the file, the missing-app fallback, and
  every toast around the launch belong to `apps/desktop/src/lib/text-editor/DETAILS.md`, and neither the setting nor a
  rule's Edit app widens what the guard accepts. The pane's `file.edit`, the search-results F4 (against the snapshot's
  `volumeId`), and the new-file auto-open all call it; its `EditorPressOutcome` is `opened` (an app was asked, a
  fallback included), `refusedNotOnThisMac`, or `launchFailed`, and `file.edit` counts `editor_opened` only on `opened`.
  ❌ Never call `openInEditor` on a row directly: an editor launch on a scheme path does nothing and says nothing. Its
  gate is `rowHasFileOnThisMac` (scheme plus `rowIsOsVisible`), shared with the default-app open below.
- **Opening a file in its default app goes through `default-app-open.ts`** (Enter, double-click, the Enter popup's Open,
  the context menu's Open, `open_under_cursor`). `openWithDefaultAppOrExplain(volumeId, entry)` sends a server's
  working-copy file (`workingCopyVolumeOf`) straight to `openFile`, with no "Opening…" toast, and refuses a row
  `rowHasFileOnThisMac` rejects with `fileExplorer.open.notOnThisMac` (pointing at the live View key), then calls
  `openFile(path, volumeId)`, which now waits for macOS's answer and throws a typed `OpenPathError`. The backend asks
  the ROW's volume too, because a direct SMB share whose macOS mount went away keeps `/Volumes/…` rows, has no switcher
  row, and so classifies as `local` here (`crates/cmdr-file-tools/src/default_app.rs`). Its `notOnThisMac` gets the same
  toast, `notOpened` / `launchRefused` get `fileExplorer.open.didNotOpen`, and `timedOut` only logs (the app may still
  open). Every refusal toast reuses the "Opening…" toast's id and waits for it to land, so the reason replaces it rather
  than the other way round. "Open with" is decided in Rust (`menu/open_with/mod.rs::launch_with` asks the listing's
  volume) and announced through `open-with-copy-bridge.ts`.
- **Cmdr's own open-with rules apply inside that same `openFile`** (macOS; `#lib/open-rules/CLAUDE.md`). A file whose
  rule has an Open app opens there, and the "Opening…" toast names it, because `default_app_name` answers the rule's app
  first. When that app is gone, Rust opens NOTHING and answers `ruleAppMissing { extension, appName }`: a silent
  fallback would open the file where the person said not to. The toast (`RuleAppMissingToastContent`) offers "Open in
  {OS app}", named through `defaultAppName(path, { ignoreRules: true })` ("Open without the rule" when the OS names
  none), which re-enters `openWithDefaultAppOrExplain(…, { ignoreRules: true })` (the ignore-rules command, and an
  "Opening…" toast naming the OS's app), and "Edit rules", the Settings deep link.
- **View in app (`file.viewInApp`, ⌥F3 on macOS) goes through `view-in-app.ts`.** `viewInAppOrOpen` asks Rust first
  (`viewInApp(path, volumeId, listingId)`), which opens the file in its rule's View app or answers `noViewRule` with
  nothing launched. On `noViewRule`, and for a folder, it does exactly what ⇧⏎ does. ❗ It asks BEFORE
  `rowHasFileOnThisMac`: with a View app, a file inside an archive goes over as a read-only copy, as "Open with" sends
  one, and `open-with-copy-bridge.ts` says how that went. `listingId` is `null` on search results, which are in no
  listing (the pane still holds the last folder's id). The "Opening…" toast names no app, since only Rust knows which,
  and shows early only when the answer takes over 300 ms, so a file with no View app gets Open in app's toast alone. A
  copy's outcome (launched, refused, a password prompt) takes the toast down, and one that lands before the command
  answers keeps it from showing (`openingCopySettled`). A View app that's gone gets the same toast body, whose button
  runs Open in app.
- **"Default app" never names an open that follows the rules.** ⇧⏎ (`nav.openInDefaultApp`, "Open in app") and the Enter
  popup's Open follow the rules, so they say "app", not "default app"; an archive's right-click item names the rule's
  app when a rule covers the type (`FileMenuFacts::rule_app_name`), else keeps "Open in default app". Only the
  missing-app toast's button skips the rules, and it names the app it lands in (#1778).
- **Enter on a selection (#2192)** goes through `selection-open.ts`, and so does ⌘↓ on a plain file, as in Finder; on
  anything it steps into, ⌘↓ steps in whatever is selected (`browseInside`'s `openPlainFile`). The KEYS only: a
  double-click, the menu's Open, ⇧⏎, the palette's Browse inside, and `open_under_cursor` keep to one row. With
  `behavior.enterOpensSelection` off (the default) it's the ordinary Enter, in the same tick. On, it opens every
  selected file through one `openSelection` call, and Rust groups them by app (`crates/cmdr-file-tools/DETAILS.md` §
  "Opening a selection").
  - **It opens the selection only when Enter would hand the cursor's row and every selected row to an app**
    (`activationOf`, then `goesToAnApp` for the looks a listing can't answer). A folder, an archive Enter browses or
    asks about, or a file inside an archive Cmdr can't write (the viewer shows those) anywhere among them means Enter
    acts on the cursor's row alone. One rule rather than "skip the folders": a half-opened selection looks like a bug.
  - **The cursor's row needn't be selected**, as for F5 and F8: Insert and ⇧↓ leave the cursor one row past the last
    selected one. The cursor on a folder, a link to one, or `..` still steps in.
  - **Nothing is fetched.** A row `rowHasFileOnThisMac` rejects (a phone, a server) is left out and named; when no row
    passes, Enter does its ordinary refusal or view on the cursor's row.
  - **Above 20 files it asks** (`OpenManyDialog`, no default button, so a held Enter can't answer), and past 1,000 it
    says so and opens nothing. It reads at most 1,000 rows, so a folder further down such a selection isn't seen. A
    second Enter while one is opening is ignored.
  - **What stayed closed is one persistent toast** on the "Opening…" toast's id: how many of how many, then each reason
    with its first three names (`SelectionProblemsToastContent`).
  - **The notice** (`behavior.enterOpensSelectionHintSeen`): the first Enter the setting WOULD have changed raises it,
    after the ordinary open went out; a selection with a folder, or a cursor row no app got, leaves it unspent. Toasts
    never take focus.
- **❗ Nothing switches exhaustively over `VolumeKind`.** Every consumer is a positive-list comparison, so a new member
  compiles clean everywhere and silently falls out of each list. The four to walk when you add one:
  `volume-tint.svelte.ts::tintForKind` (falls through to `'none'`), `search/search-target-volume.ts` (a missed remote
  kind gets the LOCAL coverage voice), `open-terminal/terminal-target.ts::canOpenTerminalIn`, and `rowIsOsVisible` (a
  missed kind offers `Share` on a row with no file behind it).
- **To add virtual volume #3:** add a `VolumeKind` member, a table row, and a `volumeKindOf` branch, then walk those
  four.
- **To add a real backend:** override `is_writable` and answer `BackendKind::can_be_indexed` in Rust, then give its
  `VolumeKind` row the same `canBeIndexed` for the window before it registers.

Consumers read the record directly: `SearchResultsView.svelte` reads `capabilitiesForKind('search-results')` (it always
renders a search-results pane), and every capability-GUARD consumer reads it for a PANE via `capabilitiesForPane`.
There's no Search-specific capabilities shim — `lib/search/capabilities.ts` keeps only the
`searchResultsNotAFolderToast()` string. The guards:

- **Dispatch** (`command-dispatch.ts::blockedByCapabilities`) + **F-bar** (`FunctionKeyBar.svelte`): paste, mkdir,
  mkfile, and rename all off `!canWrite`. One flag, because it's one question — Rust answers it with one
  `backendCanWrite`, and splitting it here would be the hand-maintained duplicate all over again. Both read
  `capabilitiesForPane(volumeId, path)`: a routed pane's volume id is the writable parent drive, so the volume row would
  answer for the wrong thing. What differs between them is the ANSWER to a refusal, and deliberately: the F-bar disables
  the button, while dispatch blocks (with its toast) only on the `search-results` kind and leaves the routed kinds to
  `readOnlyRefusal`'s kind-worded alert, which is the last line for a shortcut bound outside the bar.
- **Clipboard** (`clipboard-operations.ts`): the snapshot-clip path gate off `kind === 'search-results'`, and the routed
  copy-out refusals off `routedCopyOutHint`, which maps `kind === 'archive'` / `'git-portal'` / `'restic'` to their own
  "use F5" toast (a routed path isn't OS-resolvable, so the system clipboard can't carry it).

  **Every other row goes on the clipboard, one of two ways, and its PATH decides which** (`putOnClipboard`,
  `#lib/path/canonical.ts::isPlainFilesystemPath`): a plain filesystem path as a file any app pastes, anything else
  (`mtp://`, `sftp://`, a share kept inside Cmdr) in Cmdr's own format, by its volume, under a toast saying it pastes
  within Cmdr. ❌ Not a list of kinds: a kind missing from one would hand `sftp://…` to `NSURL::fileURLWithPath`
  (`clipboard/pasteboard.rs`), which reads an unknown scheme as a RELATIVE path and answers a file URL under the process
  working directory. The path also still says so for a phone unplugged under its search results, which has left the
  volume list. A search-results pane passes the volume its search covered (`SearchSnapshot.volumeId`), since its own id
  is virtual. What the format holds and refuses: `apps/desktop/src-tauri/src/clipboard/DETAILS.md` § "Files on a server
  or a phone".

  **A paste of those files** is the transfer F5 and F6 start, on the volume id Rust answers with them. ❗ A MOVE starts
  unasked only when `remoteSource.moveDoubt` is `null`: the clipboard still holds what this running Cmdr put there last.
  Any other (an earlier run's, one an app put back, or one whose phone left halfway through a move) opens F6's dialog on
  the pasted files with that `doubt`, which says why it asks and names them and their folder (`shownSourceFolder`:
  "Virtual Pixel 9, Cut", ❌ never the address), which "Skip confirmation" doesn't skip, and which arms before a key can
  confirm it. An Enter pressed while the clipboard was read is dropped. Nobody asked which of the files are folders, so
  the dialog counts none. `clipboard-operations.copy-out.test.ts` pins both per kind. A paste that starts takes a cut's
  "ready to move" message down, ❌ never a refusal that took its place.

  **The key each hint names is read LIVE off `file.copy` / `file.move`** (`transferShortcut`), ❌ never spelled `F5` in
  the catalog: both are rebindable in Settings > Shortcuts, and a hardcoded name starts lying the moment someone moves
  one. It’s a snapshot at toast-build time (a toast isn’t a live-updating surface). ❌ Never a fall back to the default:
  a default the user removed runs nothing, so each has a `…WithoutKey` sibling that names the command instead, the same
  contract `transfer-error-messages.ts` uses for `file.deletePermanently` and `file.rename`.

- **Transfer / delete** (`file-operation-commands.ts`): source routing (snapshot builder) off `!hasBackendListing`.
  `readOnlyRefusal` turns rename / mkdir / mkfile / delete away up front on a read-only routed pane, worded per kind
  (`fileExplorer.readOnly.archive*` for tar/7z, `nestedArchive*` for an archive inside an archive, a zip in a zip too,
  `fileExplorer.readOnly.gitPortal*` for a snapshot). The archive pair is picked by `readOnlyArchiveAlert`, off the
  typed `archiveReadOnlyReason` (`volume-capabilities.ts`), the same rule that gates the pane. The destination guards
  (search-results dest-paste block off `!canWrite` scoped to the `search-results` kind so the toast wording stays
  correct; the same two routed alerts; the `mountIsReadOnly` alert per-`VolumeInfo`) live in `transfer-entry.ts`'s
  `checkTransferDestinationGuard` so F5/F6, drag-and-drop, AND paste run the identical chain — see
  `file-operations/transfer/CLAUDE.md` § "One transfer entry seam". The `search-results://` URL parses stay (namespace
  mechanics).
- **`pane-commands.ts`**: `isSnapshotPane` (the Selection-dialog banner flag) off `!hasBackendListing`.
- **`selected-paths-read.ts`**: snapshot-vs-listing resolution of the copy-path selection off `!hasBackendListing`.
- **The column header** (`views/FullList.svelte` → `FullListHeader` → `SortableHeader`) reads no capability at all:
  every pane that renders a file list sorts one. What varies is `sortBy: SortColumn | null`, where `null` means the rows
  are in no column's order (the snapshot pane's ranked state): every header stays clickable, none is active, no caret
  draws, and no column claims the caret allowance in the measured tracks (`measure-column-widths::chromeFor`). Where a
  snapshot pane's click goes and why: `../../search/DETAILS.md` § "The snapshot pane's row order".
- **MCP sync** (`pane-mcp-sync.svelte.ts`): its rows, selection, and cursor are one revision's, since `tag`,
  `multi_rename`, and `rename` turn the mirror's row numbers back into files. A folder that never holds still gets an
  unchecked push after `BACKGROUND_SETTLE_MS`, so `cmdr://state` never freezes, while the push a tool waits on
  (`flushPaneStateToMcp`) answers `false`, which `mcp/pane-flush.ts` turns into the tool's error. An unchecked push that
  a tool's flush overtook is dropped, or it could land between the flush and the tool's read. It's gated on
  `syncsToMcp`. The deps interface carries a single `getSyncsToMcp()` accessor (FilePane supplies it from its derived
  caps); every kind mirrors today. A search-results pane DOES mirror even with no backend listing: its rows come off the
  frontend snapshot through `snapshot-mcp-rows.ts` (basename in `name`, absolute path in `path`, no recursive fields),
  its `totalFiles` is the snapshot's own count. ❌ Don't turn that push back off: the tools' selection check reads this
  store, so a pane that pushes nothing leaves it describing whatever directory the pane came FROM, and a tool would
  judge by that one's selection. The check: `crates/cmdr-tools/src/actions/DETAILS.md` § "Nothing selected".
- **The mirrored rows carry the pane's OWN "is this size still moving" answer**, as `recursiveSizeUpdating`.
  `inFluxAnswerFor(volumeId)` composes it exactly as `FullList` composes its hourglass
  (`aggregating || under a walk || this dir's own pending writes`), resolved once per push and asked per row, so a row
  marked `[size-unsettled]` in `cmdr://state` is exactly a row wearing the hourglass on screen. ❌ Don't mirror the raw
  `recursiveSizePending` field instead: that's one of the three terms, and it calls a folder settled through the whole
  walk that's rewriting it, which is when its number is furthest from the truth (a folder read `≥422 GB` on its way down
  to 56 KB). Read outside a reactive context on purpose — a push is triggered, not subscribed, and the index storm that
  moves these numbers fires the `listing-index-sizes-changed` ticks that re-push (throttled to one push per 5 s in
  `FilePane.applyIndexSizes`, since each push re-reads and ships the visible range). The rendering side:
  `crates/cmdr-tools/src/resources/DETAILS.md` § "Directory sizes say how much they're worth".
- **`has-parent.ts`**: `computeHasParent` folds the snapshot rule via `hasParentRow`, then reads Rust's `atVolumeTop`
  (the listing's own "this is the volume's root"), falling back to the `=== root` compare only until a listing of the
  folder said (or on a routed pane, whose container top has a `..` back out). `topFolderLeadsOut` (a server's top folder
  whose `..` leads out) is the one way a volume's top folder gets a `..` row.
- **FilePane alt-view chain** (`FilePane.svelte`): the kind-structural view selection resolves through a `paneViewKind`
  derived discriminant (`'search-results' | 'normal'`) off `caps.kind`. The `{#if}` chain branches on `paneViewKind` for
  the one alt-view (`SearchResultsView`; the Servers list and a share list are listings) and the SelectionInfo footer
  (`paneViewKind === 'normal'`). The RUNTIME-state branches (`unreachable`, the SAVED-place dial, the reconnect cycle's
  `RemoteConnectState`, the gave-up banner, `loading` / `friendlyError` / `error`) stay per-feature and gate IN FRONT of
  the descriptor, byte-identical precedence. This is a derived discriminant, NOT a new component. The git lookup and the
  type-to-jump keystroke read `!caps.hasBackendListing` for the "is there a real directory" half; the git lookup's
  `isDeviceVolumeId(volumeId)` skip STAYS — MTP and ADB have a backend listing but git can't run on either. The
  dir-exists poll reads its own capability instead, `paneFolderIsPolledForDeletion` (§ "Volume capabilities"). `caps` is
  derived once per pane (`caps = $derived(capabilitiesForPane(volumeId, currentPath))`); the named `isSearchResultsView`
  derived re-sources off `caps.kind`.

### A pane on a saved place

`place-connect.svelte.ts` is the pane's half of "opening a place that isn't live brings it to life in the pane, with a
cancel". Its `$effect` fires when the pane's `VolumeInfo` carries `connectionState === 'saved'` — a real volume id with
no session behind it, so every listing on it would refuse until something dials.

- **One dial per landing.** The effect re-runs on every `volumes-changed` refresh, so a `dialed` guard keyed on the
  volume id is what stops a dial per refresh against a server the user opened once.
- **The attempt id is held outside `$state`**: nothing renders it, and it exists so Cancel has something to aim at
  before the dial returns (`#lib/servers/CLAUDE.md`).
- **It dials where the pane already stands.** Picking a `saved` place sends the pane straight to its start folder
  (`../navigation/picked-volume-path.ts`), so `connected` reloads the landing rather than navigating after the fact: no
  second history entry, and no pinned-tab fork on arrival. A restored tab or a favorite keeps its own deeper path.
- **❗ An SFTP server picked with no start folder opens where its connect says.** Its home folder is known only once it
  connected, so the pick commits the root and marks the tab `picked` (`navigate/opening-path.ts`), and `connected`
  enters the best path instead: the other pane's folder, the remembered one, the landing, the root, in
  `determineNavigationPath`'s own order. An unmarked root (a restored tab, Go to path, an agent's path) was asked for,
  so it's entered `exact`.
- **❗ Until then the pane lists NOTHING** (`holdsListing`), from the pick to the enter, the row going `direct` before
  the dial's own answer included: `path-sync.ts` syncs the path only, and loads once the hold ends (`released`). Listing
  the root meanwhile, even refused as not connected, landed through `commitPathFromListing` and made `/` the remembered
  folder, which then won over the home folder. A picked root is never remembered while its folder is undecided
  (`isUndecidedPick`, `isUnopenedPick`); one somebody walks to is.
- **`connected` ENTERS the place** (`enter`, which is `breadcrumb.handleVolumeChange`: the route a switcher pick takes)
  rather than waiting for the row to flip to `direct` on the next broadcast, which is what makes the place feel like it
  opened rather than waited. ❗ Entering, ❌ not reloading the listing: the root, the path, the listing, and the disk
  space have to move together.
- **A share or server that just went live is entered at the deepest folder that still exists** (`folderThatExists`,
  asking the place itself, inside its root, else the root; SMB, SFTP, WebDAV, and S3, `walksOnConnect`). A restored tab
  (`initialization.ts`) or a favorite keeps the folder it points at in an unconnected place, and that folder may be gone
  by the time the session is up; ❌ don't drop the walk and leave an error over a missing folder. A phone dials through
  `device-connect.svelte.ts`, which re-runs the pane's listing as it stands.
- **A live SMB share is followed to where its mount IS**, whenever the pane's root differs from it OR the folder the
  pane stands in is outside it, and `connected` / `already_live` land at the LIVE path before the saved row's remembered
  one. ❗ A kernel mount can finish after a Cancel without updating the saved row: the pane then sat at the stale path
  listing "Not connected yet" over a live share, and Try again landed there again. A `cancelled` answer over a place
  that is live by then shows no "isn't connected" view. ❗ "The folder" is the one the pane was SENT to
  (`getEnteredPath`, the `initialPath` prop committed with the volume id), ❌ never the pane's own `currentPath`: that
  catches up an effect after a switch, so it still named the previous volume's folder, the follow re-entered the share
  at its root, and Go to path into a share folder from another volume came to rest on the remembered folder.
- **A failed listing lists again the moment its volume is live** (`live-retry.svelte.ts`), by any route and with no
  timing assumptions, once per live spell so a real error can't loop. ❗ The structural answer to the Cancel race: a
  Cancel within ~20 ms of a pick left "Not connected yet" over a share whose mount then finished; whatever order the
  cancel answer, the error, and the mount arrive in, "failed, then live" now heals. ❗ Only an error from the pane's OWN
  volume (`FilePane`'s `listingErrorVolumeId`): Back from a share list's sign-in screen onto a live share switched the
  volume while the share list's error still showed, and the retry listed `smb://<server>/` on the share's volume before
  the pane's own load corrected it (QA 2026-11-26).
- **A pick of the place the pane stands on dials it when it isn't connected** (`picked`, fed from the breadcrumb's
  volume change): after a Cancel or a refusal the pane is already on that volume, so nothing else moves, and the
  switcher's pick of it did nothing. A reload alone left the pane's root at the share's old mount path, so the status
  bar kept the boot disk's space and the missing-folder poll walked the pane to Macintosh HD.
- **A live share is followed to its mount path.** Whenever a live SMB row's `path` isn't the root the pane holds, the
  pane enters it again there, keeping the folder inside (`rebaseOnRoot`). The live row's path is `statfs`'s; a pane
  whose volume and root disagree listed 11480's share under the path 11482's held, where a write would reach the wrong
  server. A `followed` guard stops a refresh that lands before the pane's root catches up from entering twice. The pane
  keeps its folder, a folder spelled at another root of the share (`aliasRoots`: a pane on `//server/share/docs` when
  `Z:` arrives) included. `cancelled` clears the view and says nothing. `reconnecting` KEEPS the spinner: the backoff
  loop owns it, and `smb-view-state`'s own `RemoteConnectState` takes over once the row reaches `disconnected`.
- The listing still runs underneath and fails, setting `listingError`. That branch sits BEHIND this one in the chain, so
  it never shows, and the reload on connect clears it.

### A place whose root moved under the pane

`volume-root-follow.ts` answers `volume-root-changed`: saving an edit to a CONNECTED place moved its root, its start
folder, or both (`crates/cmdr-network/DETAILS.md` § "Editing a connected place"), or a mounted drive was renamed
(`crates/cmdr-volumes/src/registry/DETAILS.md` § "A renamed drive"). Where each path goes is
`../navigation/root-change-follow.ts`; this module applies that rule, in one order:

1. ❗ **The volume store's row moves first** (`applyVolumeRootChanged`). The event arrives before the debounced
   `volumes-changed`, and `navigate()` checks a server target against the row's root, so a pane following a WIDER root
   would be refused against the old one.
2. **Each pane's active tab moves through `navigate()`**, as a terminal `'fallback'` `selectVolume` with
   `pushHistory: false`. Following an edit isn't a step the person took, so it grows no Back target and forks no pinned
   tab. The pane's `initialPath` effect reloads the listing.
3. **A tab no pane is showing** has nothing to navigate, so its path is rewritten in place, its remembered cursor row is
   cleared, and its pane's tabs are saved.
4. **`lastUsedPaths[volumeId]`**, so the next switch onto the place lands inside it.

Each window's `DualPaneExplorer` subscribes on its own (`createVolumeRootFollow`). The rule is idempotent, so two
windows rewriting the one shared remembered path agree. ❗ A test that mounts `DualPaneExplorer` with a mocked
`#lib/tauri-commands` needs `onVolumeRootChanged` and `onServerPlaceMoved` stubs, or `onMount` throws and the run fails
with no failing test.

### A forgotten server

`server-forget-follow.ts` answers `server-forgotten` (emitted by `forget_saved_smb_host`), on the same subscription:
every place the server had loses its `lastUsedPaths` entry, and so does Servers (`network`) when its remembered path is
one of the server's share lists, by whole components. **Why**: Forget left them, so the server added again opened its
share inside the folder a pane last used there and Servers reopened its share list (found by the Linux SMB E2E, where
`column-attributes-smb` broke `smb.spec.ts`'s by-IP `..` test, 2026-12-20).

### A place whose server moved to a new address

`server-move-follow.ts` answers `server-place-moved`, on the same subscription: a saved server's edit changed its
address, so its places have NEW ids and every path on them a new prefix (`apps/desktop/src-tauri/src/server_move.rs`; by
then the stores, the password, and the favorites already name the new address, and the old session is gone). Each path
is respelled by whole components (`pathAfterServerMove`), in one order: the store's rows are re-keyed and read `saved`
first (`applyServerPlaceMoved`); every tab's back/forward history is respelled in place; each pane's active tab moves
through `navigate()` (terminal `'fallback'`, no history push) onto the `saved` row, where `place-connect` dials it like
any first open, so a new host's key or a missing password asks in the usual place; a background tab is respelled in
place, keeping its cursor row (the same folder), and saved; `lastUsedPaths` moves to the new id, and so do the media
index's per-volume choices and the volume's color (`followVolumeColor`, `followVolumeMove`, idempotent across windows:
the second finds nothing under the old id). A place that kept its id (a WebDAV base path that moved, or an SMB share at
Save) isn't navigated: its row going `saved` is what redials the pane. ❗ An SMB share's re-key comes later, at its
first MOUNT at the new address, so its event carries the new id's live `connectionState` and the row keeps it (or the
old row just goes, when the mount's own row is already listed): a row re-keyed as `saved` would make the pane dial a
share that's up (`docs/notes/server-address-move.md` § "SMB: a pending move").

### A pane on a phone

`device-connect.svelte.ts` is the device twin of the section above: same seam, same typed `RemoteConnectState`, same
one-per-landing rule. Its gate is `deviceReadiness` rather than `connectionState`, because a phone waiting for its
"Allow USB debugging?" tap has no session to be in any state about (`#lib/adb/DETAILS.md` § "Two fields, two
questions").

- **A `waiting_for_authorization` row is NOT dialed.** The answer is known in advance (`unauthorized`), so the factory
  renders the waiting state and spends nothing. The next `volumes-changed` carrying `ready` re-runs the effect and the
  dial starts with nothing pressed.
- **The auto-proceed is a READ, not a listener.** `getCurrentVolumeInfo()` is the pane's own lookup into the volume
  store, and the store is what subscribes to `volumes-changed`. One subscription for the whole app, ❌ not one per pane.
- **The effect keys on `<volume>:<readiness>`**, so one landing is one dial AND a readiness change (the Allow tap) is a
  fresh decision. A plain volume-id guard would strand the pane in the waiting state forever.
- **❗ It is the ONE dialer, and it HOLDS the pane's listing** (`holdsListing`). Path resolution never dials, and a
  phone nobody has dialed has no registered volume, so a listing there can only come back refused (`NotConnected`, never
  `NotFound`: `src-tauri/src/adb/DETAILS.md`) and would put an error over the connecting state. The reload on connect is
  what lists the phone. The hold is threaded through `path-sync.ts`'s `isHeld` input (a `sync-path` arm) and the
  mount-time load's own branch.
- **❗ While the hold is on, a `null` state renders NOTHING**, so every way a dial can end has to leave a non-`null`
  one: a `refused` with the reason and, where a second try could work, a Try again. That covers both cancels (the button
  on `connecting` and the one on `waiting_for_device`), the backend's own `cancelled` answer, a failure with no typed
  reason (which shows `adb.connect.transport`, because its own text is untranslated diagnostics that belong in the log),
  and a device row whose path names no serial. ❌ Releasing the hold instead is NOT the escape hatch: nothing re-runs
  the listing on that path, and one that ran could only come back refused, because the phone has no volume until this
  factory dials. "A cancel says nothing" means not scolding someone for what they did, ❌ not leaving them in an empty
  pane.
- **`holdsListing` is a `$derived` off the volume id and the factory's own record, ❌ never off `state`.** The
  mount-time load runs before this factory's `$effect` has said anything, so a gate read from the view state would
  depend on `$effect` ordering — correct today, silently wrong after any reordering.
- **❗ "Open" is re-checked against the row, so an eject re-dials.** `volume_listing::complete` fills `capabilities`
  only for a registered volume, and an eject unregisters the volume while `adb` keeps the phone listed (same id, same
  readiness). A row SEEN with `capabilities` since the dial that comes back without them resets the factory's record,
  which re-holds the listing and dials again. ❌ A missing `capabilities` right after a dial is NOT an eject: the dial's
  own broadcast can land after `connectAdbDevice` answers, so the baseline is what the row says when the dial lands.
- **MTP needs no dialer.** The backend auto-connects a phone on hotplug and lists only its storages, so a pane only ever
  stands on a storage that's already open.

**The volume-id string compares that REMAIN are not guards — don't "finish the sweep".** A grep for
`=== 'search-results'` / `=== 'network'` / `volumeScheme(…) === 'mtp'` (and the `!==` forms) across `apps/desktop/src/`
returns hits, and every one is a classifier input, a namespace mechanic, or a display choice. Forcing one of those
through the capability record is the "differently complicated" failure mode to avoid:

- **Classifier internals (the inputs that FEED `volumeKindOf`).** `volume-capabilities.ts` (the two virtual-id checks),
  `volume-tint.svelte.ts::volumeKindFor` (`fsType === 'sftp'` / `'webdav'` first, then
  `category === 'network' || fsType === 'smbfs'`), `volume-grouping.ts` (`category === 'network'` sidebar grouping),
  `lib/volume-scheme.ts::volumeScheme` (the one reader of an id's `{tag}-` prefix). These ARE the classifier —
  converting them would be circular.
- **Namespace / path mechanics (which string scheme, not what's allowed).** `navigate.ts` and `navigate-refusals.ts`
  (the on-network / on-MTP refusal sources + the `smb://` / `search-results://` drop-foreign-listings prefix +
  `validateMtpNavigation` path parse), `DualPaneExplorer.svelte` (synthetic `smb://` path/name synthesis + the
  network-mirror / copy-path-between-panes identity branches).
- **Display / view selection.** `VolumeBreadcrumb.svelte` (the "Network" / "Search results" labels + the
  network-disabled gate), `FilePane.svelte` (`paneViewKind` in the `{#if}` chain, sourced off `caps.kind`; the
  `isSearchResultsView` named derived; the `loadDirectory` skip for search-results panes).
- **Persistence / init mechanics.** `app-status-store.ts` (skip filesystem path-resolution for the virtual `network`
  volume on persist, and swap a stored `search-results://` path for a real folder at load — § "A snapshot never comes
  back"), `initialization.ts` (trust the stored `network` id at startup, no `resolvePathVolume`).
- **Kind-scoped toast wording (reads the record, then picks words).** `command-dispatch.ts` +
  `file-operation-commands.ts` (`caps.kind === 'search-results'` decides the WORDING after the capability decides the
  block).
- **Tests + debug.** `navigate.commit.test.ts` / `navigate.arms.test.ts` / `navigate.refusals.test.ts` and the other
  `*.test.*` fixtures, `routes/debug/DebugHistoryPanel.svelte`.

**Command-body factories read through `PaneAccess`.** The MCP/palette command bodies live in factories
(`clipboard-operations`, `file-operation-commands`, `pane-commands`) that take a `PaneAccess` (live-reference read API)
plus the dialog state. The component keeps one-line `export function` delegates so the `ExplorerAPI` surface is
unchanged. Read-only / delegating bodies move; functions that WRITE component navigation state (`switchPane`,
`swapPanes`, `setViewMode`, `navigate`, `setSort*`, `moveCursor`, `selectVolumeBy*`, `copyPathBetweenPanes`, the
`mirror*`/`restoreFocus` helpers) stay in the component — un-trapping that state is the explorer-store phase, not this
factoring. The `navigate(intent)` transaction itself lives in `navigate.ts` (the component builds its `NavigateDeps` and
wraps it as the `navigate` export). The MTP capability check lives in `navigate-refusals.ts` (`validateMtpNavigation`,
the synchronous refusal gate for the in-place path arm); its refusal strings are byte-pinned by
`navigate.refusals.test.ts`. `moveCursorByName*` moved into `pane-commands` even though it's called from
component-resident writers (`moveCursor`, `restoreCursorByFilename`); those callers reach back via `paneCommands.*`.

**`refreshPane` is the one refresh, and it forces.** ⌘R (`pane.refresh`) and the MCP `refresh` tool both land in
`pane-commands.ts::refreshPane()`. It routes on the view: a pane whose listing failed
(`getErrorState() === 'listing-failed'`, any kind, a share list's sign-in and refusal screens included) holds no listing
id, so there ⌘R re-navigates to the same path, as `ErrorPane`'s Try again does (the `unreachable` banner keeps its own
retry); everywhere else it calls `refreshListing(listingId, true)` and then `refreshView()`. The `true` matters —
unforced, the backend answers a watcher-backed listing straight out of the cache, which is honest on MTP and a lie on
SMB (another machine's writes never reached the watcher). The post-write top-ups (`transfer-pane-effects.ts`, the rename
flows, `NewFolderDialog`) stay unforced on purpose: they fire after every transfer, and a forced re-read of a 1k-entry
MTP folder costs ~17 s. Rationale lives with `refresh_listing` in `src-tauri/src/commands/file_system/listing.rs`.

Same-folder copies top up both pane listings: the focused source pane needs the duplicate's row for inline rename, even
when its watcher has not delivered the write. Cross-folder copies top up only the destination. A cancel that processed
no file tops up no source folder (`sourceUnchanged`): nothing left it, and a local re-read is a full listing (6 s at
200,000 entries, #1978). A move still tops up its destination.

**Explorer store (`explorer-state.svelte.ts`).** Module store owning the dual-pane navigation + UI-chrome state that
`DualPaneExplorer` used to trap in component closures: `focusedPane`, `leftPaneWidthPercent`, `railFocused`, and the two
tab-manager holders. State is module-private (A1): `createExplorerState()` closes over `$state` locals and exposes only
getters + one named mutator per field. There's no exported writable surface — callers can't assign a field, only call a
mutator (A2; the `cmdr/no-explorer-state-writes` lint rule makes this a hard wall — assigning to any property of the
store object outside `explorer-state.svelte.ts` is a lint error). `createExplorerState()` is factory-first for
testability; the module-level `explorerState` singleton is what the component binds, with `_resetForTesting()` for tests
that touch it.

The **writers** (A2 — exactly one mutator per field, all inside the store module):

- **`focusedPane`**: `setFocusedPane`
- **`leftPaneWidthPercent`**: `setLeftPaneWidthPercent`
- **`leftTabMgr`**: `setTabMgr('left', …)`
- **`rightTabMgr`**: `setTabMgr('right', …)`
- **`railFocused`**: `setRailFocused` (the Ask Cmdr rail's parallel focus flag — a third focus region alongside the
  `'left'|'right'` `focusedPane`, deliberately not folded into that union)

**Enforced by lint (`cmdr/no-explorer-state-writes`).** Assigning to any property of the store object outside
`explorer-state.svelte.ts` is a lint error (`explorerState.x = …`, compound assignment, `++`, and monkey-patching a
mutator like `explorerState.setFocusedPane = …`). The rule tracks the imported `explorerState` singleton and any
`createExplorerState()` instance. It does NOT police direct `$state` field writes (A1 already makes those inexpressible
from outside — nothing writable is exported) or mutator re-exports (an alias is still a named-mutator call, not a new
writer; forbidding it would false-positive on the read wrappers in `focused-pane-reads.ts`). The rule lives in
`apps/desktop/eslint-plugins/no-explorer-state-writes.js` with a colocated RuleTester test; the store file and test
files are exempt. This is the durable A2 guardrail — discipline that isn't enforced decays once the component wall is
down.

**A1/A2-vs-tab-manager scope boundary.** The private-state + one-mutator rules govern the store's **own** fields only.
The tab managers are _values the store holds_, not store fields: they keep their existing setter-based API
(`createTabManager`) and are mutated via the free functions in `tabs/tab-state-manager.svelte.ts` / `tab-operations`.
The store holds the holder reference and swaps it via `setTabMgr`; it never wraps tab-manager setters behind store
intents.

**Live-reference getters.** `getTabMgr(pane)` returns the live `$state<TabManager>` holder, never a copy or a
`$state.snapshot` — a `$derived` reading `getActiveTab(getTabMgr(p))` keeps tracking both when the holder is swapped and
when the held manager mutates in place. Returning a snapshot would silently sever reactivity at the seam (the same rule
`pane-access.ts` documents). What the store does NOT own: `cursorIndex`, selection, and listing UI state stay local to
`FilePane` (perf invariant P3).

**`FunctionKeyBar` reads the store, not props.** The F-key bar is mounted in `+page.svelte` (a sibling of
`DualPaneExplorer`, not a child), yet it derives its capability flags from `explorerState` directly: one
`activeTab = $derived(getActiveTab(getTabMgr(getFocusedPane())))` and
`caps = $derived(capabilitiesForPane(activeTab.volumeId, activeTab.path))`, then `canMkdir` / `canMkfile` /
`canRename` = `caps.canWrite` and `canSourceOps` = `caps.canBeSource` (capabilities, not a
`volumeId === 'search-results'` string compare). ❌ The PANE's row, never `capabilitiesFor`'s volume row: both routed
kinds are kind-from-path over a parent drive that is itself writable, so asking the volume id alone put New folder and
Rename up as enabled inside a `.git` snapshot and inside a read-only tar, and the press then hit `readOnlyRefusal`'s
alert. A zip keeps both, being the one archive format the managed edit flow writes. A store getter inside a `$derived`
is reactive across the component boundary, so there's no `onFocusedVolumeChange` callback or `+page.svelte` mirror
`$state` in the chain. Per-pane read only (P1): touch the focused pane's manager, never both. `canSourceOps` is derived
here rather than passed in as a prop, so a focused `network` pane disables the source buttons too (`canBeSource: false`)
instead of offering ops that no-op deep down.

**`FunctionKeyBar` dispatches `file.*` onto the bus.** Each button click calls a single
`onCommand?: (id: CommandId) => void` prop, wired in `+page.svelte` to `handleCommandExecute`. The button-to-command
mapping lives in a typed `fnKeyToCommand` map (F2/⇧F6 → `file.rename`, F3 → `file.view`, F4 → `file.edit`, F5 →
`file.copy`, F6 → `file.move`, ⇧F4 → `file.newFile`, F7 → `file.newFolder`, F8 → `file.delete`, ⇧F8 →
`file.deletePermanently`). The map is extracted to `function-key-commands.ts` so it's unit-testable
(`function-key-commands.test.ts` pins the 9 mappings); it's a typed constant (not inlined at the call site) so
`cmdr/no-raw-command-dispatch` stays satisfied.

**The F-bar chips read live effective shortcuts, not hardcoded F-keys.** Each visible button shows its command's
`getFirstShortcutReactive(id)` value, so rebinding `file.copy` to `⌘C` re-renders the F5 button's chip immediately — the
bar never lies about what the keys do. A command button's accessible name is its visible label, with no `aria-label`
(WCAG 2.5.3, label in name, which axe-core enforces from 4.14 as `label-content-name-mismatch`): the `<kbd>` is
`aria-hidden`, and the same live combo reaches a screen reader as `aria-keyshortcuts` via `toAriaKeyShortcut` ("F5" →
"Meta+C"). axe counts `aria-hidden` text as visible and joins sibling text with no space, so the F2 button reads as the
one word "F2Rename"; no `aria-label` can contain that, which is why the name comes from the content instead. That also
keeps the rule satisfied in every language by construction. When a command has no binding the chip renders nothing (the
button keeps its label and stays clickable; an empty `<kbd>` would read as broken). The chips keep the bar's quiet local
`<kbd>` styling rather than the boxed `ShortcutChip` pill — a boxed pill repeated 8× fights the flat bar; truthfulness
is the must, the chip look is the want.

**Each row shows the binding that belongs to IT, and the Shift row's chips all carry Shift.** Both rows are seven fixed
slots, F2…F8, composed from one `actions` record; `defaultRow` maps each through `getFirstShortcutReactive`, `shiftRow`
through `getFirstShiftShortcutReactive` (first effective binding matching `comboHasShift`,
`#lib/shortcuts/key-capture`). `file.rename` carries two bindings, `F2` and `⇧F6`, so plain-first put a dead `F2` in the
Shift row's F6 slot — a key that does nothing while Shift is down, printed twice in one row and out of F-key order (a
user reported it). ❌ There's deliberately no fallback to the unshifted binding when a command has no shifted one: in
that row a chip is a claim about Shift+<key>, and no chip beats a wrong one. Which slots carry a command on Shift is
still fixed (⇧F4 New file, ⇧F6 Rename, ⇧F8 Permanently); the four empty ones derive `⇧F<n>` from their POSITION (slot 0
is F2), so the row always spells one ⇧F2…⇧F8 ladder. Their `aria-label` names the bare key, which is what the
`noShiftAction` message ("{fnKey} (no shift action)") is worded around, and spares a screen reader a modifier glyph. The
bar names the row it shows in `data-row` (`plain` / `shift`), which is what a harness waits on: chip text follows the
user's bindings, the platform's Shift glyph, and the language, so the i18n capture's wait on a bare `F2` went stale the
day this ladder landed. Layout survives an absurd custom binding: the buttons are `flex: 1; min-width: 0` and the label
truncates before the chip, so a long combo can't push the bar past the window. Routing F-clicks through the bus means
they now get the dispatch preamble (`log.info` + `record_breadcrumb` breadcrumb + the `blockedByCapabilities` guard)
like every other entry path — a deliberate telemetry gain, not a behavior change. The buttons' visible `disabled` flags
(`canRename` / `canMkfile` / `canMkdir` / `canSourceOps`) win first: a disabled button can't be clicked, so the dispatch
capability guard never fires for an F-click (the guard's blocked set — `file.rename` / `file.newFile` / `file.newFolder`
— matches exactly the buttons the flags disable on a snapshot pane).

**Keydown handlers read their keys from the command registry.** `FilePane.handleKeyDown` runs before the document-level
dispatcher (it's a descendant, and dispatch is registered in the bubble phase), so a loose local match silently shadows
or doubles a real shortcut. Every handler here therefore resolves through `eventMatchesCommand` / `comboMatchesCommand`
(`#lib/shortcuts`) instead of testing `e.key` plus a modifier flag:

- `selection-keys.ts` — the pure `classifySelectionKey`, mapping a keypress to `selection.toggle` / `toggleAndDown` /
  `selectAll` / `deselectAll` / `invert`. Its arms all `stopPropagation()`, so each command runs exactly once (`⌘A` used
  to run twice, locally and centrally; invisible only because both did the same thing). `invert` defaults to `*`, which
  is whichever key types `*` on the user's layout, main row or numpad. The menu item carries no accelerator for the same
  reason `+` / `-` don't: a bare-key accelerator would eat `*` in every text field. Select all and invert leave out `..`
  AND the rows a listing overlay adds beside real files (a repo's `Browse snapshots`, `.git`'s category rows):
  `overlay-rows.ts` finds them by name, then confirms each by its reserved view icon id, one IPC lookup per press.
- `selection-dialog-keys.ts` — `+` / `-` → `selection.selectFiles` / `deselectFiles`, the same registry match.
- `handleOpenOrParentKey` — `nav.open` (`Enter`), `nav.browseInside` (`⌘↓` / `⌃PgDown`), `nav.openInDefaultApp` (`⇧⏎`),
  and `nav.parent` (`Backspace` / `⌘↑`). `⌘Backspace` needs no hand-written guard: it's `file.delete`'s combo, not
  `nav.parent`'s, so it falls through to the dispatcher and deletes.
- `cursor-nav-keys.ts` — one `isCursorKey` gate in front of the per-view math, covering all ten cursor commands (the
  fixed six plus Home/End/PageUp/PageDown), with `allowShift` for the extend-selection gesture, so no modifier superset
  moves the cursor.

`type-to-jump-keys.ts` deliberately stays hand-rolled: it matches a key CLASS (any printable character) rather than a
combo, and rejects ⌘/⌃/⌥, which is the property that matters. One exception: off macOS, AltGr (`isAltGraphHeld`) is
typing although Windows reports it as Ctrl+Alt, so Polish AltGr+A (`ą`) jumps and filters; only Super still bails. Full
contract and the why: `#lib/shortcuts/DETAILS.md` § "Local handlers resolve through the registry too".

**Selection-dialog keys dispatch onto the bus.** The `+` / `-` keypresses are classified by `selection-dialog-keys.ts`
and reach the bus through a typed `onCommand?: (commandId: CommandId) => void` prop chain: `FilePane` (the classifier at
`FilePane.svelte` emits `'selection.selectFiles'` / `'selection.deselectFiles'`) → `DualPaneExplorer` (same typed prop)
→ `+page.svelte`, wired to `handleCommandExecute`. The prop is `CommandId`-typed end to end, so
`cmdr/no-raw-command-dispatch` stays satisfied and a registry rename breaks compilation along the chain. See
`#lib/file-explorer/CLAUDE.md` § Selection for the dialog itself.

**Focused-pane reads for externals (`focused-pane-reads.ts`).** Consumers outside `DualPaneExplorer` that need the
focused pane's directory path, active-tab volume id, or "searchable folder" read them from the explorer store via
`getFocusedPanePath()` / `getFocusedPaneVolumeId()` / `getFocusedPaneSearchableFolder()` instead of through
`explorerRef` getters. Each is a live, reactive READ over store-owned tab state (the same
`getActiveTab(getTabMgr(getFocusedPane()))` chain `FunctionKeyBar` uses), per-pane only (P1), no snapshot. Today's
callers: the Go-to-path dialog, the Search dialog's `searchableFolder` prop, and `command-dispatch` (the
search-results-pane guard, copy-current-dir-path, Quick Look's volume gate). Anything that WRITES navigation
(`navigateToPath` / `moveCursor`) still threads the `ExplorerAPI` handle and reads the focused pane through it — those
write surfaces retire in a later phase, so the downloads helpers (`go-to-latest.ts`) stay fully on `explorerRef` for now
(their `getFocusedPane()` read only feeds the navigation write).

**Cross-pane drag.** `DualPaneExplorer.getFileAndPathUnderCursor()` answers the cursor entry's own `path`, ❌ never
`${currentPath}/${filename}`, so snapshot-pane drags carry real filesystem paths, not `search-results://sr-N/<name>`.

**Copy-path is the one arm that accepts `..`.** `pane-commands.ts::getPathToCopyUnderCursor()` returns the cursor
entry's path, or the pane's OWN directory when the cursor sits on the synthetic `..` row: copying a path from `..` in
`~/Downloads` yields `/Users/…/Downloads`, matching what you'd get by navigating up and pointing at that folder. It's a
separate function rather than a widening of `getFileAndPathUnderCursor()` because every other under-cursor arm (open,
rename, Get Info, Quick Look, tags, the cloud pair) must keep reading `..` as "no entry". Null when no row is under the
cursor at all, so the handler no-ops instead of copying a path nobody pointed at. Reading the pane path here is safe
from the `search-results://` hazard above: the `..` row only exists where `hasParent` holds, which a snapshot pane never
does.

**Copy-path and copy-filename read the selection through `selected-paths-read.ts` first.** It reads the selection
through `readPressedRows`, the same revision-checked, busy-folder-tolerant read F5/F6 uses. Rows that never settle (or
row state still settling at dispatch) answer `changed`, which the handler words itself; ❌ never the old indices re-read
against newer rows, which would name other files. The paths are the rows' own `path`, the same field the cursor getter
reads, so archive, S3, SFTP, and phone panes copy the same kind of path for N rows as for one. A search-results pane
resolves from its frozen snapshot instead (no listing, no shifting); the Servers list has no file selection worth
copying (its rows are servers) and copies the cursor row's path like any list.

**"Open terminal here" reads the cursor through a third getter**, `getCursorRowForTerminal()`, which returns the row's
name, path, and `isDirectory`. It needs `..` as a real answer (like copy-path) AND the folder flag (unlike either
existing getter), because it chooses between the folder under the cursor and the pane's own. The rules themselves are
pure and live in `#lib/open-terminal/terminal-target.ts`; this is only the read.

**A command that ACTS on the cursor row calls `refreshCursorEntry()`, ❌ never the plain `getCursorEntry()`.** The
displayed entry is fed by an `$effect` firing one `get_file_at` per cursor move or row change, so for a round trip after
either it still holds the old row. Displaying a stale row for a few milliseconds is fine; acting on one is not, and the
gap widens on a slow mount. Arrow-down then ⌥⌘T is an ordinary keyboard sequence, and it opened the previous row's
folder until `getCursorRowForTerminal()` was made async over the re-read. All three cursor getters
(`getFileAndPathUnderCursor`, `getPathToCopyUnderCursor`, `getCursorRowForTerminal`) re-read, so every
`withEntryUnderCursor` arm (F4, Show in Finder, Quick Look, Get Info, copy filename, the cloud pair) does too, and so do
F3, Space's folder count, select-same-kind, `⌃⏎`, and the F7 / ⇧F4 name pre-fills. `refreshCursorEntry()` skips the IPC
on a snapshot pane, whose mirror is synchronous. `getCursorEntry()` stays as it was for the display and mirror readers,
which want the cheap cached answer. The E2E spec (`test/e2e-playwright/open-terminal-here.spec.ts`) is what catches a
regression here: it drives a real cursor move, and no unit test can reach the race.

**The re-read is revision-checked too** (`selectionInfo.readCursorEntry` → `pressed-rows.ts::readCursorRow` →
`getSelectionEntries` with the pane's applied sequence). The cursor index belongs to the revision the pane applied, and
a watcher insert reaches the backend first, so a plain `get_file_at` on that row number names the NEIGHBOR for a few
milliseconds: F4 opened the wrong file in the editor. `readCursorRow` is `readPressedRows`'s loop minus the selection
(the cursor row whatever is selected), with the same wait, budget, and rows-still-settling toast; a refusal answers
`null`, which every caller already treats as "no row". Space's folder count makes ONE quiet attempt (`deadline: now`): a
retry would follow a cursor the user may have moved on since. The pre-fills stay quiet (`announce: false`). The display
feed's own `fetchEntry` stays unchecked: a stale footer for a frame is fine.

**The displayed entry follows the rows, not only the cursor index.** The feed's effect also tracks the pane's
`cacheGeneration` (`getRowRevision`), which every cold row-space swap bumps: quick filter, sort, hidden files, a new
listing. A swap often leaves the cursor INDEX alone while a different file lands under it (`backups` at row 1, then
`cla` filters it out and `CLAUDE.md` takes row 1), and tracking the index alone left the footer, Quick Look follow, and
MCP on the vanished row. Watcher diffs bump `softRefreshTick` instead and refetch the entry explicitly in
`listing-diff-sync.svelte.ts`.

**Self-drag identity (drop builds from app state, not the pasteboard).** `drag-drop-controller.svelte.ts::handleDrop`
consumes the self-drag identity recorded at drag start (`drag/drag-drop.ts::recordSelfDragIdentity`) instead of
resolving the pasteboard-derived paths, but only when `getIsDraggingFromSelf()` is true AND the recorded
`sourceVolumeId` is a registered backend-real volume (`consumableSelfDragIdentity`). This is what fixes the MTP
self-drag: a volume-relative listing path (`/photos/sunset.jpg`) round-trips through wry's drop event looking like a
local absolute path, so the resolver would mis-resolve it to local and the dialog would read 0 bytes. (Direct SMB isn't
in that class — its listing paths are absolute `/Volumes/…` mount paths — but it rides the same branch.) The recorded
identity carries the truth (source volume id + the paths the volume knows). External drops and search-results drags
(virtual id, real absolute paths) fall through to `resolveSourceVolumeId`. `FilePane` threads its `volumeId` as a prop
into `FullList` / `BriefList` so the drag-start sites can stamp the source volume onto the recorded identity. Full
architecture in `../drag/DETAILS.md` § "Self-drag identity".

**Dialog state lifecycle.** `dialog-state.svelte.ts` exposes one factory per `DualPaneExplorer`. Handlers like
`handleTransferError(error)` accept the typed `WriteOperationError` from the backend `write-error` event; the dialog
renders the copy on the FE from that typed error (`transfer-error-messages.ts`). The factory pattern keeps the giant
component testable: pass deps in, get back a struct of state + handlers.

That factory is a composition root over its siblings, and the split carries the safety argument of § "Birth context"
below rather than merely spreading lines:

- `dialog-props.ts`: the prop shape of every dialog plus `DialogStateDeps`. Types only, so the runtime modules can name
  each other's data without importing each other's behavior.
- `transfer-pane-effects.ts`: everything a settled transfer does to the panes, all of it reading birth context. The one
  module that can touch a pane, and the one an adopted view is built without.
- `adopted-operation.svelte.ts`: the progress dialog's adopted arm, owning that slot and its four outcomes.
- `unlock-flow.svelte.ts`: the password prompt and its `transfer` / `browse` modes, for an archive (stored unchecked,
  closes at once) or a restic repo (checked with the prompt up, cancelable mid-check).
- `background-operations.svelte.ts`: operations with NO progress dialog, started there (F2 in a setup dialog) or sent
  there (Queue). Holds their birth context privately and watches each for the one stop nobody else asks about.
- `file-operations/extract-starts.ts`: which operations one confirm starts (an extract is one per archive), and the
  start of several with one toast. `file-operations/extractable-rows.ts` decides which picked rows those are, asking
  which of the archive-named ones are folders under the selection's own revision. Why:
  `#lib/file-operations/transfer/DETAILS.md` § "Extract mode".
- `transfer-op-label.ts`: the log-line label for an operation type, shared by the two families.
- `confirm-dialogs.svelte.ts`: the transfer and delete confirmations, and the birth context their answers start from. It
  gets the birth start as a function, ❌ never the slot.
- `transfer-error-dialog.svelte.ts`: the error dialog, and what each of its buttons starts. `restart-props.ts` says what
  a second start of the same operation may carry over.
- `completion-announcer.ts`: the log line and the toasts a finished operation leaves. `ask-finder-starts.ts` is what the
  refused trash's toast starts.
- `new-item-dialogs.svelte.ts`: the New folder and New file dialogs, and where the cursor lands after.
- `programmatic-confirm.ts`: the MCP `dialog_confirm`, owning the transfer, delete, and naming dialogs' registered
  confirms. `rename-tool-commit.ts` is its rename half, through `pane-commands.ts`, since the editor belongs to a pane.
- `confirmation-skip.ts`: which copy, move, and trash confirmations the "Skip confirmation" setting leaves out, and the
  answer a skipped one gives.
- `trash-preference.ts`: "Use the trash" off turns every delete confirmation permanent, applied before the skip
  (`#lib/file-operations/delete/DETAILS.md` § "The trash turned off in Settings").

`dialog-state.svelte.ts` keeps birth context, the alert, and the cross-cutting queries (`anyDialogOpen`,
`isConfirmationDialogOpen`, `dismissAllAfterDialogFailure`). It hands a sub-factory's state on through a getter of its
own; ❌ never spread one that has getters, or its value is read once and frozen.

**An MCP `dialog_confirm` on the transfer or delete dialog presses the dialog's own confirm**, ❌ never a payload built
from `transferDialogProps` / `deleteDialogProps`. The mounted `TransferDialog` registers its `handleConfirm` through
`registerTransferConfirmer`, and `confirmOpenDialog` calls it with the mapped conflict policy; `DeleteDialog` does the
same through `registerDeleteConfirmer`, so the press carries the scan preview and the mode the trash switch shows now,
and a trash the walk just turned into a delete is handed back as it is for a person (all in `programmatic-confirm.ts`,
pinned by `programmatic-confirm.test.ts` and
`../../file-operations/delete/DeleteDialog.programmatic-confirm.svelte.test.ts`). The props hold what the dialog OPENED
with; the dialog holds what it will actually send (the edited path, the picked volume, the scan preview). For a compress
the two differ from the first frame: the box names `<folder>/<name>.zip` and the props only the folder, which the
backend's `ensure_zip_writable` refuses as a read-only destination. A confirm that lands mid-startup waits for the scan
start like a person's fast Enter does; it does not wait for the conflict-name listing, so it stays inside the MCP ack
budget. Pinned by `dialog-state.transfer-confirm.svelte.test.ts`. The press carries the MCP round-trip id
(`ConfirmOptions.mcpRequestId`) into `onConfirm` / `onConfirmInBackground`, and `dialog-state` puts it on the birth
props, so the START answers the agent with the operation's id; the press itself resolves `pressed` / `notStarted`
(`ConfirmPress`), and only a press that started nothing answers from here.

`handleTransferConfirm` takes no scan flag: the progress dialog doesn't wait for a `TransferDialog` preview, because the
backend registers the operation at confirm and its own task waits for the preview it claimed
(`crates/cmdr-operations/DETAILS.md` § "The scan-wait"). What the handler MUST keep threading is `previewId`, and the
archive-password retry MUST keep clearing it: that retry is a new operation, a preview accepts exactly one claimant, so
a carried-over id would silently downgrade to a full re-walk.

### Skipping a confirmation

The `fileOperations.skipConfirmation` setting (default off) starts a copy, move, or trash without its dialog. The skip
is decided in ONE place: `dialog-state`'s `showTransfer` / `showDeleteConfirmation`, which every entry point already
funnels through (F5/F6/F8, the F-key bar, the palette, the menus, drag and drop), AFTER each one's own guards ran.

- **A skipped dialog answers through its own confirm handler** (`handleTransferConfirm` / `handleDeleteConfirm`), with
  what it would have preselected: the prefilled destination (volume-relative, like the path box), "Ask for each" on
  conflicts, and no scan preview (the backend walks the sources itself, as for paste). So birth context, the selection
  snapshot, and the operation gate behave exactly as after a click.
- **The dialog still shows whenever it's the only place something gets seen or decided**: any permanent delete, a cloud
  folder that may turn a trash into a delete mid-scan, compress, rename mode, a destination its path check refuses, S3
  on either side (the cost line), and anything a person didn't start. The list and the why live in
  `confirmation-skip.ts`'s module doc; pinned by `confirmation-skip.test.ts` and
  `dialog-state.confirmation-skip.svelte.test.ts`.
- **A drop into a folder nobody can vouch for shows its dialog**, which says a missing one will be created. An inactive
  tab has no watcher, so it can name a folder renamed or trashed long ago, and a skipped dialog would have the engine
  create it again. `../drag/drop-transfer.ts` probes while the drop still waits (`mayCreateUnseen`, only with
  confirmations skipped) and hands `showTransfer` a `confirmDestination`. "Couldn't tell" (a slow mount, a dropped
  connection) asks too, since a move there could create the folder unseen. So does a drop on a folder the drag's label
  didn't name (`../drag/DETAILS.md` § "The label's promise"). An Enter or F2 typed during that wait is dropped, or it
  would confirm the dialog unread. F5/F6 don't probe: they aim at a folder a pane is showing, which
  `listing/deleted-dir-poll.ts` walks away from within seconds, so only that gap is open there. Paste has the same gap,
  with no dialog at all. Pinned by `../drag/drop-transfer.skip-confirmation.svelte.test.ts`.
- **Only `initiator: 'user'` skips, and it fails closed.** `initiator` is required from the `file.*` command payloads
  down to the dialog props. Only the command handlers read an absent payload as a person (`PRESSED_BY_A_PERSON` in
  `file-handlers.ts`), so a new entry point that names nobody is a compile error, and an untyped payload still gets the
  dialog. Why no `?? 'user'` lower down: it would make any untagged dispatch a person. Paste, Duplicate, and drag state
  `user` at their own call sites, and the rename-as-move handoff carries the editor's. An approved proposal never comes
  through here: it runs in Rust (`crates/cmdr-agent/src/suggestion_answers/bridge`), recording its own
  `Initiator::Agent`.
- **Accepted gap**: a destination that refuses writes (read-only folder, no permission) is a red notice in the dialog,
  found by an async probe. A skipped transfer meets the backend's typed refusal in the error dialog instead, which says
  the same thing one step later. Read-only VOLUMES are refused before any of this by the entry guard.

### The Duplicate command

`duplicate-command.ts::duplicateInPlace` is the whole body of `file.duplicate` (⌘D, the palette, the right-click menu,
and the File menu). It copies the focused pane's selection, or the item under its cursor when nothing is selected, into
the folder that pane is already showing, and the backend gives each copy a free ` (N)` name.

- **It builds on the F5 builders**, handing `buildTransferPropsFromSelection` / `FromCursor` a `TransferContext` whose
  `sourcePath` and `destPath` are the same folder. That one substitution is the entire difference from F5.
- **It skips the confirmation dialog** and calls `dialogs.startTransferProgress` directly, the way paste does: there is
  no destination to pick and no conflict to answer, since a self-collision resolves before the conflict machinery is
  consulted (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Self-collision (duplicating in place)").
- **It sets `direction` and `sourcePaneSide` to the FOCUSED pane**, not to the props the builders return: those name the
  other pane, which is right for a transfer across the panes and wrong for one that lands where it came from. The
  settled tail then refreshes the pane the copy appeared in and clears the selection it consumed.
- **`duplicateFollowUp: 'nothing'`** — no rename editor. `#lib/file-operations/transfer/DETAILS.md` § "Only paste and F5
  end a duplicate in the rename editor".
- **The shared destination guard runs against the pane's own folder**, so a read-only volume gets the same alert F5
  gives it. A search-results pane gets the same "not a folder" refusal, and the native context menu omits Duplicate
  there outright (`crates/cmdr-menu/src/context/file.rs`, `restrict_destination_actions`): a duplicate of snapshot rows
  would have to land in each row's own real folder, which one transfer can't express.

**Decision: no F-key bar button.** The bar's ten slots are full, and Duplicate is an F-key idiom in neither Finder nor
Total Commander. It's reachable by ⌘D, the palette, the right-click menu, and the File menu.

`handleTransferConfirm` carries an explicit `destinationName` through birth context and suppresses the naming tail when
the user already supplied it. Contract: `../../file-operations/transfer/DETAILS.md` § "Single-item destinations".

### Naming a duplicate

A transfer that duplicated ONE item in the folder it already lived in can end by opening the inline rename editor on the
copy. `handleTransferComplete` runs that tail last and unawaited, through `duplicate-rename.ts`, and only there: a
cancel and a failure reach their own handlers, so "a duplicate that didn't complete gets no editor" needs no check. A
progress dialog kept open on its done state (`{ keptOpen: true }`) runs the pane tail at once but holds the editor until
`handleTransferDoneClosed`, so it never opens under the modal (`#lib/file-operations/transfer/DETAILS.md` § "The done
state"). The adopted arm has its own `handleAdoptedDoneClosed`, with no pane work either way.

Three things hold it together:

- **The trigger decides, and has to say so.** `duplicateFollowUp` is a required field on the dispatch config, because
  every gesture that duplicates dispatches the same operation. Who answers what, and why paste and F5 differ from drag
  and the Duplicate command: `#lib/file-operations/transfer/DETAILS.md` § "Only paste and F5 end a duplicate in the
  rename editor".
- **The operation id is read while the progress dialog still owns it.** The dialog releases the foreground slot as it
  unmounts, a few lines further down `handleTransferComplete`, and the journal read needs that id. Same handover shape
  as `handleTransferError`'s failure id.
- **The journal read waits for `write-settled`, and reading it on the terminal event does not work.** Every single-item
  duplicate has an EMPTY journal page at complete time; the mechanism is `crates/cmdr-operation-log/DETAILS.md` § "Why a
  reader waits for `write-settled`". The tail waits through `whenOperationSettled(id)`
  (`#lib/file-operations/settled-operations.ts`), which answers immediately for the common case where the settle already
  landed. `duplicate-rename.test.ts` pins the ordering so a move back to the terminal event fails loudly instead of
  silently never opening an editor.
- **The new name is read out of the operation journal, never recomputed.** No terminal event carries it:
  `WriteCompleteEvent` and `WriteSettledEvent` are counts and ids, and `WriteProgressEvent.currentFile` is a mid-flight
  filename with no promise of being the last. `getOperationLogDetail(id, 1, 0)` gives the resolved `destPath`, and the
  top-level name is its first segment below the destination — which is also what makes a duplicated FOLDER work, since
  its rows are the leaves inside it. An absent, skipped, or unreadable row means no editor, never an error and never a
  retry loop.

Activation itself is the `paste-clipboard-as-file` pattern: `moveCursorToNewFolder` arms the pending cursor name, then
`startRename({ suppressExtensionWarning: true, expectedName })` refuses to open on anything but the new item.
`rename/DETAILS.md` § "Programmatic activation".

### Birth context

The progress dialog can show an operation this window never started (Show, on a queue row:
`#lib/file-operations/queue/DETAILS.md` § Show). That splits what used to be one thing into three: **what the operation
did** belongs to its session, **what a pane should do about it** belongs to the view and is bound to the moment the
operation was born, and **what the dialog draws** is chrome either can supply.

**Two slots, and they live in separate MODULES on purpose.** `dialog-state.svelte.ts` owns `transferProgressProps`,
birth context: the paths, the pane side, the per-type counts, the dispatch input. `adopted-operation.svelte.ts` owns its
own `$state` for an operation this window is only watching: an id, a type, two paths, and `reverses` off the registry
row (set only when the adopted operation IS a reversal, and the one thing that lets the dialog title itself by what the
undo DOES rather than by the `move` / `delete` it runs as: `#lib/file-operations/DETAILS.md` § "The running reversal is
named from the SAME variant"). That factory is handed a read-only `hasBirthContext()` and nothing else, so an adoption
cannot overwrite a live birth context — not by convention, but for want of a binding to write it with. That is the one
hazard in this feature: `handleTransferError`'s archive branch takes the progress dialog down while keeping
`transferProgressProps` alive, and the password submit re-dispatches from it when the user types the password. A guard
that tested `showTransferProgressDialog` would find "no dialog shown" and let an adoption land on those props, and the
submit would then copy the ADOPTED operation's sources to the ADOPTED operation's destination — a wrong write, out of a
correct-looking guard. With two slots the question doesn't arise, and the occupancy test is "either slot full, or any
dialog open", which also covers the invisible case.

**Only a PERSON's submit re-dispatches.** The prompt has two answers that store a password, and they part company right
here. `handleSubmit` (someone typing into the dialog) re-dispatches the parked copy. `supplyStoredPassword` (the MCP
`unlock` tool, routed in through `confirmOpenDialog('archive-password')`) ❌ **must never** call
`redispatchBirthOperation`: it settles the transfer and the agent runs `copy` / `move` again, so extraction reaches disk
through the same confirmation and token gate as every other write instead of falling out of an unlock. It also dodges
the stale-context hazard below, since a fresh `copy` reads current pane state rather than context captured before the
prompt. Browse mode has no such split: re-listing is a read, so both answers retry. "Open with" on a file in a locked
archive borrows browse mode too (`promptUnlock`, `../open-with-copy-bridge.ts`), so an agent's answer there launches the
app the person picked; the launch writes only a temp copy. Whole contract, including why the parked operation is already
settled: `crates/cmdr-tools/src/actions/DETAILS.md` § "Answering the password prompt". Raising or clearing the prompt
also mirrors it to the backend (`notifyArchivePasswordPrompt` / `-Dismissed`), which is what lets `cmdr://state` name
the archive at all; ❌ the password is never part of that mirror.

**The unlock flow can't aim the re-dispatch either.** `unlock-flow.svelte.ts` owns the prompt and both its modes but
holds no reference to birth context: it asks `hasBirthContext()` and then calls `redispatchBirthOperation()` or
`settleBirthOperation()`, neither of which takes an argument. So "the retry re-runs the operation the user unlocked" is
a property of the wiring, not of the flow behaving itself. What the re-dispatch MUST keep doing is clearing `previewId`
(a preview accepts exactly one claimant, so a carried-over id silently downgrades the retry to a full re-walk); that
lives in `dialog-state.svelte.ts`'s `redispatchBirthOperation`.

**A background job keeps its birth context out of the slot.** `background-operations.svelte.ts` holds the props of every
operation running with no progress dialog, so a background start never occupies the slot and the next F5 opens at once.
The slot is BORROWED only for that job's archive-password prompt (the submit re-dispatches from it, back into the
background because `startInBackground` rides on the props), and only when it's free: a slot held by a foreground
operation is never overwritten, which is the same wrong-write hazard as above. The prompt waits for that
(`when-dialogs-clear.svelte.ts`), as it waits for any other dialog on screen. Whole flow:
`#lib/file-operations/transfer/DETAILS.md` § "Starting in the background".

**A refusal is the honest answer to an occupied slot**, and it is a toast in the main window rather than silence: the
listener focuses this window whatever the verdict, because a refusal behind the queue window reads as a dead button.
**Birth is the one thing that wins over adoption**: the three dispatch paths hand an adopted operation back to the queue
before showing their own, since the started dialog renders from the other slot. `DialogManager` renders the two arms as
ONE `{#if}` / `{:else if}` chain, which is what makes "two progress dialogs stacked over a user's transfer" unreachable
rather than a convention held here; keep it a chain. It resolves to the ADOPTED arm, though, so the handoff is still
what lets a newly started dialog appear at all. Pinned by `DialogManager.svelte.test.ts`.

**An adopted view's outcome handlers touch no pane.** `handleAdoptedComplete` / `-Cancelled` / `-Error` / `-Queue` are
separate callbacks in a separate module, not a flag on the started ones. Every pane effect a settled transfer runs lives
in `transfer-pane-effects.ts` — refresh, selection clear, snapshot drop, post-cancel re-select, all of them reading
birth context — and `createAdoptedOperation` is built WITHOUT it, so the pane work is not reachable from an adopted
outcome. It would have nothing to reach it with either: no `sourcePaneSide` to pick a pane, no `fileCount` /
`folderCount` to name what moved. The completion toast still reports the counts (those are facts about the OPERATION,
from the completion event) and falls back to the file count instead of the per-type split. A failure still opens the
error dialog with the same handover, because the reason is worth reading wherever the operation started.

**The axis is FRESH versus STALE context, not adopted versus started.** `handleUnlockSubmit` starts a NEW operation from
context captured before the prompt went up and re-snapshots the source pane's selection against wherever that pane is
NOW; a plain transfer whose source pane navigated away mid-copy is the same shape. So `clearSourcePaneAfterTransfer` and
`adjustSelectionAfterCancel` ask `sourcePaneStillShowsBirthFolder()` first — the pane's current folder against the one
the operation was born in. Refreshing a listing is harmless whatever the answer and still happens; changing a selection
the user made somewhere else is not.

**The source pane is named, and may be nobody.** `TransferDialogPropsData.direction` is where the transfer lands, and
the source defaults to the pane across from it. A drop breaks that guess twice: inside one pane both sides are the same
pane, and files from another app come from no pane. So a drop sets `sourcePaneSide` itself (`null` for the latter), and
every reader asks `sourcePaneSideOf(props)`. Guessing took the selection of a pane showing the same folder that had
nothing to do with the drop. Listing top-ups go by `direction` instead: refreshing one pane too many is harmless.

A snapshot pane is outside this rule rather than an exception to it: its `search-results://<id>` can never equal an
operation's `sourceFolderPath`, so neither selection tail ever runs there. Its selection is kept honest by the entries
array instead, `snapshot-selection-sync.svelte.ts` above. Two consequences, both deliberate:

- **A PARTIAL delete leaves the survivors selected**, where a normal pane clears the selection outright. What the rows
  mean differs: `clearSourcePaneAfterTransfer` clears indices that no longer describe anything, while the remap has
  already dropped every row the operation took, so what is left is exactly the rows the user picked that are still there
  (a permission-denied one, say). Leaving them selected is a retry, and it can't act on a file nobody chose. ❌ Don't
  "fix" the divergence by threading the pane's own path into birth context: that trades a useful state for a matching
  one. Pinned in `snapshot-selection-sync.svelte.test.ts`.
- **No operation snapshot is recorded at all.** `entries-snapshot::fetchSelectedNames` returns early when the pane has
  no listing id, ahead of its `'all'` short-circuit, so there is nothing for the never-running
  `clearOperationSnapshot()` to leave behind.

**❌ No dialog handler purges a search snapshot, in either family.** A dialog holds what the operation was ASKED to do,
and the purge needs what it DID; a snapshot also outlives every pane and dialog, in every window. So it is a
window-level subscription to the per-path `write-source-items-done` stream, `#lib/search/snapshot-purge.ts`, and an
adopted view's snapshots stay correct without the view knowing anything. Why that stream and not `directory-diff` or a
fatter completion event: `#lib/search/DETAILS.md` § "Cross-snapshot purge". Both families are pinned against reaching
for the store in `dialog-state.foreground.svelte.test.ts`.

**A dialog that throws during render must never wedge input.** Every dialog renders inside one `DialogBoundary`
(`#lib/ui/boundary/DialogBoundary.svelte`) in `DialogManager.svelte`. Opening a dialog sets its `show*` flag BEFORE
anything renders, and `isConfirmationDialogOpen()` suppresses the pane's keyboard while that flag is true, so a dialog
that throws mid-render leaves the user with no keys and nothing on screen to escape from. (Lived case: a doubly-mounted
NAS put two volumes carrying one id into the transfer dialog's destination `{#each}`; Svelte threw `each_key_duplicate`
during the flush and F6 killed the keyboard.) So the boundary's `onClose` is `dialogs.dismissAllAfterDialogFailure()`,
which clears EVERY `show*` flag (wider than `closeConfirmationDialog`) and refocuses the pane. The boundary itself
reports, toasts, and re-arms on the next tick (capped), which is what lets the next dialog open at all; the shared
mechanics, and why the boundary must sit above every `{#if}` it guards, are in `apps/desktop/src/DETAILS.md` § "Error
boundaries". Pinned by `DialogManager.svelte.test.ts` (the boundary catches, through the real component) and
`dialog-state.render-failure.svelte.test.ts` (the keyboard is un-suppressed and every dialog is cleared).

**Each pane sits in its own `PaneBoundary`**, wrapped around the per-tab `{#key}` in `DualPaneExplorer`'s `paneBlock`. A
pane that throws shows "This pane hit a problem" with Reload; the other pane, the tab bar, and every dialog keep
working, and switching tabs re-arms it (`resetKey` is the active tab id). Same section of `apps/desktop/src/DETAILS.md`.

**Live disk space.** `FilePane` registers each pane independently with the backend space poller (`watchVolumeSpace`
keyed by pane ID). Two panes on the same volume have independent registrations; one navigating away doesn't unwatch the
other. See parent § "Live disk space". **Disk images (`.dmg`) are excluded from the watch** (mount and volume-change
sites), and `onVolumeSpaceChanged` ignores them too: a disk image has no meaningful free space, so polling it would leak
its free/total figure into the bottom bar and `SelectionInfo`. Don't drop these guards when refactoring the
registration.

**MCP surface.** `FilePane` mirrors `{ buffer, indicatorVisible, indicatorStale, lastMatchedName }` into the synced
`PaneState.typeToJump` whenever the buffer or indicator is live, so MCP-driven E2E can assert without DOM poking. See
`crates/cmdr-ui-state/DETAILS.md` § State stores.

A mount that didn't go through reaches `cmdr://state` as `PaneState.mountError` (`{ share, reason, message }`: the typed
`MountError` tag beside the sentence the pane shows, which is in the UI's language), the `refused` state and the sign-in
state an auth-class failure routes to alike: `share-mount.svelte.ts::mountErrorInfo`, carried by the share list's
standard push (`pane-mcp-sync.svelte.ts`'s `getMountError`), which `share-list-pane.svelte.ts` re-runs when it changes,
the clear included. Without it a failed mount is invisible: the pane's `files` still describe the share list the view
replaced, so a reader sees a pane that simply didn't move. The same push names each share row with its description as a
`comment="…"` token, so an agent reads what the Description column shows.

**The `navigate()` transaction (`navigate.ts`).** Every coordinator-level pane navigation goes through one
`navigate(intent, deps)` entry. `DualPaneExplorer` builds the `NavigateDeps` (store getters/mutators + the FilePane
handle + the persistence trigger + the side-keyed token map) and wraps `navigate()` as its `navigate` export; the bus,
the MCP adapter, the four external write-callers, and the FilePane render-prop shims all call it. It sits ON TOP of the
FilePane listing primitives (`navigateToPath` / `navigateToParent`); listing mechanics stay pane-owned. The only caller
of `setPaneVolumeId` / `setPanePath` / `setPaneHistory` is `navigate()`'s internal `commit`. Which server a pane shows
lives in its path alone (`smb://<server>`), so no history entry carries a host beside it.

The transaction is split across four files for length, with no import cycle: `navigate-commit.ts` holds the contract
types, `commit`, and token minting, which `navigate.ts` and `navigate-return.ts` both import instead of each other;
`navigate-refusals.ts` holds the synchronous refusals; `navigate-return.ts` holds the `{ returnTo }` arm and the
return-point bookkeeping. `navigate.ts` re-exports the names callers use, so they import from it alone.

- **`Location` is navigation's currency; resolution happens at the edge.** A bare path becomes a `Location`
  (`{ volumeId, path }`) at exactly four edges — ⌘G "Go to path", MCP `nav_to_path`, search-result activation (dialog
  "Go to file" + a search-results row + snapshot reveal), downloads reveal (⌘J) — each via
  `navigation/resolve-location.ts`, before `navigate()` is called. `navigate()` itself never resolves a volume; it
  receives a fully-formed destination. An unresolvable path is a friendly toast (shared `resolveLocationOrToast`) or a
  typed MCP `ok: false`, never a wrong-volume listing. The canonical description of the shapes + edges lives in
  `navigate.ts`'s module doc.
- **Intent arms.** `{ goTo }` self-routes: same volume as the pane → the in-place arm, a different volume → the switch
  arm. `{ selectVolume }` is the deliberate volume-(re)select intent and ALWAYS takes the switch arm (its callers — the
  cancel walk-up, retry, `selectVolumeByIndex` — pass the CURRENT volume id on purpose).
  `{ history: 'back' | 'forward' | 'parent' }` walks the stack (`parent` delegates to `FilePane.navigateToParent`);
  `{ snapshot: id }` opens `search-results://<id>` through the volume-switch machinery; `{ returnTo }` hands the pane
  back after a cancelled load (§ "Escape during a load"). The pinned-tab fork (L7) lives in ONE place per arm:
  `commitPathFromListing` for the in-place landing, `commitVolumeSwitch` for the switch.
- **Per-arm optimism (P4).** The switch arm commits volumeId + path + history SYNCHRONOUSLY (truly optimistic). The
  in-place arm does NOT commit on call — it drives the FilePane primitive, and the commit lands when the listing
  completes and `onPathChange` re-enters `commitPathFromListing`. Don't "upgrade" the in-place arm to an immediate
  commit (it'd change when the breadcrumb updates relative to the listing).
- **`settled` resolve point, per arm.** In-place arm: resolves on `listing-complete` (the FilePane promise). Switch arm:
  resolves immediately (the optimistic commit is synchronous; the listing loads afterward) — callers that move the
  cursor after (`navigate-and-select`, `revealSearchResultInPane`) bridge the gap via `moveCursor`'s internal
  `whenLoadSettles`. History / edge flows: match the primitive they drive.
- **`NavigateResult` (L12).** `{ status: 'started', settled }` or `{ status: 'refused', reason }`. The refusal `message`
  strings (on-network, smb-path-unsupported, snapshot-path-unsupported, MTP-mismatch, on-MTP-volume, pane-unavailable)
  are EXACT contract — the MCP adapter forwards them verbatim as the `mcp-response` error; `navigate.refusals.test.ts` +
  the handler suite pin them byte-for-byte.
- **A share's `smb://<server>/<share>` is refused (`smb-path-unsupported`); the Servers list and a share list aren't.**
  `resolve_location` maps EVERY `smb://` path onto the `network` volume, where `smb://` (the Servers list) and
  `smb://<server>` (a share list) are places and a share is mounted, never navigated to
  (`navigate-refusals.ts::shareListNavigationRefusal`, asked by `navigateToLocation`). On the `network` volume, the
  in-place arm lists a share list, lands the Servers list through the switch arm, and refuses anything else
  (`on-network-volume`). A share's path used to take the switch arm and report success from the host list. A mounted
  share is its own volume (`select_volume` by stable volume id, or by a unique legacy name).
- **A `search-results://` path in a `{ goTo }` is refused (`snapshot-path-unsupported`).** Only the `{ snapshot }` arm
  may open a result set: it routes through the volume-change machinery that claims the snapshot's refcount, so a path
  arriving any other way would leave a pane holding an id nothing keeps alive. The refusal is the frontend's own answer
  rather than a platform accident — macOS's `resolve_location` already fails the shape (`statfs` on a non-path), but
  Linux's longest-prefix mount match hands it back as the ROOT volume, which a pane would then try to list. Go to path
  refuses the same shape one layer earlier (`#lib/go-to-path/DETAILS.md` § The scheme intercept).
- **Token model (the staleness mechanism).** A per-pane `txToken` (caller-owned `Map`), minted by every `navigate()` arm
  that starts a navigation, does two jobs. It carries the same-token self-re-entry rule: a parent-nav / walk-up
  completion re-entering via `onPathChange` carries the SAME token and so commits (not dropped). And it's the per-pane
  half of the background `determineNavigationPath` correction's gate: the correction drops once its pane minted a newer
  token or left the switch's target, so it can't supersede a navigation that followed the switch. A single GLOBAL
  `correctionGen` (the old `volumeChangeGeneration`, shared by both panes) is the other half. The drop-foreign-listings
  policy (next note) is what drops a genuinely stale listing.

**A tab never holds a path its volume row's root doesn't hold** (`navigate.ts::homedOnItsRow`). One volume can be
reached at a path its row doesn't name: a share mounted twice on macOS (`/Volumes/testshare-1`) carries the share's id
while the row reads the shortest root, and on Windows a folder mount once did (#1385, whose backend half is
`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Windows: a volume per drive"). In place, that listing landed and
`commitPathFromListing` dropped it as foreign, so the pane showed the new folder while its tab held the old one;
committed as the pair, every operation read the path against the row's root and aimed a copy at the wrong folder
(`toVolumeRelativePath`, and the backend's `anchor_at_root` hanging a POSIX path off the root). So a `{ goTo }` whose OS
path is off its OS-path volume's row goes on the listed volume holding it (`volume-holding.ts`: the boot disk reaches
the second mount as a folder), and stays as asked only when its volume has no row (a share nobody mapped) or no listed
root holds it; a server's or a phone's mismatched pair is left to the refusals. A row's alias roots
(`VolumeInfo.aliasRoots`, the backend's other spellings of its root) hold paths too: a path below one goes on that row,
rebased onto its root, even when the boot disk's root holds it as text, so `/Volumes/testshare-1/x` opens as
`/Volumes/testshare/x` on the share's own backend (#1391). Two backstops stay: the in-place arm hands an off-root path
to the switch arm (a no-row volume), and a dropped landing the FilePane is SHOWING on the tab's own volume
(`sendBackFromForeignLanding`) sends the pane back to its tab's folder. ❌ Never a send-back while the FilePane still
shows another volume: in the stale-listing-after-volume-switch race its props haven't caught up, and the switch's own
load brings it to the tab. ❌ Both backstops act on an OS-path root only (`onPaneRoot`): a phone keeps two spellings of
one folder, and Enter on a folder row lands on its inner path (`/Documents` under `mtp://…/65537`), which
`isPathOnVolume` calls foreign. A send-back there undid every Enter on a phone (`mtp-rename.spec.ts`, Linux E2E on PR
#1389).

**Don't add `cd`-style heuristics in `commitPathFromListing`.** Stale `onPathChange` from a slow listing is dropped by
the drop-foreign-listings policy in `navigate.ts::commitPathFromListing` (`smb://` prefix for `network`,
`search-results://` prefix for snapshots, `isPathOnVolume` for everything else). Adding a new virtual-volume namespace?
Extend the explicit prefix branch. See parent § "Gotchas".

**A landed listing can re-spell the pane's path in place (`adoptStoredSpelling`).** A pane that navigated by a spelling
its volume doesn't store (a typed or restored path, or a pane carried over from the macOS kernel mount onto a direct SMB
connection, which matches names byte-for-byte) lands on the stored one: `listing-complete` carries `storedPath`, and
after an upgrade `listing-respelled` does (backend: `crates/cmdr-listing/DETAILS.md` § "A pane path the volume stores
another way"). `FilePane.adoptStoredPath` sets `currentPath` and calls up to `navigate.ts::adoptStoredSpelling`, which
rewrites the tab path and the CURRENT history entry (`{ respellFrom }`) in the same tick, when the tab still holds the
old spelling. **Why in place, not a push:** it's the same folder, so a push would leave a Back step to its other
spelling, and on a pinned tab `commitPathFromListing` would fork a new tab for it. An in-place arm whose tab hasn't
committed yet makes the rewrite a no-op, and its `commitPathFromListing` lands the stored spelling itself. Favorites
keep the user's own spelling.

**The listing loader (pane-local generation guard).** `listing-loader.ts::createListingLoader` owns the streaming
directory-load pipeline for one pane. Every `loadDirectory` captures its identity as `{ listingId, generation }` and
bumps a per-pane `loadGeneration` (its ONLY two bump sites are `loadDirectory` and `adoptListing`, both loader-private);
each of the six streaming listeners checks `isEventForCurrentLoad(payload.listingId, captured, loadGeneration)`
(`listing-token.ts`) at its SYNCHRONOUS entry. So once a newer load (or a pane swap's `adoptListing`) advances the
generation, the older load's still-registered listeners no-op — even before their `unlisten*` fires. This is the
pane-local drop-foreign-listings guard, DISTINCT from `navigate.ts`'s coordinator-level policy above (that one drops a
stale `onPathChange`; this one drops the stale listing's streaming events). Two async tails run UNGUARDED and MUST stay
that way (a faithful move, behavior-locked by `listing-loader.test.ts`): the `pathExistsChecked` continuation in
`listing-error-outcome.ts` (what a failed listing turns into) and `handleListingComplete`'s post-`await findFileIndex`
cursor write. Boundary: the pane's lifecycle `$state` (listingId / loading / totalCount / error / openingFolder / … )
stays in `FilePane` — ~60 non-loader read sites (selection, stats, menu, MCP sync, markup, five sub-factory dep getters)
— and the loader reads/writes it through injected accessors, `listing-loader-types.ts::ListingLoaderDeps` (the
`type-to-jump-controller` idiom, not a state-owning `.svelte.ts` factory). `getSwapState` / `adoptListing` share
`loadGeneration`, so they live in the loader too. `cleanup()` (called from FilePane's `onDestroy`) owns the full listing
teardown (`cancelListing` + `listDirectoryEnd` + `evictPerPathIconsForDir` + the six `unlisten*`).

**A landed listing is tracked as live (`listing-liveness.ts`), and a lost one is re-listed.** `handleListingComplete`
and `adoptListing` register the pane's listing; `abandonListing` and `cleanup` drop it. The registry heartbeats every
tracked listing through `keepListingsAlive` every 30 min, so the backend's six-hour orphan reaper never takes a pane
left idle on a quiet folder. When the heartbeat or any listing read (`onListingGone`) finds a tracked listing gone,
`relistLostListing` re-lists `loadedPath` with the cursor on the same entry (the selection doesn't survive). Gotcha/Why:
❌ don't track at `listDirectoryStart`. A read racing the backend's cache insert also answers `Gone`, which would make a
loading pane re-list itself in a loop. Backend half: `crates/cmdr-listing/DETAILS.md` § "Backstop reaper".

**Fast navigation never paints an empty loading frame.** `listing-presentation.svelte.ts` keeps the last settled
`listingId`, row count, and `..` row (`parentRow`) for 100 ms after the next load starts. The `..` row belongs to the
listing it heads: the lists once got the new path's `..` over the old rows, and a jump from `/a` to `/a/b/c` made it
`/a/b`, a row `/a` also lists, which threw Svelte's `each_key_duplicate`. ❌ Don't feed the lists the live `hasParent` /
`parentPath`. If that load settles inside the grace period, the loading screen never mounts; if it outlasts the
threshold, the cancellable `LoadingIcon` covers the ROW AREA through the list's `loadingOverlay` snippet. ❗ Two clocks:
the COVER (rows hide, shield up, keys blocked) comes at 100 ms, but the cover's face (spinner, words) stays invisible
until 800 ms into the load and then fades in over 200 ms (`#lib/ui/wait-reveal.ts`, the `.wait-reveal` class; under
reduced motion it appears at 800 ms with no fade). `listingPresentation.loadingShownAfterMs` tells `LoadingIcon` how far
into the load it mounted (100 ms, or 0 at startup), so the face lands at 800 ms either way. A remote wait's
`RemoteConnectView` follows the same reveal (§ The connect views). ❗ The list itself stays mounted through every load,
so its column header never blinks out on a slow volume (a GCS bucket, a busy share); swapping the whole list for
`LoadingIcon` is what made it vanish. The old rows and the header are presentation only: a transparent `.loading-shield`
(rendered in the list branches so it never covers a connect view or an error) blocks pointer input for the whole load,
while `FilePane.isLoading()` keeps keyboard and command paths blocked. Once the listing lands, Brief and Full fetch the
new visible range and atomically replace the old rows rather than clearing first. Startup shows the loading view
immediately because there is no settled listing to preserve, header included; the list hides its "empty folder" text
while the overlay is up. ❗ Rows paint only on the volume they were listed on (`FilePane`'s `listingVolumeId`, set with
the listing id): a load after a volume switch covers at once like startup, and a listing the pane's volume has moved off
(settled or live) shows no rows. A Servers pick that started no load once left a share's rows under the Servers columns
(QA 2026-11-26). An error or a stalled listing still takes the whole content area. Pinned in
`file-pane-loading-header.svelte.test.ts`. The timer and snapshot contract are pinned in
`listing-presentation.svelte.test.ts`; the atomic swap and a late old-range response are pinned in
`../views/full-list-cache.test.ts`.

**No pane hosts a credential form.** Every credential ask in the app is the one modal sign-in sheet
(`#lib/servers/sign-in-sheet-state.svelte.ts`), raised for SMB through `../network/smb-sign-in.ts`. A pane that could
render one made "which pane hosts it right now" a question the app had to answer for anything app-global (the OS-mount
fallback notice's retry button had no surface of its own), and Tab meant two different things inside a form that was
also a pane. ❌ Don't reintroduce an in-pane form: `smb-view-state.svelte.ts` owns waiting states only.

**The walk-up fallback re-resolves the target's OWNING volume (`listing-fallback.ts::navigateToFallback`).** All four
"what I'm showing is gone" recoveries funnel here — the `onListingError` deleted-path branch, `deleted-dir-poll.ts`, the
`onDirectoryDeleted` handler in `listing-diff-sync.svelte.ts`, and the two SMB cancel/disconnect handlers in
`smb-view-state.svelte.ts` — each after a `resolveValidPath` walk-up. That walk-up can climb OUT of the pane's volume,
so the target's owner decides where we land, via `resolvePathVolume(target)`; a differing owner routes through
`onVolumeChange` instead of a same-volume `loadDirectory`. `~` and `/` short-circuit to the root volume before the
resolve (they're the chain's last-resort rungs, and `~` is expanded backend-side so it isn't resolvable as written); an
unresolvable owner (dead mount, statfs timeout, a call that broke down) lands in place, since the pane's own volume is
then the honest guess.

**The `onListingError` branch asks about the load's OWN volume, and never walks onto the path that just failed.** Its
`pathExistsChecked(loadPath, volumeId)` and the walk-up's `resolveValidPath(…, { volumeId })` pass the id captured when
the load started: without one, `path_exists` defaults to `root` and asks the boot disk about an `adb://` or `sftp://`
path, which always says "gone", and the walk lands on the server root instead of the nearest parent. The walk also takes
the volume's `connectionState` (`getConnectionState`), so a live session's rungs wait out a busy NAS's slow `stat`
instead of skipping a parent that's still there (`../navigation/DETAILS.md` § "Non-blocking navigation pattern"). And
when `resolveValidPath` comes back with the failed path itself (a volume root, or a scheme path's floor) or with `null`,
the branch shows the error pane rather than calling `navigateToFallback`, which would re-list the same failure. The walk
passes `keepSilentVolume`, so a volume root that doesn't answer in time comes back as that root and the error shows on
the picked drive, ❌ never `~` on the boot disk (`../navigation/DETAILS.md` § `path-resolution.ts`). ❌ Don't drop that
guard: a phone's pane once re-listed `adb://<serial>` about 15 times a second through exactly that loop. A saved server
nobody connected, or a phone nobody dialed, answers "couldn't tell", so the branch shows the error without walking at
all.

**Four typed reasons are final and skip the existence probe** (`onListingError`, in this order): an access refusal
(`#lib/error-messages/access-refusal.ts::isAccessRefusal`: the OS, TCC, a share, a server, an object store, or a phone
said no), `archiveNeedsPassword`, `notConnected`, and `archiveTooLarge` (the probe resolves inside the archive, so it
would read all of it again). Each shows the error in place. Gotcha/Why (#1018): a direct SMB share's `exists` once read
`ACCESS_DENIED` as "not there", so a NAS folder the account may not read walked the pane to its parent with no word
about permissions. The backend now answers "couldn't tell" there too (`Volume::presence`), but a refusal is definitive
on its own, so ❌ don't make it wait on a probe. The refusal check runs BEFORE the MTP arm: a phone refusing
`Android/data` is still attached, ❌ never `onMtpFatalError`'s lost-device fallback.

_Decision / why:_ assuming the pane's volume still owns the fallback target strands the pane. An SMB share unmounts, its
volume id is unregistered, the walk-up climbs from `/Volumes/<share>/sub` out to `/Volumes` (owned by the ROOT volume),
and the listing goes out under the share's dead id → `VolumeError::NotFound`. It's PERMANENT, not transient: the landed
path exists, so the poll's miss counter resets and nothing retries. Note the walk-up gets there only because
`getVolumePath()` reports `/` for an unregistered volume (`DualPaneExplorer`'s `volumes.find(…)?.path ?? '/'`), which
also disarms the "volume root is gone, skip" guard in `deleted-dir-poll.ts`. That masking is deliberate cover, not a
second bug to fix: nothing else moves a pane off a vanished volume, so the poll is the only rescue, and walking up to a
live ancestor on the right volume is the outcome we want. Tighten the guard and the pane sits on a dead share
indefinitely instead.

**Nav-state persistence fires from ONE subscriber (A5).** `persistence-subscriber.svelte.ts` is the single module that
writes pane navigation state to `app-status.json`. `DualPaneExplorer` creates it synchronously during init (L3, the
`initListingDiffSync` pattern). Its two per-pane reactive `$effect`s watch the store's active-tab nav-state (path /
volumeId / viewMode / sortBy / sortOrder / the Full-view column widths, the last two tab-only; the sort is the tab's
own, never its folder's) and a third watches `focusedPane`; each diffs against the last-persisted snapshot and calls the
already-debounced `saveAppStatus` with only the changed fields, plus `saveTabsForPane` for the pane whose nav-state
moved. A change to the columns alone saves at once and then at most every 500 ms, since a held resize key makes some 30
a second. There are NO scattered `saveAppStatus` / `saveTabsForPaneSide` trigger sites in the nav / sort / view-mode /
focus / swap / mirror paths — they all mutate the store and the subscriber reacts (subscribe, don't poll). Grep "where
does pane nav-state persist?" → this one module.

Two values can't be derived from a store snapshot, so they come in as explicit hooks on the subscriber (still the same
single module — A5 is per concern, not per call shape):

- **Layout split** (`leftPaneWidthPercent`): persisted drag-END only via `persistLayout(percent)`, called from the
  resize-end / reset handlers and from each keyboard step (§ "Pane divider from the keyboard"; the debounce collapses a
  held key's steps). A reactive effect would persist on every drag FRAME (`handlePaneResize` sets the width per frame);
  the 200 ms debounce would still leak intermediate widths on a slow drag.
- **Last-used-path** (the `volumeId → path` map): a DELTA, not a snapshot — on a volume switch the OLD path of the OLD
  volume is recorded, a value the store no longer holds by the time an effect could read it. `navigate()` owns that
  delta (it has the old value before the swap) and forwards it through its `persist` callback →
  `persistLastUsedPath(record)`.

**The A5 per-surface split — what the subscriber does NOT own:**

- **Tab-set STRUCTURE** (open / close / reorder / pin / reopen) persists from `tab-operations.ts` (`saveTabsForPane`).
  That's tab CRUD — a separate surface. The subscriber owns active-tab NAV-state + focus; `tab-operations` owns tab
  structure. Both write `app-status.json` tab keys through `savePaneTabs`, but a nav change and a tab-bar action are
  distinct triggers. The same split applies to the MCP `tab` tool's CRUD branches in `handleMcpTabAction` (close /
  close_others / set_pinned), which keep their own `saveTabsForPaneSide`. A tab MOVE (a drag, or MCP `tab move`)
  persists from `moveTabToPane`: both panes when the tab crossed over, one for a reorder.
- **The MCP backend mirror** (`syncTabsToBackend` / `updatePaneTabs`, L8): the Rust state store for MCP, a different
  target and debounce (100 ms), NOT disk persistence. Untouched. The focused pane has a mirror of its own,
  `focused-pane-mirror.svelte.ts`, which follows the store with no debounce.
- **Dotfile visibility**: the `listing.showHiddenFiles` SETTING, not pane state and not `app-status`. Both panes read
  the one reactive value (`getShowHiddenFiles()` from `#lib/settings/reactive-settings.svelte`), the settings store
  persists it, and `settings-applier.ts` mirrors it onto the View menu's CheckMenuItem.

### A snapshot never comes back

A `search-results://<id>` path means something only inside the session that minted it: its rows live in the frontend's
in-memory snapshot store (`#lib/search/DETAILS.md` § "Snapshot store"). Two layers keep one off the next launch. The
tab's live `path` is untouched by both, because navigating Back into a snapshot within the session is the whole point of
that store; this is only about what reaches disk and what comes off it.

- **On save**, `tab-operations.ts::buildPersistedPaneTabs` writes the newest real folder from that tab's own history in
  place of the snapshot, with that history entry's `volumeId` — the snapshot pane's own is the virtual `search-results`,
  which says nothing about where the rows live. The backward walk is shared with the Search dialog's "current folder"
  scope: `../navigation/real-folder-history.ts`.
- **On load**, `app-status-store.ts::restoreSnapshotLocation` replaces every path still shaped like a snapshot (in
  `loadPaneTabs`, in its scalar-key migration, and in `loadAppStatus`'s `leftPath` / `rightPath`) with the default
  volume's last-used folder, else `~`, and puts the pane on the default volume.

Both layers earn their place: the save side keeps the user on the folder they searched from, and the load side is what
rescues an `app-status.json` that already holds a snapshot path, plus the tab whose history had no real folder to write.

**A tab follows its disk when the disk moved roots.** `loadPaneTabs` asks `liveVolumePath({ volumeId, path })` (the
backend's `location/last_roots.rs`) for each stored tab BEFORE the existence walk: a Windows drive back on another
letter, or a Mac disk back at `/Volumes/Backup 1`, rebases the tab's path onto the volume's live root, so the walk never
probes the old root, which may hold another disk now. A volume sitting where it did answers `keep` and the tab loads as
before. A volume the startup sweep hasn't registered yet answers `notReady` (after a bounded wait): the tab keeps its
stored path and id unprobed, `loadPaneTabs` lists it in `registryPendingTabIds`, and `initialization.ts` skips
`resolveVolumeId` for it and shows it unreachable, so the old letter's new disk can't claim it.

**Why it mattered.** `resolvePersistedPath` passes every `scheme://` path through unprobed (a server or phone path can't
answer a probe at launch) and `initialization.ts::resolveVolumeId` exempts only `network`, so a restored snapshot tab
came back on the DEFAULT volume still carrying its `search-results://` path — a normal-kind pane pointed at something
that isn't a folder, which showed up as an app flickering in a loop at startup instead of listing anything.

### First-run pane layout

A brand-new install that already has Full Disk Access opens the left pane on `~` and the right pane on `~/Downloads`.
Every other launch restores whatever was persisted. The rule lives in `first-run-layout.ts` and fires from
`loadPersistedState` (`initialization.ts`), right after the persisted tabs load and BEFORE the `CMDR_E2E_START_PATH`
override, so a fixture path still wins. It edits the loaded `PersistedPaneTabs` in place, ahead of volume resolution, so
`~/Downloads` gets its volume resolved like any other path.

`decideFirstRunLayout(ctx)` is a pure function over four booleans and returns one of three outcomes. Its order of checks
is the whole design:

1. `isAutomatedRun` (from `isE2eRun()`) ⇒ `leaveAlone`. Nothing is written either, so a run leaves no trace.
2. `layoutAlreadyApplied` (the `firstRunLayoutApplied` key in `app-status.json`) ⇒ `leaveAlone`. Once, ever.
3. `hasPersistedPaneState` ⇒ `markAlreadyLaidOut`: record the marker, touch no panes.
4. `!hasFullDiskAccess` ⇒ `leaveAlone`. A never-answered prompt reads the same as a refusal.
5. Otherwise ⇒ `openHomeAndDownloads`.

The resolver returns an outcome whose `kind` is the decision and writes nothing itself; `loadPersistedState` performs
every write (see "What gets written, and in what order" below).

_Decision / why step 3 exists (the stakes, stated once; everything else points here):_ every user upgrading into the
build that introduced this rule has Full Disk Access and no marker, so steps 1, 2, and 4 all pass them straight through
to the layout. **An applied layout is persisted immediately, exactly as a navigation would be, so a layout applied over
somebody's real one silently BECOMES their layout, with nothing to undo it.** That is the one unrecoverable failure in
this feature, and step 3 is what prevents it by backfilling the marker for those installs instead.
`hasPersistedPaneState()` (`#lib/app-status-store`) asks whether any of the four pane KEYS is present (`leftTabs` /
`rightTabs` plus the pre-tabs scalars `leftPath` / `rightPath`), never what the tabs contain: a user who left an empty
tab list still has a layout of their own. Both sides are checked because nav-state persists per pane
(`persistence-subscriber.svelte.ts` runs one effect per side, and the first post-init run only seeds), so someone who
has only ever moved their right pane carries no left keys at all. An unreadable store answers `true` for the same
reason.

_Decision / why the marker rather than `onboarding.completed`:_ a fresh install on a Mac that already granted Cmdr Full
Disk Access gets `onboarding.completed` flipped to `true` during the same boot, by
`routes/(main)/startup-gates.ts::resolveOnboardingMount`. That is exactly the launch the layout is FOR, so gating on
that flag would switch the feature off in its main case.

Two guardrails that are easy to undo by accident:

- **`~/Downloads` is probed only after Full Disk Access is confirmed.** It sits behind a per-folder TCC gate
  (`crates/cmdr-fs/src/tcc_paths.rs`), so even stat'ing it without the permission can raise a system dialog the user has
  no context for. The pure decision function has no `~/Downloads` input at all, which makes the ordering structural
  rather than a comment. If the folder is missing, the right pane falls back to `~` and the marker is still recorded.
- **`isE2eRun()`, never `getAppMode() === 'e2e'`**, and it is only trustworthy because `DualPaneExplorer` renders behind
  `showApp`, which `routes/(main)/+page.svelte` sets after `await initAppMode()`. Both E2E and capture runs need that
  resolved cache. Mount the explorer any earlier and the gate silently reads `dev`. See `#lib/app-mode.ts`.

**What gets written, and in what order.** `loadPersistedState` does it all in one block, after volume resolution (so the
stored `volumeId`s are the resolved ones) and before the `CMDR_E2E_START_PATH` override (so fixture paths can never
reach the store). On `openHomeAndDownloads`: both panes' tabs via `savePaneTabs`, then
`saveAppStatusNow({ leftPath, rightPath, firstRunLayoutApplied })`. On `markAlreadyLaidOut`: the marker alone.

- **The layout has to be persisted here, by this code.** The nav-state subscriber can't do it: it seeds its baseline
  from post-init state WITHOUT saving (`persistence-subscriber.svelte.ts`, "Seed the baseline on the first post-init
  run"), and an applied layout IS that state, so nothing would ever be written. It would then survive one session and
  vanish, with the marker guaranteeing the user never saw `~/Downloads` again.
- **Tabs before the marker.** A quit in between costs nothing: no marker means the rule simply runs again next launch.
  The reverse order loses the layout permanently.
- **`saveAppStatusNow`, not the debounced `saveAppStatus`, and awaited.** Startup is followed by plenty of things that
  can quit the app. Every persisted state's timing, and the `doSaveAppStatus` enumeration trap that a new `AppStatus`
  field has to dodge, live in `docs/architecture-patterns.md` § Persistence.

**The resolver is lazy, and that laziness has a precondition.** This sits between the app launching and the panes
appearing, so `resolveFirstRunLayout` seeds the two probed facts as placeholders and `settle` resolves one only when the
rule would decide differently either way. A returning user's launch does no I/O at all; an upgrading user's costs one
store read and no permission probe. The laziness lives in `settle`, ❌ never as a hand-written short-circuit ahead of
`decideFirstRunLayout`: that would repeat the guard order in a second place and drift the day the rule changes.

A skipped probe is only sound relative to the context as it stands, which still holds placeholders for facts settled
later. Two properties of the rule make it safe, and a change to `decideFirstRunLayout` must preserve both: each probed
fact is read by exactly ONE guard, and any skip is caused by an earlier guard that returns unconditionally. Break either
and a placeholder steers the answer: a guard reading `hasPersistedPaneState && hasFullDiskAccess` together would skip
the pane-state probe, leave it `false`, and lay out over a returning user's real layout. The pure function stays correct
throughout, so the 16-row matrix test can't see it. The
`matches the fully-probed decision for every combination of facts` test in `first-run-layout.test.ts` is what does; ❌
don't delete it when editing the rule.

Not covered by the automation gate: `scripts/marketing-shots.ts` leaves `CMDR_E2E_MODE` unset on purpose (it needs a
prod-looking title bar and the key-window shadow). Its data dir is persistent, so it carries pane state and takes the
backfill branch; only a wiped shots data dir would see the layout, on panes that would otherwise be `~` and `~` anyway.

**The five edge-flow handlers fold onto `navigate()`.** `handleCancelLoading`, `handleMtpFatalError`,
`handleRetryUnreachable`, `handleOpenHome`, and `handleVolumeUnmount` are thin shims: they do their flow-specific async
orchestration (resolve the default volume, clear `tab.unreachable`, `requestVolumeRefresh`, re-anchor DOM focus) and
route the actual state change through `navigate({ source: 'fallback' | 'cancel' })`. They carry NO direct
`saveAppStatus` / `saveTabsForPaneSide` calls — the store mutation `navigate()`'s commit makes drives the persistence
subscriber. Two behaviors the fold preserves byte-for-byte:

- **History-push asymmetry.** MTP-fatal / retry / open-home push a history entry (`source: 'fallback'`, default
  `pushHistory`); the volume-unmount redirect does NOT (`pushHistory: false` ⇒ `commit` history `'none'`), so ejecting a
  volume can't inject a spurious Back target. The unmount handler redirects EACH affected pane independently (left and
  right), not just the focused one.
- **A drive that went by itself is named, once** (`fileExplorer.pane.driveDisconnectedToast`, #2443), however many panes
  and tabs showed it, and only when a pane stood on it. The event's `cause` decides, ❌ never the frontend: an eject
  stays quiet, and so does a drive whose going an operation reports (`crates/cmdr-volumes/src/discovery/DETAILS.md` §
  "Why a volume left"). The name is read before the first `await`, since the volume list drops the drive a moment later.
  The folder watcher or a failed listing can move the pane home before the mount watcher speaks (`navigateToFallback`,
  `fellOffVolume`), so `handleFellOffVolume` remembers what the pane fell off, for as long as it stands where that put
  it. On macOS an idle pane rarely gets there first: `NSWorkspace` spoke within 75 ms of the folder going, and the
  listing's re-read waits out a 200 ms debounce (macOS 27.0.1, six `hdiutil detach -force`, 2026-12-25).
- **Per-source focus.** The `'fallback'` / `'cancel'` flows re-anchor DOM focus (the cancel flow calls
  `focusActivePane()`) but do NOT shift the focused pane — unlike a `'user'` / `'mcp'` volume select, which makes the
  navigated pane focused. `shiftsFocus(source)` in `navigate.ts` is the single source of that rule. The `'fallback'` and
  `'cancel'` sources are also `terminal`: a fixed recovery target, so no old-path pre-save and no background
  `determineNavigationPath` correction.

### A folder that stops answering

When a listing's volume goes quiet mid-read (a NAS whose server stopped answering), the backend emits `listing-stalled`
after 8 s and keeps the listing alive, retrying on its own (`crates/cmdr-listing/DETAILS.md` § "Stalled listings").
`listing-loader.ts` turns that into the pane's `stalled` state (a `PaneStall`: the event's `stalledOn` and
`cloudDownload`, `null` when not stalled), and `FilePane` renders `ListingStalledView` in place of the spinner: the
folder, a sentence saying the server isn't answering, the drive isn't, or (for `unknown`) "the server or drive", Try
again (a fresh `navigateToPath` of the same folder), and Go back (the same step as Esc, so § "Escape during a load"
decides where). The load stays in flight underneath: the listing lands through the ordinary handlers, and any progress,
read-complete, complete, error, or cancel for that load clears it, as does the next `loadDirectory`.

- **A listing inside a cloud-only archive gets its own wording, after 1 s, and no Try again** (getcmdr/cmdr#1934). The
  event's `cloudDownload` names the archive's file, its provider, and its size, and `ListingStalledView` says
  "Downloading backup.zip from OneDrive" and "It's only in the cloud, so it downloads first (2.4 GB)…", the viewer's
  words. Try again would only stack another blocked read on the file, so it's hidden; Go back leaves the download
  running (`crates/cmdr-listing/DETAILS.md` § "Stalled listings"), so the archive opens at once when reopened after it's
  down.

- **A load that ends never renders as an empty list.** An error event shows the error screen (`showListingError`); a
  cancel goes back. Both push to MCP, and `cmdr://state` carries `listing: loading | stalled | error` (from
  `paneListingOf`) beside `totalFiles`, so an agent can tell a stuck or failed folder from an empty one.
- **The MCP push happens at the stall and at the error, ❌ not at every load's start.** A push bumps the pane-state
  `generation` that `await` waits on, and a push mid-navigation would satisfy a waiter before the listing landed.
- Pinned by `listing-loader.stalled.test.ts`, `ListingStalledView.svelte.test.ts`, and the `paneListingOf` cases in
  `pane-mcp-sync.svelte.test.ts`.

### A re-sort held for tags

Picking the Tags sort on a listing whose tags aren't all read makes the backend hold `resortListing` until they settle
(the pane never shows rows in an unsettled tag order). `sorting/sort-operations.ts::sortPane` runs the hold:

- **The hold** (`sorting/sort-hold.svelte.ts`, one per `FilePane`, `getSortHold()`): begun for a picked Tags sort only
  (a re-sort the user didn't start is of a column the pane shows settled), fed by `listing-progress` `readingTags`
  events for that listing id. The pane draws the first-load cover (`LoadingIcon`, "Reading tags…" with progress and ETA)
  over its retained rows, behind the same grace delay as a load (`LISTING_LOADING_DELAY_MS`), so a settled listing's
  instant answer never flashes it. A token guards it: only the request that began a hold releases it.
- **Superseding**: the backend ends a waiting re-sort only when a NEWER one reaches it (typed `superseded` for the
  waiting call). `changeView` serializes requests through a queue, so `sortPane` passes `jumpQueue: true` when a hold is
  active: the newer request goes out at once, later requests wait for both. The held call's `superseded` ends quietly
  (`changeView` returns `false`, installs nothing), so the requested sort never persists and menus and header stay on
  the tab's sort. ❌ Don't queue a replacing request behind a held one: it would wait for the tags.
- **The quick filter holds the same way** for a typed tag (§ "Filtering by Finder tags" under Conventions), with a hold
  of its own (`isFilterHeld()`) and its own reason line under the cover. `shownHold` in `FilePane` is whichever is on
  screen.
- **Escape**: `key-dispatch.ts` routes Esc to `handleCancelLoading` when `getSortHold().active` or `isFilterHeld()` (the
  listing is settled, so `isLoading` doesn't see it); `FilePane.handleCancelLoading` runs the hold's cancel, which
  re-sorts by the column and order the pane showed before the pick (not persisted, a superseding request like any
  other).

### Escape during a load

Escape while a pane's listing loads returns the pane to what it last SHOWED, like a browser's Stop.
`listing-loader.ts::handleCancelLoading` stops the listing, rejects an awaiting `navigateToPath` with
`NavigationCancelled` (MCP `nav_to_path` replies with that), and bubbles `{ cancelled, lastShown }`.
`edge-flow-handlers.ts::handleCancelLoading` picks the way back, first match wins:

1. **A return point is in force** ⇒ the `{ returnTo }` arm. Some navigations commit ahead of their listing: a volume
   switch (volume, path, and a pushed entry), a history walk (the index), and the background correction (path and an
   entry). The first such commit since the pane last landed stores a return point (`return-point.ts`): the tab's volume,
   path, and current history entry before it. The arm restores all three in one commit with no push, drops a correction
   still resolving, and reopens what the pane showed. A switch's pushed entry stays as a Forward target, so Forward
   retries the cancelled navigation.
2. **The cancelled load isn't on the pane's volume** ⇒ nothing more. The pane already moved to a view with no listing (a
   search snapshot), and stopping the stray load was the whole job.
3. **The pane showed something on this volume** ⇒ re-list `lastShown` through the in-place arm. An in-place navigation
   (Enter, a breadcrumb, Backspace, `nav_to_path` on the same volume) commits only when its listing lands, so history is
   already right and the landing's `pushPath` dedupes.
4. **Nothing shown yet** (the first load at startup, a new or switched-to tab) ⇒ walk up from the cancelled folder to
   the nearest one that exists, as a terminal `'cancel'` commit with no history push.

The cursor lands on the cancelled folder when it sits right inside the place the pane returns to. A cancelled re-list of
the shown folder itself (the return trip of an earlier Escape) keeps the entry that load was bringing, so a second
Escape leaves the cursor where the first one put it.

Rules that look like tidy-ups and aren't:

- ❌ **Never decide from history.** "The cancelled path equals history's current entry" also matches a pane-internal
  return trip, so walking Back from there went one step too far: on a slow SFTP server, a second Escape during the
  return to `_test` landed on `child`, the folder just left. The return point and `lastShown` record what happened;
  history can't tell.
- **`lastShown` counts the error screen.** Both landings go through `onPathChange`, so the error pane is in history and
  is what the user was looking at. A superseded or cancelled load never counts.
- **A return point lapses** once a listing lands (`commitPathFromListing`), when the destination shows without a listing
  (`volumeHasListing`), in another tab, and when the tab no longer sits where the commits left it (`ahead`). That last
  check covers a pane swap or a root-follow rewrite without either knowing return points exist. A second commit before
  the first one lands keeps the first point, since the pane still shows what it showed before both.
- **A cancel's own commits keep no point** (`fromCancel`). Otherwise Escape during the walk-up would return to the
  cancelled folder, and the next Escape would walk up again, forever.
- **`lastShown` is loader state, one per `FilePane` instance.** `DualPaneExplorer` keys `FilePane` on the active tab id,
  so a tab switch starts from nothing shown, and a background tab's location can't leak into another tab.
- **The fallback flows keep a point too.** Escape during the home load after an MTP-fatal or unmount redirect returns to
  the volume the pane was on; a volume that's gone then fails its listing, and the error screen offers the way home.

### The operation-start gate

Starting a file operation while a dialog is up is refused, out loud. This is the canonical description; everything else
points here.

**The scope is commands that START an operation, ❌ never the ones that steer a running one.** Cancel, pause, resume,
rollback, queue, and answering a name clash all keep working while the progress dialog and the conflict prompt are up,
because that is exactly when a user needs them. Search's own "Show all in main window" is navigation, so it keeps
working too. Getting this boundary wrong would disable the queue controls, which is worse than the defect the gate
closes; don't let a later tidy-up widen it.

**A tool that opens a dialog hears what came of it.** `answeringDialogOpen` wraps the opener and answers the MCP round
trip: `ok` once the dialog is showing, else a typed failure, so a press that went nowhere doesn't sit out the tool's
budget. Whoever refused first has already answered, and the tool takes the first answer for a request. `refuseOpening`
sends a read-only or destination refusal to an MCP caller typed, with no alert over what the person is doing; a person
still gets the alert or toast. The opener's own wait for the rows (`ROW_SETTLE_BUDGET_MS`) is why the tool's budget sits
above it (`crates/cmdr-tools/src/actions/file_ops.rs`).

**Four layers, because four different actors can ask.** They are not redundant: three of them are reachable without
passing through any of the others.

- **The start itself** (`dialog-state.svelte.ts::startBirthOperation`) refuses when birth context is already alive, and
  returns an `OperationStartVerdict`. This one has to stand alone whatever the others do: the native menu is OS-side and
  MCP is a separate actor, and neither is gated on this window's modal state. Without it, a second start overwrote the
  running operation's props, so the mounted dialog re-rendered against an operation it had never dispatched and the user
  got nothing and heard nothing. An ADOPTED operation owns no slot (birth still wins over adoption); a password prompt
  DOES, and gets named as `archive-password` rather than `transfer-progress`, since telling an agent to close a dialog
  that isn't on screen strands it.
- **The command entry points** (`operation-start-gate.ts`, called from `file-operation-commands.ts`,
  `clipboard-operations.ts`, and `../drag/drop-transfer.ts`) refuse while any blocking dialog is open, so a confirmation
  never stacks over what the user is reading. In practice this catches the native menu, whose items stay clickable
  whatever is on screen, and the DROP: dragging files onto a pane starts an operation like any other actor does, and
  nothing about the mouse earns it an exemption. The drop's gate sits in `handleFileDrop`, after the drag lifecycle has
  been torn down and before any stat or volume-resolution work, so the refusal costs one toast and no syscalls.
  `triggerFileDrop` (the E2E entry) goes through the same function, so the gate is on that path too.
- **The home-folder guard** (`home-folder-guard.ts`) runs after those gates and before any confirm UI: the delete and
  move openers, a drag-and-drop move, and a folder's rename editor (`rename-flow.svelte.ts`, through FilePane's
  `passesHomeFolderGuard` prop) ask the engine, and a refusal opens the error dialog in the confirm dialog's place
  (`DialogState.showHomeFolderRefusal`) or answers MCP with a typed `homeFolder`. A clipboard paste has no confirm UI
  (but for a move of files another run or app put there, which asks here too); its start refuses typed.
  `../../file-operations/delete/DETAILS.md` § "The home folder refuses up front".
- **MCP** is refused in Rust before dispatching (`crates/cmdr-tools/src/actions/mod.rs::refuse_while_dialog_blocks`),
  which is what turns a ten-second round-trip timeout into an immediate answer. The blocking dialog's id rides in the
  JSON-RPC error's `data.blockingDialog`, a TYPED field: an agent acts on it to decide what to close, so it's a
  contract, and the `no-error-string-match` rule applies to a sentence an agent parses just as it does to one our own
  code would. The conversational sentence stays alongside it for the human reading the transcript, and stops at "close
  it first": ❌ don't restate the id or name the closing tool in prose. That's a second copy of what the typed field
  carries, and the two drift the moment either side is edited. A dialog that opens just after the Rust check is caught
  by the frontend's own gate, whose reply names it in `blockedBy`; `mcp_await_operation_start` words that through the
  same `dialog_block_error`, so the agent gets one refusal whichever side caught it.
- **The native menu items grey out** (`routes/(main)/menu-operation-gate.svelte.ts` →
  `commands/menu.rs::set_file_operations_blocked`). ⚠️ CHROME ONLY. A disabled item's accelerator still fires, so this
  can never be the guard; it only stops the app offering what it would then turn down.

**Which dialogs block is DECLARED, not listed here.** Every `SOFT_DIALOG_REGISTRY` entry carries a required `whileOpen`
verdict (`#lib/ui/dialog-registry.ts`), so a new dialog fails to compile until its author answers the question. The
default is `BLOCKS_OPERATIONS`; `allowsOperations(reason)` is the opt-out and its reason is mandatory. Today exactly
three opt out, all for one reason: they're hosted outside the main window (`delete-ai-model` in Settings, the two viewer
copy sheets), so the main window has no modal up and no decision to lose. Every main-window dialog blocks, `about` and
`acknowledgements` included, because the window shows one modal at a time. **Search counts as a dialog** and blocks the
menu operations, which is a deliberate product call rather than a side effect.

**What's on screen comes from `#lib/ui/open-dialogs.svelte`**, which `ModalDialog` maintains from the same mount/destroy
pair that already tells the Rust `SoftDialogTracker`. Exhaustive by construction: rendering a soft dialog means
rendering a `ModalDialog` with a `SoftDialogId`. ❌ Don't replace it with a hand-written open/close pair — one missed
close would block every file operation for the rest of the session, which is why the pairing is left to Svelte.
`OnboardingWizard` is one exception (bespoke chrome, no `ModalDialog`), and it makes the same announcement by hand from
its own `onMount` / `onDestroy` pair. The inline rename editor is the other (`../rename/DETAILS.md` § The editor as a
state). `anyDialogOpen()` reads that set first; the local `show*` flags beside it are the same-tick guard between
`show* = true` and the mount that registers it, ❌ not a second inventory.

**Ask Cmdr is not a dialog**, so it never reaches the set. It blocks the menu items only while the composer has FOCUS
(`explorerState.getRailFocused()`), ❌ never while it's merely visible: the rail is docked next to the panes most of the
time, and blocking on visibility would take Copy away from anyone who leaves it open.

**Two Rust-side traps worth keeping.** The blocked state is STORED and every item is recomputed from all its inputs at
once (`src-tauri/src/menu/DETAILS.md` § Dialog refusals), because a writer that set the items directly lost to whichever
ran after it: a focus round-trip through Settings re-offered Copy while the dialog was still up. And
`register_known_dialogs` clears the backend's open list, since a reloaded webview never fires the close half of its
pairs and one orphaned entry would refuse every MCP file operation until restart.

**A menu-bar rebuild resets the chrome layer too.** Changing the UI language throws every menu item away and builds new
ones (`src-tauri/src/menu/rebuild.rs`), which come up enabled. `DualPaneExplorer`'s `menu-bar-rebuilt` listener
re-pushes what only this window knows: the custom accelerators, the pin/unpin label, the "Reopen closed tab" flag, and
`activateWindowMenu('main')`, which is what re-applies the greying above. Checked states and the per-pane view modes
survive the rebuild on the Rust side, so they aren't in that list.

## Gotchas

- **Abandoning a listing goes through `listing-loader.ts::abandonListing`, never a bare `cancelListing`.**
  `cancelListing` only flips a cancel flag the backend checks atomically with its listing-cache insert
  (`crates/cmdr-listing/src/streaming.rs`), so it wins the race only while the listing hasn't landed yet; once it has,
  ONLY `listDirectoryEnd` removes the entry and stops its OS watcher (`crates/cmdr-listing/src/operations.rs`). Every
  path that drops a `listingId` — the error and cancelled handlers via `resetLoadingState`, the superseded-load branch,
  and `loadDirectory`'s own previous-listing cleanup — must call both, which is why they share one helper. Getting this
  wrong is invisible locally and costs a leaked cache entry plus an armed file watch per abandoned navigation until the
  6 h orphan reaper (`crates/cmdr-listing/DETAILS.md` § Backstop reaper). Measured before the fix: one Linux E2E run
  carried 11 concurrent orphans, each re-reading a deleted archive every debounce cycle for the whole run (verified on
  the Linux Docker lane, 2026-08-28).
- **The focus guard must exempt dialog content.** The guard (`key-dispatch.ts::handleFocusGuard`) sends any non-input
  focusin inside the explorer to the focused pane's list (§ "Focus model"), and the rename dialogs
  (`RenameConflictDialog`, `ExtensionChangeDialog`) mount INSIDE FilePane. Without the
  `[role="dialog"], [role="alertdialog"]` exemption, the guard yanks focus off the dialog overlay while `use:trapFocus`
  (see `lib/ui/DETAILS.md` § "Focus trapping") pulls it back — an endless focus ping-pong of microtasks that starves the
  event loop and freezes the webview. Pinned by the "rename to existing name is rejected on MTP" E2E. Focus containment
  inside a dialog is the trap's job; the guard only corrals stray focus inside the explorer.
- **A superseded `navigateToPath` rejects with `NavigationSuperseded`, a cancelled one with `NavigationCancelled`, a
  failed listing with a plain `Error`.** The loader marks every rejection handled (a listing error is already on screen
  as the pane's error state), so the callers that fire and forget (the cancel flow's return trip, a `navigate()` whose
  `settled` nobody reads) raise no unhandled rejection while one that awaits (MCP `nav_to_path`) still sees which. An
  unhandled one once logged the raw listing message, path and all, under `FE:uncaught`. A cancel rejects BEFORE the
  return trip starts, or the awaiting caller would read it as superseded. Check with `instanceof`, ❌ never the message.
- **A listing lookup can outlive its listing.** `abandonListing` ends the backend listing the moment the pane walks
  away, so a `findFileIndex` still in flight answers refused, and one that succeeded names rows no longer on screen. A
  caller that fires and forgets compares the pane's listing id before and after, ❌ never the refusal's message:
  `pane-commands.ts::moveCursorByNameInFileListing` answers "not found". The diff and source-item continuations use
  `pane-row-state.ts` tokens plus backend revision validation (see Compare directories below).
- **Parent offset.** When `hasParent`, frontend cursor index = backend index + 1. `toFrontendIndices` applies this; the
  type-to-jump match callback applies it manually. Forgetting it lands the cursor one row off on every match.
- **Selection writes go through the gestures** (`selection-state.svelte.ts`), one reactive write each; `selectedIndices`
  is read-only. `../DETAILS.md` § Selection store.
- **A pane wears the tint of the volume the path bar names** (`paneVolume.volume`), ❌ not of its `volumeId`, which says
  `root` in a cloud folder reached through the local disk. That volume's own color wins (`volume/volume-colors.ts`,
  picked in its submenu in the volume switcher, `../navigation/DETAILS.md` § "Row actions: the → submenu"), else its
  kind's tint from Settings. Tabs and switcher rows stay plain on purpose.
- **Volume colors are keyed by volume id** in the hidden `appearance.volumeColors` setting (a JSON map), so a color
  survives a restart, a remount at another path, and an unplug: nothing prunes an id that isn't listed. A saved server's
  new address moves it (`followVolumeColor`). An id is as lasting as `crates/cmdr-fs/src/volume/ids.rs` makes it: a
  mount with no filesystem UUID is keyed by its mount path, and a phone without a serial by its USB port. Decision/Why a
  setting: it's the frontend's own display state, like `indexing.silencedDrives`, and gets saving, reset, and
  cross-window sync for free.
- **Volume tint old-WebKit branch.** On Safari < 16.2 (macOS 12), `color-mix()` doesn't parse, so `volume-tint` reads
  live CSS vars via `getComputedStyle` and mixes in sRGB. A reactive `mediaTick` re-fires `$derived` callers when
  `prefers-color-scheme` flips or the `<html>` class list changes (Increase contrast); without it, dark-mode swaps
  wouldn't repaint the tint. The branch is picked once at module load via `hasColorMix` from
  `#lib/utils/webkit-compat.ts`. The modern branch mixes into `--color-pane-base-bg` (so a theme's pane background takes
  the tint); this one reads `--color-bg-primary` directly, since custom themes are off below Safari 16.4 and the hex
  source doesn't depend on how an old WebKit serializes a `var()` alias.
- **`DualPaneExplorer.svelte` and `FilePane.svelte` are on the `file-length` allowlist.** Extract before adding. Three
  ways out, each for its own kind of code: cross-cutting state goes into a `*.svelte.ts` factory, pure logic into a
  `*.ts` helper with a colocated test, and a visual part into a child component. `DualPaneExplorer` is mostly its
  `ExplorerAPI` delegate facade + factory wiring + markup: its command bodies and coordinator handlers live in the
  factories (`sort-operations`, `edge-flow-handlers`, `pane-mirror`, `key-dispatch`, `mcp-tab-action`, `swap-panes`,
  `volume-selection`, …).

  **When a child component is the right cut.** It owns a real DOM subtree and its styles, derives what it shows from
  props, and writes no pane state: every action leaves through a callback, and the pane reaches it through a typed API
  (`LocationBarAPI`). `chrome/LocationBar.svelte` and `chrome/DiskUsageBar.svelte` are that shape. A boundary that would
  only forward state it can't own is the wrong cut: a `<DialogCoordinator>` was rejected because dialogs read and write
  pane state on every path, and the same holds for FilePane's alt-view `{#if}` chain and its two list views (listing,
  cursor, selection, and rename state on nearly every prop) and for `DualPaneExplorer`'s per-pane block (`TabBar` +
  `PaneBoundary` + `FilePane`, about 30 callbacks closing over the explorer's factories and `bind:this` pane refs).
  What's left in both files is that wiring and the instance APIs (`FilePaneAPI`, `ExplorerAPI`), which can't live
  anywhere but the component's `<script>`.

## Archive browsing and editing (kind-from-path)

Pressing Enter on a `.zip` steps inside it like a folder, and a zip is WRITABLE (create/rename/delete inside, paste in,
move out). The design keeps the frontend simple: the tab keeps ONE `volumeId` — the parent drive — and `archive-<hash>`
volume ids never enter FE state, history, persistence, or MCP sync. Archive-ness is derived from the PATH; all I/O
routing happens backend-side in `VolumeManager::resolve(volume_id, path)`.

- **TWO path predicates, and picking the wrong one is a real bug** (`archive-paths.ts`), mirroring the backend's own
  pair in `crates/cmdr-archive/src/boundary.rs`:
  - `pathCrossesArchiveBoundary(path)` — AT or inside an archive (any component carries a supported suffix, or is an
    `.exe` the backend confirmed as a self-extracting RAR: `crates/cmdr-archive/DETAILS.md` § "Self-extracting RAR").
    The ENTER-IT question, for sites reading a PANE path: capability rows, the git-repo lookup, disk space, the terminal
    target, the Enter policy's already-inside check.
  - `pathInsideArchive(path)` — strictly inside (a non-empty inner path). The OPERATE-ON question, for sites acting on a
    path: Quick Look cursor-follow's longer debounce (an inner entry is copied out to preview), the rename permission
    pre-flight. The archive FILE itself is an ordinary file that must be previewed, copied, moved, and renamed like any
    other, which is the backend's rule too.

  **Why it matters, and why the frontend once got it wrong**: a single wide predicate refused Quick Look on a plain
  `.zip`. Harmless-looking until `.docx` became a browsable suffix, at which point the same predicate would have killed
  Quick Look on every Office document. A trailing slash still reads as the archive ROOT (`/a/foo.zip/` has an empty
  inner path), which the naive length check gets wrong.

  **Destination wide, source narrow.** ❗ The choice is per ARGUMENT, not per call site: a DESTINATION names a container
  to write INTO (the enter-it question, so wide), while a SOURCE is a thing being operated ON (narrow). The backend
  encodes the identical asymmetry (`create` uses `path_crosses_archive_boundary` because a new entry's parent can BE the
  `.zip`, while delete and the move source use `path_is_inside_archive`,
  `crates/cmdr-volumes/src/registry/archive_routing.rs`), and its move router (`start_volume_move`) is where it matters
  now: the frontend sends every move through `moveBetweenVolumes` and asks neither question. Pinned by the route's own
  cells (`crates/cmdr-operations/src/routing/` and `archive_edit/routing_tests.rs`), and by `archive-editing.spec.ts`'s
  F6 into an open zip pane.

- **`capabilitiesForPane(volumeId, path)`** returns the `archive` capability row when the path crosses an archive, else
  defers to `capabilitiesFor(volumeId)`. The pane's `caps` uses it (`capabilitiesForPane(volumeId, currentPath)`), so
  `hasBackendListing` / `hasParentRow` / `syncsToMcp` / `canWrite` are all true for a zip (an OOXML document included);
  a tar or 7z boundary gets the read-only variant (`canWrite: false`, `canBeSource: true` so extract-out still works).
  ⌘C/⌘X are refused separately and route to F5/F6, since archive-inner paths aren't OS-resolvable URLs. ❌ The archive
  branch never folds in the PARENT drive's published capabilities: they answer for the drive, and the pane is inside a
  file on it.
- **Every zip is writable, a DOCUMENT container (`.docx` / `.xlsx` / `.pptx` / `.jar` / `.apk` / `.epub` / `.ipa` /
  `.xpi` / `.vsix` / `.whl`) included**, and two suffix tables express that here: `SUPPORTED_ARCHIVE_SUFFIXES`
  (browsable, mirrors the backend's `format_for_name`; a test parses the Rust table and asserts set equality) and
  `WRITABLE_ARCHIVE_SUFFIXES`: `.zip`, `.cbz` (a zip its owner assembled from comic pages), and the documents, exactly
  the table's `Zip` and `Ooxml` rows (a second test pins that). A later RAR part (`x.part2.rar`) is no archive at all:
  `hasSupportedArchiveExtension` mirrors the backend's continuation rule, and both sides read
  `crates/cmdr-fs/src/archive_continuation_cases.txt`, so the rule can't drift. These lists are the VISIBLE half only:
  the backend refuses by TYPE, so an MCP or IPC caller that never sees a dialog is refused too, and read-only holds by
  construction rather than by hidden buttons. Why documents are editable, and what keeps one intact, is the backend's to
  own: `crates/cmdr-archive/DETAILS.md` § "Document containers are zips you can edit".
- **The person's edits to the table (Settings › Opening files) apply on top of it, never in it.**
  `SUPPORTED_ARCHIVE_SUFFIXES` stays the built-ins (so the Rust parity test compares like with like), and every check
  reads `nameVerdict`, the backend's rule: the LONGEST matching suffix decides, built-in or added, and a removed
  built-in there makes a plain file (`crates/cmdr-fs/DETAILS.md` § "Archive extensions the person edits"). The edits are
  the backend-shaped `ArchiveExtensionOverrides` in `volume/archive-extension-overrides.svelte.ts` (reactive, so a
  pane's capabilities redraw on an edit). The same overrides reach the backend (`setArchiveExtensions`, pushed one at a
  time with the final fold, `settings/archive-extensions-sync.ts`), so its `isArchive` and boundary resolution agree.
- **An ADDED name has no format until the backend reads its bytes**, so the write gate (`archiveReadOnlyReason`) asks
  `volume/confirmed-writable-archives.svelte.ts`: the backend's last `archiveWritability` answer per volume and path
  (`writable`, `writableDocument`, `readOnly`, `notAnArchive`, `undecided`), read-only until one says writable. The
  listing loader asks on every load inside such an archive (a refresh included, so a file replaced under its name is
  answered afresh; the backend reads its bytes once per file identity), and Enter asks before it browses one: a
  `notAnArchive` answer (bytes no archive, or unreadable: a cloud-only file) opens it as the plain file it is. No answer
  within two seconds (`ADDED_ARCHIVE_ANSWER_MS`) browses it, since the listing says when a server went silent and Enter
  can't. An edit to the lists forgets every answer. A built-in name keeps its suffix's rule.
- **A real folder may carry such a name** (`old.tar`, `Browse snapshots`), and only the backend can tell, so the listing
  loader asks `isPlainFolder` as a pane opens one, and `volume/plain-folders.svelte.ts` holds the answers (reactive).
  Every name predicate reads them and looks past such a folder, so it takes writes like any other. Until an answer
  lands, the name counts. An earlier yes stands for two seconds at most while a refresh asks again, a lost answer takes
  it back, and only the newest ask counts (`volume/ask-plain-folders.ts`): an archive may have taken the folder's place.
  A folder named so INSIDE an archive isn't asked about.
- **Why `VolumeInfo.mountIsReadOnly` still matters**: the archive pane's `volumeId` is the parent drive. A writable zip
  runs the real managed archive-edit flow, but a zip that lives on a read-only `VolumeInfo` (a locked disk image) can't
  be rewritten in place — the write guards (`file-operation-commands.ts` `readOnlyRefusal`, `transfer-entry.ts`
  `checkTransferDestinationGuard`) still fall through to the per-volume `mountIsReadOnly` refusal for that case. The
  backend `ReadOnlyDevice` rejection is the safety net behind them.
- **Edits are managed ops, not instant.** A zip mutation is a temp+rename rewrite, so mkdir/mkfile/rename inside a zip
  return an OPERATION handle, not a landed path, and copy/move into or out of a zip route through
  `copyBetweenVolumes`/`moveBetweenVolumes` (every move takes that one command; the backend's router asks the
  DESTINATION the wide question and each SOURCE the narrow one; see § "Destination wide, source narrow" above). The
  cursor lands on the new/renamed entry when the backing `.zip`'s live-watch refresh arrives (the durable
  `pendingCursorName` channel in `listing-diff-sync`, consumed on the refresh diff — no timer). `handleNewFileCreated`
  skips its open-in-editor for an archive target (the file is created async and an archive-inner path isn't editable in
  place). Deleting inside a zip is PERMANENT (no Trash inside an archive): `openDeleteDialog` forces
  `isPermanent`/`isArchive` and drops `supportsTrash`, and `DeleteDialog` shows the archive warning. The queue row for a
  zip edit is the `archive_edit` `WriteOperationType` (`file-archive` glyph, "Editing archive" label; it scans while a
  copy or move into the zip plans).
- **Navigation is nearly free.** `handleNavigate` forks on `entry.isDirectory || entry.isArchive` (a zip stays
  `isDirectory:false`; `isArchive` is backend-computed, extension-only, crosses IPC on `FileEntry`), routing in-place
  (same parent-drive volume) via `browseIntoEntry`. The Enter-behavior policy (below) runs FIRST and can divert to a
  popup or an external open before this browse arm. `navigateToParent` needs no archive branch: `parentOf('/a/foo.zip')`
  is `/a` (the containing dir), so walking up bubbles out of the archive by plain path arithmetic. The ONE
  reconciliation: `effectiveVolumeRoot` (feeds `computeHasParent`) uses `volumePath` (the parent mount) inside an
  archive, NOT the `.zip` path the backend emits as the listing's `volume_root` — otherwise the archive root would read
  as a volume root and hide its `..` row.
- **Opt-outs that `hasBackendListing:true` doesn't cover**: `git-browser-sync` skips inside archives
  (`pathCrossesArchiveBoundary` — a repo can't live in a zip); `volume-space` asks the pane volume's own mount path, so
  an archive-inner path (not NSURL-resolvable) never reaches it and the archive shows its parent's space.
- **Path bar** renders the transparent `…/foo.zip/inner` for free: `breadcrumbDisplayPath` strips the parent
  `volumePath` prefix and `enrichBreadcrumbSegments` rebuilds ancestor targets from it, both path-agnostic.
- **Persistence/restore** is archive-safe with no FE change: the tab stores `(parentDriveId, fullPath)`; on restore
  `initialization.ts::resolveVolumeId` calls `resolvePathVolume(path)`, which the backend resolves to the parent drive
  for an archive-inner path (backend test `resolve_location_inside_an_archive_returns_the_parent_drive`). A deleted zip
  falls into the existing unreachable-path handling.

Full backend routing, the LRU lifecycle, and the viewer temp-extract: `crates/cmdr-archive/DETAILS.md`.

## The virtual `.git` portal pane (kind-from-path)

The portal is the second routed kind, and it borrows the archive design wholesale: the tab keeps ONE `volumeId` (the
parent drive), the `GitPortalVolume`'s own id never enters FE state, history, persistence, or MCP sync, and portal-ness
is derived from the PATH while all I/O routing happens in `VolumeManager::resolve`.

- **`isVirtualGitPath(path)`** (`../git/path-detection.ts`) is the seam, and it's the SAME lexical test the backend
  routes on: a `.git/<category>/` segment for one of the six categories (`branches`, `tags`, `commits`, `stash`,
  `worktrees`, `submodules`). Keep the two in sync with `Cat` in `crates/cmdr-git/src/path.rs`.
- **The toggle is part of the predicate.** `capabilitiesForPane` reads `getShowVirtualGitPortal()`
  (`#lib/settings/reactive-settings.svelte`, mirroring `fileExplorer.git.showVirtualGitPortal`) before asking the path,
  because with the portal off `resolve` routes nothing and `.git/branches/` is whatever sits on disk. It's a reactive
  `$state` slot rather than a `getSetting` read: the pane's `caps` is a `$derived`, and a plain Map read would never
  recompute when the user flips the toggle with a portal pane open.
- **The row is read-only, not inert.** `canWrite: false` (every mutation method on `GitPortalVolume` keeps the trait's
  `NotSupported`), `canBeSource: true` (copying OUT is the headline feature and reads through the portal),
  `hasBackendListing` / `hasParentRow` / `syncsToMcp` all true. So F5/F6 out, the viewer, and MCP navigation work, while
  paste-in, F7, ⇧F4, F2, and delete are refused up front with the `fileExplorer.readOnly.gitPortal*` alert instead of
  reaching the backend's typed rejection.
- **Real files under `.git/` keep the parent volume's full row.** `.git/config`, `.git/HEAD`, and `.git/refs/heads/main`
  are not portal paths, so they stay editable, renamable, and deletable. That's a constraint the backend defends too; ❌
  don't widen the predicate to "any `.git` segment".
- **A `.git/` pane is writable, but its six category ROWS are the portal's** (`rowIsServedByGitPortal`, in
  `volume/row-capabilities.ts`). `worktrees` and `branches` stand in for git's real folders at the same path, so
  renaming the row would rename git's own folder and break every linked worktree (#529). F2 refuses it with the portal
  alert (`file-operation-commands.ts::startRename`), and `rename-flow.svelte.ts::activateRename`, which every activation
  passes (click-to-rename, a chained step, the Move dialog's in-place rename), refuses it again with the portal message
  as a toast. Multi-rename can't see its rows synchronously, so its Start refuses in the backend
  (`apps/desktop/src-tauri/src/multi_rename/app_host.rs`'s `rename_place`, `ReadOnly`).
- **No own tint, no breadcrumb special case.** A portal pane lives on the parent drive and shows that drive's tint, the
  same way an archive pane does, so `git-portal` is a capability kind only. The path bar renders
  `…/repo/.git/branches/main/src` for free (`breadcrumbDisplayPath` strips the parent `volumePath` prefix), and
  `../navigation/path-segments.ts::splitPathSegments` already colors the `.git` segment and everything after it with
  `--color-git-portal-text`.
- **`effectiveVolumeRoot` needs no branch.** The portal volume's root is the repo's `.git`, which is always a strict
  ancestor of a portal path, so `..` shows and `navigateToParent` walks back out by plain path arithmetic.
- **Size sort is refused on a `commits/` list past 5,000 commits**, with an info toast: most rows there never get a
  files-changed count to sort by. `sort-operations.ts::refusesSizeSort` is the one choke point for keys, header clicks,
  and MCP; it reads the backend's answer through `git/commit-count-fill.ts::commitSizeSortLimit`.

Backend routing, the overlay that decorates the `.git/` root listing, and the repo cache: `crates/cmdr-git/DETAILS.md`
and `crates/cmdr-drives/src/git/DETAILS.md`.

## A restic repo's snapshot view (kind-from-path)

The third routed kind, built like the portal: one `volumeId` (the drive holding the repo), restic-ness from the PATH
(`../restic/path-detection.ts`), every I/O routed by `resolve`. The `restic` row is the `git-portal` row: read-only,
copy-out as the restore, no deleted-folder poll. Two differences: there's no toggle, and `..` at the view's top must
walk back to the repo folder, so `has-parent.ts::effectiveVolumeRootFor` gives every routed kind the drive's mount as
its root (the listing reports the view folder). Wording, the row's icon, and index progress: `../restic/DETAILS.md`.

## `..` out of a server's top folder

Every server kind's top folder leads up to where the person found it, through ONE seam,
`top-folder-parent-pane.svelte.ts`: a share list → the Servers list on its row, an SMB share → its share list on the
share (`../network/DETAILS.md` § "`..` out of a share's top folder"), an SFTP, WebDAV, or NFS place and an S3 account's
root → the Servers list on its row, and an S3 bucket opened as its own place → its account's bucket list on the bucket.

- **Rust says where, on every listing** (`listing-complete`'s `topFolderParent` and `atVolumeTop`, and `listing-error`'s
  `topFolderParent` for the error screen; `crates/cmdr-network/DETAILS.md` § "`..` out of every server's top folder").
  ❌ No `if s3` / `if sftp` in the pane: the one kind-shaped answer is Rust's `switch`. A share leaves through its share
  list's door (the arrival lands on the share by name and raises the hint), every other `..` by path: in place
  (`loadDirectory` with `selectPath`), or onto another volume (`onVolumeChange`, exact, with the row queued as the tab's
  landing in `restored-landing.svelte.ts`, which the new volume's first listing of that folder takes).
- **The switches**: a share list's `..` always shows; a share's follows its own switch over
  `network.showShareParentRow`; every other one `network.showServerParentRow` (Settings > File systems > Servers). Off,
  the top folder is a root: no `..` row, and Go to parent does nothing.
- **The answer is per folder**: `listing-loader.ts` notes it BEFORE the rows land (so the row is in their first frame
  and no index shifts), and a listing of another folder says nothing about the current one.
- **The `..` row leading out is no folder**: no drop target, no file menu, and the MCP mirror names where it leads
  (`has-parent.ts::parentRowPath`). ❗ `parentOf('smb://x')` is `smb://x/`, its own root (`#lib/path` floors a scheme
  URL at its authority): never ask the grammar where a server's `..` goes.
- **The row names where it leads** (`rowName`, to a screen reader; the row still shows `..` in Full and Brief): "Back to
  Servers" (`fileExplorer.network.share.parentRowName`) for the Servers list, else "Back to {placeName}"
  (`fileExplorer.list.parentRowNameBackTo`), a share list named by its server's label (`share-list-label.ts`), any other
  list (a bucket's account) by its volume's name. Read off Rust's answer alone, ❌ never the kind: FilePane hands it to
  `list-kind-words.ts::listWordsFor` as `parentRowName`, which both views pass to `file-row-a11y.ts`.
- **The error screen's way up**: its "Go to parent folder" button follows the same `navigateToParent`, so a refused top
  folder (a bucket the key may not list, a share list that refused) still leads up. Regression anchor: David's QA,
  2026-11-26, a refused bucket's screen had only Back and Home.

## A server's share list (kind-from-path)

The `network` volume at `smb://<server>` (exactly one authority, no share) is the `share-list` kind; `smb://` stays the
`network` kind (the Servers list, a listing too: `../network/DETAILS.md` § "The Servers list as a listing"), and a
share's own `smb://<server>/<share>` is `network` too (a share is mounted, never listed). The ONE routing rule is
`#lib/servers/share-list-path.ts::isShareListLocation`, which `capabilitiesForPane` answers from; ❌ no other site reads
the path as a share list. The listing is the backend's (`SmbServerVolume`, `crates/cmdr-network/DETAILS.md`), so the
pane renders the standard list.

- **The row**: a real listing with a `..`, mirrored to MCP, and nothing else: no writes, no source, no index, no poll,
  no tags. `canBeSource: false` greys only the F-key bar, so each verb refuses at its own seam: pane-side writes in
  `file-operation-commands.ts::readOnlyRefusal`, anything landing in it (and on a share's ROW, the `network` kind) in
  `transfer-entry.ts::checkTransferDestinationGuard`, and anything taking rows out in the ONE source guard
  `transfer-entry.ts::checkTransferSourceGuard`, called by the F5/F6 opener (`showTransferDialog`, MCP typed `source`),
  ⌘C/⌘X (`clipboard-operations.ts`), and a drag's start (`../drag/drag-drop.ts`), worded per kind (the Servers list says
  servers, a share list says shares: `notASourceAlert`). A move asks `checkMoveSourceGuard`, which also refuses a
  read-only place (inside a `.dmg` or a tar, a git snapshot, a read-only disk), whose originals can't go, but ❌ no
  camera over MTP (one that takes no new files may still delete). MCP `initiate_rename` on a share list goes to the
  pane's rename (which refuses it typed) instead of Edit server (`file-handlers.ts`).
- **The footer**: `SelectionInfo` with no disk space (`pane-footer.ts` takes the routed kind): no server answers a space
  query, so the usage bar would sit empty, reading "0% full".
- **`..`**: the share list's listing says it leads to `smb://` with the cursor on that server's row, found BY PATH
  (`selectPath`, Rust's `find_path_index`: the row reads the server's friendly name, its path is the share list's), and
  `FilePane.navigateToParent` (and the `..` row's activation) follow it in place (§ "`..` out of a server's top
  folder").
- **A restored share-list tab lands on its server**: `app-status-store.ts::restoreShareListLocation` brings it back as
  the Servers list (❌ never the share list: nothing lists at launch, #324) and hands the share-list path over in
  `LoadedPaneTabs`' `landOnServerByTabId`; `initialization.ts` puts it on the tab as its landing, and the pane's first
  listing of `smb://` selects that row by path (`restored-landing.svelte.ts`). History Back from a share list restores
  the cursor like any folder's.
- **A tab switched back onto a share list shows that server's shares** (#1412): the share list is the tab's own path, so
  the fresh pane `{#key activeTabId}` mounts lists `smb://<server>` like any folder, with ❌ no host kept on the pane to
  lose. It asks for no sign-in on its own (no door's arrival). Pinned by `file-pane-share-list.svelte.test.ts`.
- **Never remembered**: `persistence-subscriber.svelte.ts` records no share list as `network`'s last-used path, and a
  switch to the Servers list is always `exact` (`navigate.ts::switchVolumeArm`), so the background "better path"
  correction never trades it for a remembered or other-pane share list (each would be a dial). ❗ It used to ride on "no
  listing, no correction", which stopped holding once the Servers list became a listing. Pinned by
  `navigate.arms.test.ts` ("selecting Servers from a share list…").
- **Every door is a path**: the Servers rows, the add-server hand-off, the mirror, `..` out of a share's top folder,
  go-to-path, MCP `nav_to_path`, and history all send the pane to `smb://<server>`. A door that has more to say queues
  the pane's ARRIVAL first (`share-list-arrival.svelte.ts`: a share to mount, the share `..` came out of), kept per pane
  because a pinned tab opens the list in a new pane component (its `..` lands on the share and shows the hint, pinned by
  `share-list-pane.svelte.test.ts`, #1412), spent once the list lands, and dropped the moment the pane is anywhere but
  where it was queued from or for (cmdr-reports#7). ❌ No door threads a host or a share through the navigation. A
  landing is matched by `sameShareList`, ❌ never byte-for-byte: Rust spells the root `smb://<key>/`. The mirror
  (`pane-mirror.ts`) RE-READS the source's cursor row before naming the share: the displayed copy runs a debounce behind
  a move. The Servers list commits through the switch arm (`onVolumeChange`, `exact`) and loads like any folder.
- **Enter mounts** (`share-list-pane.svelte.ts::openShare`, ahead of `entry-activation.ts` in `handleNavigate` and the
  tool open): the share-mount controller, with no credential of the frontend's own (the backend signs in with the
  server's session credential). Its states render through the ONE `RemoteConnectView`, in FRONT of the error and list
  arms, and the key router's first arm hands it every key while it's up (`share.back` cancels or steps back, the rest
  are dead, so Enter on a retained row starts nothing); one mount at a time. A refused mount's sign-in sheet opens over
  the calm `signed_out` state, and cancelling it STAYS there with focus on its Sign in (`RemoteConnectView.focusSignIn`,
  through the same `focusSignIn` dep the error screen uses; the state's action row is pane chrome), as a refused
  listing's does below. ❗ A refusal belongs to the share list the mount was asked from, and the pane can leave while
  the mount or its sheet is still out (an agent moves it): the refusal then goes with `reset`, however late it comes,
  and the sheet's answer is mounted on the server it was asked for, ❌ never on the one the pane shows by then.
- **A sign-in refusal** (`shareListSignIn`) is the calm error screen: no assertive alert, the server by its friendly
  label, Sign in (`share-list-sign-in.ts::askToSignInToList`, then Retry), no Try again. It's final like an access
  refusal (`#lib/error-messages/access-refusal.ts`): ❌ never the existence probe, whose cache-only "no" walked the pane
  up to the Servers list. The sheet also opens on its own, ONCE, for a listing the person started: a door's arrival or a
  `navigateToPath` (a navigation, Retry, an account door) arms it; a tab coming back, a repaint, or a re-list nobody
  started asks nothing (servers principle 4). Cancelling it STAYS on this screen with keyboard focus on Sign in
  (`ErrorPane.focusSignIn`; Enter asks again, ⌘[ goes back): it's the honest "you're not signed in" place, and a cancel
  that left for the Servers list made it unreachable. The screen's action row is pane chrome (`data-pane-chrome`), so
  the explorer's focus guard and the sheet's focus restore both leave a focused button there.
- **The kind's words** (`list-kind-words.ts` → `../views/list-words.ts`, plain props): the Ext column headed Description
  with each share's description in it (`extCellText`), the empty list pointing at the path bar's account, and the footer
  counting shares. The path bar names the server by its label (`breadcrumb-bar.ts`), then its account
  (`ShareListAccountChip.svelte`), which also hosts a share row's menu: a right-click or `⌃⏎` on a share list opens
  `row-menu.ts::shareRowMenu` there, ❌ never the native file menu.

Decisions (David, 2026-11-25), each with its why:

- **❌ No `if share` in the views or the engine.** `FullList`, `BriefList`, `SelectionInfo`, and `cmdr-listing` take the
  kind's words as plain props; everything share-specific hangs off a seam that already branched per kind. Why: the share
  list used to be its own hand-rolled list (cursor, `..`, landing, MCP push, header buttons) that drifted from the file
  list; a kind check inside a view would start that drift again.
- **The description is the Ext track, headed "Description"**, measured like any Ext cell (restic's precedent): one cell
  rule and no new column machinery. Two kind words size it for prose: `extIsProse` lifts its cap from an extension's
  (~11 characters) to a sentence's (~33, `PROSE_CAP_SAMPLE`), so "System default share" shows in full, and
  `rowsHaveNoDates` drops the always-empty date track (`fitFullListColumns`'s `hasDates`), handing its room to Name and
  Description. `rowsHaveNoSizes` drops the Size track the same way (`hasSizes`; cells, header, and the row's accessible
  name): a share row can never carry a size, since the `network` volume is unindexed (`share_list_volume.rs`) and a
  share row's `smb://` path matches no index's paths, so Size only ever said `<dir>`. Brief needs nothing: it has no
  Size cell, and a share row's hover tooltip has no size line to show.
- **Escape doesn't leave a share list**: on a file list Escape never means "parent", so the share list follows the list.
  Backspace, `⌘↑`, and `..` leave it. `share.back` (Escape, Backspace, `⌘↑`) lives on only for the mount controller's
  wait and refusal, off the palette.
- **An empty share list gets words only, ❌ no Sign in button**: `EmptyFolderState` is a `pointer-events: none` overlay
  with no tab stop in both views, so a button there would break the focus model. The words point at the path bar's
  account, one click away, and the row menu and palette are the other doors.
- **The share-row menu is the house `Menu`, ❌ not a native popup**: the account items then have ONE vocabulary
  (`row-menu.ts`) in all three doors, and hosting it in the chip's `openMenu` means `isHeaderMenuOpen()` suppresses pane
  keys with no second source of truth. The standard file menu (Copy, Delete, Reveal…) would be wrong on every item.
- **Selection is allowed, but no operation takes a share list as source or destination**, and every verb refuses with
  words at its seam before a dialog opens or a backend write starts (typed for MCP).

## Enter-behavior policy (archives and bundles)

Pressing Enter on an archive or a macOS app bundle (`.app`/`.bundle`/`.framework`) is a three-way choice: browse inside,
open in the default app, or ask. The decision is a pure function; the UI is a small popup.

- **`archive-enter-policy.ts` is the pure resolver**:
  `resolveEnterPolicy(entry, behavior) -> 'browse' | 'open' | 'ask' | null`. `null` means the entry is an ordinary
  file/folder (the caller does its normal open/browse). Zip archives default Ask (matched off `entry.isArchive`, so
  tar/7z join automatically when the backend flags them); bundles default Ask (matched by directory extension);
  Office/app packages, comic books, disk images, and installer packages
  (`.docx`/`.xlsx`/`.pptx`/`.jar`/`.apk`/`.cbz`/`.cbr`/`.cb7`/`.cbt`/`.dmg`/`.iso`/`.pkg`) default Open (the documents
  row's list; a built-in there must be one the backend flags `isArchive`, or Browse would quietly launch). The actions
  come in as a per-format map; `enterBehaviorFromSettings(getSetting)` builds it by walking the format list, so the
  resolver stays a pure leaf and a new format is read for free.
- **A `.dmg`, `.iso`, or `.pkg` sits in the documents row** (David's call for the `.dmg`: Enter opens it, as always, and
  `⌘↓` steps in). One Cmdr can't look into gets an "Open in app" button on the error screen, wherever inside it the pane
  was headed: `opening/open-unreadable-in-app.ts`.
- **Each row's extensions are a list the person edits** (Settings › Opening files). The built-ins live ONCE, in
  `opening/archive-extension-lists.ts` (the zip row's are the browsable suffixes the documents row leaves over), with
  the pure parse, fix, check, diff, and fold. The stored value is a DELTA per row (`behavior.archiveExtensions.<row>`:
  `+ktmod`, `-cbr`), so a built-in a later release adds still reaches someone who edited their list. The live lists sit
  in `opening/archive-extension-state.svelte.ts`, fed in every window by `settings/archive-extensions-sync.ts`, which
  also hands `toOverrides` to the boundary checks above. The documents matcher takes only a file the backend flags
  `isArchive` (a name in the row it doesn't browse is a plain file), and picks the row holding the LONGEST extension a
  file name ends with, so `x.tar.gz` follows `tar.gz` even when someone moved `gz` to the documents row. A removed
  built-in is a plain file (the backend stops flagging it `isArchive`); moving one between the two archive rows is a `-`
  in one and a `+` in the other, which the backend fold treats as neither added nor removed. The bundle row is
  frontend-only.
- **A format IS its setting.** Each descriptor carries a `settingId` (`behavior.archiveEnter.zip` / `.ooxml` /
  `.bundle`), which is the whole answer to "can the user configure this format?" — there is no second `configurable`
  flag to disagree with it. `archive-enter-policy.test.ts` asserts parity both ways: every format names a registry entry
  whose default and options match it, and every `behavior.archiveEnter.*` entry belongs to a format. Adding `tar` means
  adding both halves, or the test is red.
- **❗ `ARCHIVE_ENTER_FORMATS` is ordered by MATCH SPECIFICITY, not by display order.** `classify` is first-match-wins
  and the zip matcher is the broadest predicate there is (`isArchive === true`), so `ooxml` — a strict subset, since an
  Office file is a zip — must precede it. Once the backend flags `.docx` as an archive, a zip-first order would swallow
  every Office document into the zip row and the Office documents setting would silently stop working. A test pins the
  order with a `.docx` carrying `isArchive: true`.
- **`resolveActivation` (`entry-activation.ts`) is the decision chain, with no side effects**: `handleNavigate` acts on
  it, and `open_under_cursor`'s question reads it, so what a tool asks about can't drift from what Enter does.
- **A link the listing left unfollowed** (the Full Disk Access question was open, `crates/cmdr-local/DETAILS.md` §
  "Following a link") reads `launch` here; `handleNavigate` and `openForTool` look at its target first
  (`link_target_is_dir`) and browse a folder like any link to one.
- **`handleNavigate` consults it before the browse arm**, but only when NOT `pathInsideArchive(entry.path)` (a file
  inside a zip opens through a working copy, `workingCopyVolumeOf`; in any other archive the viewer shows it). `ask` →
  `enterMenu.openFor`; `open` → `openEntryExternally` (`default-app-open.ts`, i.e. LaunchServices — a `.zip` opens in
  the OS archive tool, a `.app` launches); `browse` → falls through to `browseIntoEntry`. On the search-results snapshot
  pane the popup is skipped (opening any real entry switches volume first via `goToRealEntry`).
- **Two commands skip the policy, so a person is never stuck with one answer**: Browse inside (`nav.browseInside`, `⌘↓`
  / `⌃PgDown`, `Ctrl+PageDown` off macOS) steps into anything `canBrowseInside` (folder, bundle, `isArchive`, redirect),
  a later RAR part through its first part, and opens anything else as Enter does, so Finder's `⌘↓` keeps opening a plain
  file. Open in app (`nav.openInDefaultApp`, `⇧⏎`) always launches (never the `..` row). Both live in
  `entry-activation.ts` (`browseInside` / `openInDefaultApp`), reach the pane from its key router and from the palette
  (`browseInsideCursorItem` / `openCursorItemInDefaultApp`), and sit under Open in an archive's right-click menu
  (`cmdr-menu`'s `FileMenuFacts.is_archive`).
- **`enter-menu.svelte.ts` (`createEnterMenu`) holds the popup state**; `enter-menu.ts` builds the items and computes
  the cursor-row anchor. The menu (`lib/ui/Menu`) is **portaled to `document.body`** so the explorer's `onfocusin` focus
  guard (`key-dispatch.ts`, which only exempts `[role="dialog"]`) doesn't yank focus off the `role="menu"`; on close the
  controller calls `restoreFocus` (`onRequestFocus`), which re-focuses the explorer container so keyboard routing
  resumes. `Configure…` deep-links to `openSettingsWindow('enter-menu', ['Behavior', 'Opening files'])`.
- **Settings** live in `settings/sections/OpeningFilesSection.svelte`: three registry-driven `SettingRow` +
  `SettingToggleGroup` rows over the three ids, each followed by its extension list (`ArchiveExtensionsField`, see
  `settings/sections/DETAILS.md`). Each Enter row's search terms list its format's extensions from
  `enterFormatExtensions` (the classifier's own live list, through the registry's `liveTerms`; the list itself shows
  only in the field below), so a search for `cbz` lands on the documents row, and one for an added `ktmod` too. Under
  the zip and documents rows, `ArchiveEnterHint.svelte` names the live escape key(s) for the row's current setting (Open
  in default app under Browse, Browse inside under Open, both under Ask; `archive-enter-hint.ts`), and drops a key
  nobody bound. Installs from before the split are carried over by settings migration 5 (`settings/settings-store.ts`),
  which unpacks the old `behavior.archiveEnterBehavior` JSON blob into the three keys and deletes it.

### The openable badge

`opening/openable-badge.ts` marks, on the file icon, what Cmdr opens as a folder, by the same classes as Settings >
Opening files' rows: `archive` (the Archives row's `isArchive`, plus an `.exe` in `confirmed-sfx-archives`) and
`package` ("Documents and packages", `ooxml`). Bundles get none: they're folders already.

- **Decision: no listing-time probe for `.exe`.** Telling a self-extracting RAR from a program reads up to 1 MiB, so an
  `.exe` gets its badge only after Enter's probe (or a listing into it) confirmed it this session.
- **The tooltip names the key that opens it as a folder NOW**: Enter when `resolveActivation` says `browse` (the row set
  to Browse, or a pane already inside an archive) or the entry is a confirmed `.exe` (Enter probes, then browses,
  whatever the Archives row says), else Browse inside's key (⌘↓), which always browses; the other key when the first is
  unbound, else the command's name. Search-results panes aren't modeled (Enter browses there too, so ⌘↓ is still true).

## Compare directories (⇧F2)

`selection.compareDirectories*` (⇧F2 and two variants) is Total Commander's "Compare directories":
`compare-directories.ts` asks the backend (`crates/cmdr-listing/src/compare.rs`, where the matching rules live) which
rows each pane should select, replaces both selections with the answer (plus each pane's own `..` offset), and says what
happened in a toast. What the user should know, and the copy says: it compares only the files directly in the two
folders, by name and the listed modification time or size, never contents and never subfolders, so "nothing to select"
is worded per mode and promises no more than that.

- **`pane-row-state.ts` owns each pane's applied row revision and view gate.** Initial rows have sequence zero; loading
  buffers transitions until the initial cursor and selection are installed. `DirectoryDiff.batches` preserves each
  `{fromSequence, sequence, totalCount, changes}` transition. Apply only a batch whose predecessor is the applied
  revision, synchronously install its count/cursor/selection, then advance the revision. Buffer out-of-order successors,
  ignore already-applied endpoints, and never flatten changes from different row spaces or treat a gap as applied.
  Scrolling, fetching, and throttled rendering are effects after the logical installation, not prerequisites.
- **Sorting and hidden visibility share one serialized gate.** Gate before requesting IPC. Each request supplies the
  exact applied sequence and freshly captured selection. Both commands return an atomic `ResortResult` with sequence,
  count, cursor, and selection. Install the response synchronously, then drain buffered successors. A typed `changed`
  refusal drains applicable diffs and recaptures the selection before a bounded retry; it never relabels stale indices
  with a newer revision. Navigation, replacement, and disposal invalidate the response.
- **Comparison needs two ready, identical pane objects.** Backend `settled` means the cached visibility matches the
  request; it does not assert that frontend rows have caught up. Both applied sequences must match the result. Readiness
  excludes loading, view changes, gaps, operation tracking, and async row work. Apply both selections in one synchronous
  turn. Retry unsettled revisions using `COMPARE_RETRY_DELAY_MS` / `COMPARE_ATTEMPTS`, then warn. A local view
  generation drops answers overtaken by reconfiguration, including hidden off/on ABA; per-pane request tokens make the
  latest comparison mode win. A `gone` listing stays quiet; `timedOut` / `internal` toast.
- **F5 / F6 / ⌥F5 / ⌥F9 wait for settled rows; they never drop the press.** `transfer-dialog-opener.ts` reads a
  selection only once the rows are ready (`whenRowStateReady`, event-driven: row-state answers waiters from its own
  transitions, and `FilePane`'s `$effect` calls `recheck` when loading, the listing, an operation snapshot, a pending
  rename cursor, or hidden visibility changes). A view generation that moves during the build means a rebuild over the
  same listing. All of it fits one `ROW_SETTLE_BUDGET_MS` (3 s). A budget run out, a selection that vanished, or a
  different listing ends in `announceRowsStillSettling` (`operation-start-gate.ts`): a toast, plus a failed round-trip
  for MCP. Its words follow what held the rows: real churn (or rows that moved) reads "still updating" as an info toast;
  anything else means the pane never got ready, so a warn toast says to reopen the folder, which resets the row state
  (ERR-MESYQ called "still updating" on two idle two-file folders inappropriate). A press on a selection never falls
  through to the cursor row. The silent return this replaced was the top Linux E2E flake (12 of 17 retry-rescued flakes
  in 109 CI runs, #557). The refusal's log line names what held the rows (`PaneRowState.unsettledBy`: `loading`,
  `viewChange`, `asyncWork`, `operation`, `diffGap`, …), because ERR-VC6Q7's five refused F6 presses came with an idle
  backend and nothing said which condition never cleared. Duplicate, Multi-rename, and the selected-paths read still
  return quietly on unsettled rows.
- **A key typed while a file command waits belongs to that command, ❌ never to the pane.** "F6, Enter" is Total
  Commander muscle memory, and ERR-MESYQ's Enter landed while F6 waited, so the pane OPENED the selected files. Every
  command of a person's that awaits something before its dialog or start runs through `pendingPressKeys.run`
  (`file-operations/pending-press-keys.ts`): F5 / F6 / ⌥F5 / ⌥F9, F8 / ⇧F8, New folder, New file, Change attributes,
  Duplicate, paste, a drop, ⌃M, ⌃T, and F2 on a folder (its home-folder guard). ❗ A new one must too, and asks
  `waiting.goOn()` right before it opens or starts. `key-dispatch.ts` hands the keys there first and claims them. An
  agent's or a guarded command neither holds nor is held. One `PendingPressKeys` per explorer, made in
  `DualPaneExplorer`.
  - **Escape ends the press**: no dialog, no operation, and no "still updating" toast if the rows never settled either.
    ❌ Not in the dialog: with "Skip confirmation" on none shows, and F5 or F8 then Escape once started anyway. It beats
    Enter whichever came first, and a command after it is a press of its own.
  - **Enter confirms a transfer dialog or a trash, and nothing else.** It reaches the dialog as `queuedKey`.
    `TransferDialog` waits for the destination check's first answer (`whenAnswered`), so a folder that takes no writes
    stops it at the red notice; `DeleteDialog` ignores it whenever it reads as permanent: ❌ an unseen dialog never
    confirms what nothing undoes. With the confirmation skipped it adds nothing. Everywhere else it's swallowed: a name
    or a change nobody saw needs a real answer, and promised files (a browser image) land at a moment nobody can time a
    key to. After ⇧F8 Shift may still be down, so a non-transfer press takes ⇧Enter too, confirming nothing.
  - **F2 is the Enter that starts in the background**, for the two dialogs with that key: a transfer (a drop's too) and
    a trash. It reaches them as `queuedKey: 'F2'` and takes the dialog's own F2 road, so the red notice stops it and a
    permanent delete ignores it. The first of Enter and F2 wins; with "Skip confirmation" on, the operation starts in
    the background straight away. It's the dialogs' fixed key, ❌ not `file.rename`: a pane that can't rename (search
    results) can still take it. But File > Rename's accelerator is the same key by default, so one press can come by two
    roads. While such a press waits it claims the menu's (`#lib/commands/menu-claims.ts`, only while Rename's menu key
    IS F2), and a held keydown is noted with the dispatch core's dedup, so the second half counts for nothing even when
    it lands after the wait. `swallowHeldKeyRepeat` eats the rest of a long press. ❗ Any of the three missing opens a
    rename editor on the cursor file. Every other command drops F2, and a rebound Rename key is dropped by all of them.
  - **Letters typed for New folder or New file are the name** (`typedName`), Space included, so "F7, foo" neither jumps
    nor toggles a selection. The dialog opens on it as if typed over the selected pre-fill: caret at the end, validated.
    Backspace edits it (alone, it erases the pre-fill), and what follows an Enter is dropped, or it would edit a name
    the person had finished. A printable key is type-to-jump's (`isPrintableKey`), plus what macOS types with ⌥ (`@` on
    a Swedish keyboard): left out, `foo@bar` became `foobar`. A dead key's accent is lost (´ then e gives `e`), since
    only a field composes. ⇧Space is a space here, whatever it's bound to. No key falls between the wait's end and the
    field's focus: the mount and `NewEntryNameField`'s `tick` are microtasks, so no keydown runs between them (pinned by
    `dialogs/DialogManager.typed-name.svelte.test.ts`). ❌ Don't put a timer, a frame, or an IPC call in that stretch.
  - **A second command starts nothing.** F5 / F6 / ⌥F5 for a waiting transfer are held in order as `queuedOperations`
    and run as if pressed in its dialog (F5, F5 selects the name; F5, F6 is a move;
    `file-operations/transfer/DETAILS.md` § "The operation keys inside the dialog"), unless an Enter or F2 came first,
    whose confirm they'd change. Every other pair (F5 then F8, F8 twice, F7 then F2) drops the second: ❌ never turn one
    kind into another, and with "Skip confirmation" on the held operations are dropped too. Held as COMMANDS, so the
    key, the F-key bar, the palette, and the menu all count, behind the dispatch core's keyboard-and-menu dedup (❌
    don't hold them in `key-dispatch.ts`: the menu's half of one press would count again).
  - **Nothing stacks**: `goOn` asks the operation-start gate again, for a dialog something else opened meanwhile. ❗
    F2's guard asks `isCalledOff` instead: a chained rename runs it with its last editor still open, which that gate
    counts as a dialog, so arrowing onto a folder would refuse its editor.
- **Async continuations are not row installations.** Operation name and pending rename lookups hold async-work leases,
  capture listing/generation/revision/work tokens, and validate the backend revision before writing. Compare selections,
  clearing an operation snapshot, reconfiguration, and disposal invalidate old work. Pending rename still allows the
  synchronous selection remap; reconfiguration clears its cursor intention.
- **The in-flight counters belong to one listing.** `asyncWork`, `pendingViews`, and the view queue start over on
  `reset` (every listing change), and a lease or view change taken before it releases only its own lifetime's count. A
  lookup or re-sort still out for the folder the pane left used to hold the NEW folder unready, and queue its re-sorts
  behind the old answer (ERR-VC6Q7's suspect for five refused F6 presses on an idle folder). Pinned by
  `pane-row-state.test.ts` § "work for a listing the pane has left".
- **F5 resolves selected paths and counts under one lock.** `transfer-operations.ts` reads the selection (or the cursor
  row) through `readPressedRows` within the press's `ROW_SETTLE_BUDGET_MS` (`TransferContext.deadline`), and a refusal
  fails an MCP F5/F6 round-trip (`TransferContext.mcpRequestId`). The caller also rejects replaced/navigated panes.
- **Every read of a selection is revision-checked; there's no unchecked read by row number.** F5/F6, F8 / ⇧F8
  (`getDeleteSelection`), ⌘C / ⌘X, a selection drag, the context menu, tags, and copy-path all read the press through
  ONE helper, `pressed-rows.ts::readPressedRows`; Services resolves through `Listings::selection_snapshot` in Rust. Why:
  a watcher insert above the selection reaches the backend before the pane hears the diff, and the old row numbers then
  name the neighbor, so a delete, cut, or drag acts on a file nobody picked. Commands on the CURSOR row read through its
  sibling `readCursorRow`, the same loop (§ "A command that ACTS on the cursor row").
- **A name turned into a row number is checked before it's written** (`settled-rows.ts`). A file added or removed
  between the lookup and the write shifts the rows below it, so an agent's `select` for `list.txt` once took `plan.txt`
  and answered OK (#2260). `applyToCurrentRows` captures the revision, looks up, has the backend confirm it, checks the
  pane, and writes in that same turn; ❗ read the pane's own selection inside `apply`, never before the lookup.
  `applyOnceRowsHold` repeats it within `ROW_SETTLE_BUDGET_MS`, waiting out a re-sort (which lands with the selection it
  was sent). MCP `select`, `move_cursor` by name (so `rename` too), and the tab-switch cursor restore use it, and
  select-all in a folder with a view row (`overlay-rows.ts`). Rows that never hold still write nothing: a tool answers
  with an error, ❌ never OK, and a person's ⌘A says the selection didn't change (`announceSelectionUnchanged`). The
  gradual deselect batcher shares the single try. A server's share list finds the share a door asked to mount this way
  too, or a share appearing between the lookup and the read got mounted in its place. The cursor restore gives up once
  the cursor has moved: by then a person moved it.
- **Every tool that writes a pane's selection or cursor starts with `settleForTool`** (`mcp/pane-flush.ts`), row
  numbers, `all`, and `count: 0` included: it waits out the load and any view change, since that lands with the
  selection and cursor it was sent and undoes whatever was written before it. It answers the deadline for the write,
  inside the tool's 5 s round trip: a write after that would change the selection once the agent had already heard it
  didn't work. Out of time is the typed refusal `rowsUnsettled`.
- **A row number from a tool is checked against the rows' revision** (`PaneRowState.getRevision`, #2284), in the same
  turn as the write; an old one is the typed refusal `rowsChanged`, with nothing touched. Same revision, same file on
  every row. It moves when a listing starts or lands, a sort, filter, or hidden-files switch lands on OTHER rows (the
  backend's sequence moved: the hidden-files check every landing folder makes, and a refused filter, change none), a
  diff adds, removes, or moves a row, the `..` row comes or goes, or a search result changes its row. A search that only
  finds more at the end keeps it: it can run for minutes, and a name several results share leaves only the number. ❌
  Not `generation` (moves as a view change starts, with the old rows still on screen), ❌ not `sequence` (a growing
  download moves it without moving a row, and an agent could never use a number in that folder), and ❌ not the state's
  top-level `generation` (every push of either pane, the cursor's included). Each one is a random number, so it matches
  in no other pane, tab (a switch rebuilds the pane), or run of the app (an agent can outlive one). ❌ Not a count: an
  agent given some folders would read how often rows moved in the others (#1994). `pane-mcp-sync` pushes it only with
  the rows it names, so a folder that never holds still shows its rows with no revision.
- **A tool's `select` ends the running operation's hold on that pane's selection** (`operation-hold.svelte.ts`).
  Otherwise the next diff selects the operation's files again after the tool said OK. When the operation ends it finds
  `released` and neither clears nor restores the selection: clearing it left `initiate_delete`, `initiate_compress`,
  `initiate_change_attributes`, and `multi_rename` with the cursor's file, which nobody named. It finds the same once
  the pane left the folder and came back, or a tab switch rebuilt it: what's selected by then was selected since. A
  background start never held the selection, so it drops the one it was pressed on through its own
  `dropSelectionAtBackgroundStart`.
- **A `changed` refusal waits, it doesn't refuse.** In a busy folder (a download running) the watcher fires every few
  hundred ms, and refusing outright turned about a quarter of presses into a toast. `readPressedRows` retries every
  `PRESS_RETRY_MS` (100 ms) within `ROW_SETTLE_BUDGET_MS` (3 s), and only the budget running out shows the
  rows-still-settling toast (`operation-start-gate.ts`; an MCP caller hears a failed round-trip). ❗ Each attempt
  re-reads the selection, cursor, and applied sequence FROM THE PANE, which carries its selection through every diff it
  applies, so the rows name the same files in the newer revision; ❌ never resend the first attempt's row numbers. A
  press whose shape changed meanwhile (another listing, a selection that appeared or vanished) is refused. The context
  menu then opens no menu (❌ never shrinks to the right-clicked row: a Delete of ten files would become one), and
  Services hands over nothing rather than the cursor row.

## The Open with menu

⌃O (`file.openWith`, macOS only, #2019) opens the selection, else the cursor's row, in an app picked by one key.
`opening/open-with-menu.svelte.ts` is the menu, `opening/open-with-rows.ts` the rows it opens, `OpenWithMenu.svelte` the
thin render over the house `Menu`. What it lists and what a pick does is the backend's (`src-tauri/src/menu/DETAILS.md`
§ "The Open with menu").

- **Order**: remembered apps, last used first; the others macOS offers; "Other…". Digits 1–9 go down the apps, 0 is
  "Other…", and an app's letter picks it wherever it sits. A letter never reorders.
- **The menu goes up before the apps are known**, since LaunchServices can be slow. The remembered apps come on their
  own and work at once; macOS's come in below. ❗ macOS's wait for the remembered ones, or a digit would change its app
  under a finger.
- **⌃O and a letter is one gesture.** A digit, letter, or Enter typed before the menu is up, or before its app is
  listed, is kept (the first one only) and pressed once it can be. While the rows are being read, `holdKey` takes the
  keys on the window, so they never reach type-to-jump, and Escape calls the menu off. The cursor sits on no row until
  an app is in: "Other…" is the only one, and an early Enter would open its panel.
- **One press, two roads.** The File menu can bring the press that the open menu just took. The dispatch core's guard
  never sees a key an open menu takes, so `onKey` notes it there itself (`dispatch-dedup.ts`); otherwise the menu would
  open again as it closes.
- **A folder no other app can be handed** (in an archive, a repo's history, a backup, or on a server) gets a toast and
  no menu.
- **The rows are read once, as the menu goes up**, and a pick opens those, whatever the selection does later.
- **A change reads the list again** (a letter, a removal, `send-to-changed`). Of two reads the later one counts.
- **Letters** are the volume picker's capture (`../navigation/row-letters.svelte.ts`) with its own `save`.
- **A gone app** stays, dimmed, with "(not installed)"; picking it says so and opens nothing.
- `FilePane`'s `isHeaderMenuOpen` counts this menu, so the pane leaves keys to its letter capture.

## Select all of the same kind

`selection.selectSameKind` (`⌥⇧=`, or the numpad `⌥+`) adds every row of the cursor row's kind to the selection, the way
Total Commander's `Alt+Num +` does. `select-same-kind.ts` holds the whole rule as two pure functions, so the palette's
label and the selection itself can't disagree: `sameKindTargetFor(cursorEntry)` reads the row into a `SameKindTarget`,
and `sameKindIndices(target, entries)` asks a listing snapshot which rows match.

- **Three kinds, and they never mix.** A folder means every folder, whatever dots its name carries; a file with an
  extension means every file with that extension, case-insensitively, folders excluded; an extension-less file means
  every extension-less file. The `..` row has no kind, so the command no-ops there and the label falls back to its
  neutral form.
- **The extension rule is `getDisplayExtension`** (`../views/full-list-utils.ts`), what the **Ext column the user is
  looking at** renders and what Rust sorts by: the product's one rule (`crates/cmdr-fs/DETAILS.md` § "What counts as an
  extension"), so `archive.tar.gz` groups as `tar.gz`, apart from `backup.gz`. What the command groups has to be what
  the column shows.
- **It ADDS, never replaces** (decision, matching Total Commander): the matches union into whatever is already selected.
- **❗ `FilePane.selectSameKind` applies through `selection.applyIndices`, ❌ NOT the component's own `applyIndices`.**
  That one moves the cursor to the first newly-selected row and scrolls there on `'add'`, which is right for the Select
  files… dialog and wrong here: the point of the command is that the user keeps standing on the file they aimed at.
  Nothing else enforces this, and the regression would look like a scroll jump, not a bug.
- **❗ It matches against `getEntriesSnapshot()`, the WHOLE listing**, ❌ never `views/full-list-cache.svelte.ts`'s
  `getEntryAt`, which returns `undefined` outside the rendered window — off-screen matches would silently vanish.
  Snapshot indices ARE frontend indices (the `..` sits at 0 when `hasParent`), so nothing needs offsetting, and
  `selection-state::applyIndices` skips index 0 itself. One `applyIndices` call fires `onChanged` once for any number of
  rows, so thousands of matches cost one IPC.
- **The cursor row is RE-READ (`refreshCursorEntry`), not taken from the feed**, which runs a 16 ms debounce behind:
  arrow-down then `⌥⇧=` is an ordinary keyboard sequence, and acting on the row the cursor just left would select the
  wrong kind. A snapshot pane has no backend listing to re-read from and would have its feed entry cleared, so it reads
  the live mirrored value instead.
- **Every live label hangs off ONE store**, `same-kind-target.svelte.ts`: a module `$state` the FOCUSED pane publishes
  its target into (`FilePane`'s effect bails when `isFocused` is false, so a blurred pane can't clobber it). ❌ Don't
  add a second publisher — the whole point is that a label and the selection cannot disagree. Three surfaces read it,
  each differently:
  - **The command palette PULLS**, through the registry's `displayName` resolver ("Select all with extension *.pdf").
    Only the palette reads `displayName`; Settings > Shortcuts, the help window, the conflict toast, and the MCP bridge
    keep the static name.
  - **The Select MENU is pushed to**, because a native item can't read Svelte state. `publishSameKindTarget` debounces
    that push by 200 ms and skips it when the words wouldn't change, so arrowing through a folder of `.pdf`s costs
    nothing. Rust renders the words from its own `menu_t` catalog off a typed payload (`src-tauri/src/menu/DETAILS.md` §
    "Items whose LABEL changes"); the frontend never composes the string. `resyncSameKindMenu()` re-pushes after a
    language rebuild, from `DualPaneExplorer`'s `menu-bar-rebuilt` handler.
  - **The right-click `Selection >` submenu reads NEITHER.** `pane-pointer.ts` computes `sameKindTargetFor(entry)` as it
    opens the menu and sends it in the payload. ❗ ❌ Never the debounced value: a right-click, and `⌃⏎` even more so,
    is exactly when a label a frame behind would be read as truth.
- ❗ **The command itself never reads any of this.** It re-reads the cursor row and the listing snapshot when it runs,
  so a stale label can't change what gets selected. This is a label, not a decision.

## Mirroring into the other pane

⌘→ / ⌘← (`pane.copyPathLeftToRight` / `RightToLeft`), a folder row's "Open in other pane", and Clone pane all go through
`pane-mirror.ts`, whose header holds the per-row rules. What isn't visible from the rules:

- **A right-click needs no extra wiring**: the row's own `contextmenu` handler selects it (cursor) and claims focus
  before the menu opens, so the command then reads the clicked pane and row, whichever pane had focus. The menu id
  carries the direction (`PaneFacts::folder_opens_from`). With several rows selected it still acts on the clicked one.
- **Everything goes through `navigate()`** with `source: 'mirror'`, so a pinned target tab forks, and a target leaving
  search results keeps its snapshot in history, released by the usual eviction.
- **The cursor-row path is async** (the row re-read, then a search result's volume resolve), so a stale answer is
  dropped: one a later mirror overtook, or one whose target pane went elsewhere meanwhile (landing a load it had already
  started doesn't count). A refused re-read has already toasted, so it mirrors nothing, ❌ never the pane's own folder
  instead. Focus is restored to wherever it is when the navigation starts, ❌ never to where it was when the command
  ran.
- **A search result's file** reveals through `moveCursorByName`, ❌ not `navigateToFileInPane`, which navigates as the
  user and would move focus to the target pane.

## Pane divider from the keyboard

`pane.moveDividerLeft` / `pane.moveDividerRight` (`⌃⌥←` / `⌃⌥→` on macOS; `Alt+Shift+←/→` on Windows and Linux, Midnight
Commander's split keys, since `Ctrl+Alt+←/→` are Windows's tab keys and a workspace switch on GNOME, Xfce, and Cinnamon)
and `pane.resetDivider` (no default key; the divider's double-click) move the split from the keyboard and the palette.
The divider isn't a Tab stop: `Tab` switches panes. On a focused Full view column header the two keys resize that column
instead (`../views/DETAILS.md` § "Resizable columns"). `pane-split.ts` holds the rules (`stepSplit`, pure, time
injected) and the drag's 25–75% clamp, so `PaneResizer.svelte` and the keys can't disagree.

**Decision**: the divider's pointer target (`PaneResizer.svelte`) has two shapes: an 8px strip along its whole height,
reaching right, and a 24-by-24 pad at its foot, centered on the line. **Why**: WCAG 2.5.8 counts a target that holds a
24-by-24 square (Understanding 2.5.8, fetched 2026-10-31), and the foot is the only place one fits without taking
anything: `.selection-info` keeps 12px blank on both sides of the line. A 24px strip along the list would sit over the
left pane's scrollbar (10px) or the right pane's file icons (they start 12px in), which also swallows their wheel,
tooltips, and hover. A pane with no footer (Servers, an error) has its bottom 24px under the pad, reaching no further
than its own 12px gutter.

What else looks at those areas: `drag/drop-target-hit-testing.ts` hit-tests past them, or a drop on the right pane's
gutter would land on the resizer and do nothing; the drag keeps its grab offset, so a press on the pad doesn't jump the
line; a wheel over the strip scrolls whatever's under it (`handleWheel`). The line itself has its own 1px layout column,
so when the split lands on a whole pixel (any odd window width at 50%) no pane lies under it, and `handleWheel` reads
the point just past it: the right pane, as for the strip. Only real layout shows this, so `pane-divider-wheel.spec.ts`
pins it in the running app (real wheels through this path verified on macOS 27 with CGEvent line ticks, 2026-10-31).

- **Acceleration**: the first step is 1%, then ×1.5 per press up to 8%, while the key is held (auto-repeat) or tapped
  within 150 ms of the previous press. A slower re-press, or the other direction, starts at 1% again.
- **The middle is a detent**: a burst heading through 50% (toward the bigger pane) stops at exactly 50% and stays there
  for the rest of the burst. Only a FRESH press, meaning the key went up in between, moves past it.
- ❗ **A held key is told apart by `keyup`, not by the gap.** macOS waits 225 ms at the shortest (InitialKeyRepeat 15;
  the default is longer) before the first auto-repeat, so a gap rule alone would read every hold as a re-press right
  after the first step, and the detent would leak. Commands reach the handler without their key event, so
  `createSplitNudger` marks a release on any `keyup` (capture phase) or window `blur`, installed in `DualPaneExplorer`'s
  `onMount`. Repeat cadence itself is 30 ms at the fastest (KeyRepeat 2), well inside the gap. (verified on macOS 27 via
  `defaults read -g KeyRepeat` / `InitialKeyRepeat` and the System Settings slider ranges, 2026-10-14)
- Each step persists through `persistLayout`, which `saveAppStatus` debounces, so a held key writes once.

## Keyboard context menu

`file.contextMenu` (`⌃⏎`, Finder's combo) opens the native file context menu on the CURSOR row.
`FilePane.openContextMenuAtCursor` calls the POINTER's `pane-pointer.ts::handleContextMenu`, with an anchor as the only
extra argument. ❗ Whose rows the menu acts on (cursor inside the selection → the selection; outside → that one row) is
decided once, in that function, for both input devices — two paths deciding it separately are two paths that drift
apart, and the disabled header line at the top of the menu would then start lying. The `..` row keeps its own one-item
menu, anchored the same way. On a share list and the Servers list, the row's menu is the kind's own (`handleContextMenu`
hands it to the row-menu host beside the path, `RowMenuHostAPI`), with the same anchor rule (`../network/DETAILS.md` §
"Acting on a Servers row").

The cursor row is RE-READ (`refreshCursorEntry`) for the reason "Select all of the same kind" above re-reads it, and the
anchor is measured AFTER that round trip, so a row that scrolled during it still gets the menu where it now sits.

### Viewport → window coordinates: they are the same space here

`context-menu-anchor.ts` produces a point in VIEWPORT CSS pixels, straight out of `getBoundingClientRect()`, and it
travels to Rust unchanged. Two things make that correct, both measured in the running app (2026-09-16, dev build on a 2×
display, geometry logged from `NSView`/`NSWindow` inside the popup call):

- **No decoration offset.** `popup_at` positions inside the NSView Tauri hands muda, which is the window's CONTENT view;
  `titleBarStyle: "Overlay"` + `hiddenTitle` (`tauri.macos.conf.json`) makes that view full-size, so its frame is
  `(0, 0, 1080 × 720)` — origin at the window's top-left, title bar included, and its size is exactly
  `window.innerWidth × window.innerHeight`. The webview fills it. ⚠️ A window with an ordinary title bar would NOT have
  this property; if `titleBarStyle` ever changes, this is the thing that breaks, and it breaks by a constant y offset.
- **No `devicePixelRatio` arithmetic.** The anchor goes on the wire as `tauri::LogicalPosition`, and muda's
  `show_context_menu` does `position.to_logical(window.backingScaleFactor())` — identity for a logical position — before
  flipping y against the view's height (the content view is not `isFlipped`, so muda's `height - y` is exactly the
  top-left-origin → AppKit conversion). CSS pixels and AppKit points are the same unit whatever the backing scale is. ❌
  Sending `Physical` would halve every coordinate on a Retina display.

Verified end to end: cursor on row 32 whose rect was `left 4, bottom 198` produced `anchor = (20, 198)` in Rust
(`left + 16`, `bottom`), and the menu drew immediately under that row.

### Where it opens, and what it never does

- **On the cursor row**: `left + 16`, `bottom`, off the row's own DOM id. The same inset
  `enter-menu.ts::enterMenuAnchor` uses, so the two keyboard-opened popups land in the same place below the row. (The
  Enter menu hangs off the row's whole rect, so near the window's bottom it opens above the row, ❌ never over it.)
- ❗ **The row lookup is scoped to the pane element.** Both list views give rows `id="file-<index>"`, so a two-pane
  window holds two `file-3` elements; `document.getElementById` would return the LEFT pane's row whichever pane asked.
- **Row not rendered** (scrolled away with the scrollbar, or a scattered selection in a 10k listing): the pane's scroll
  surface (`[data-file-list-surface]`, on both views), left edge, vertically centred. ❌ **Never scroll the row back
  into view.** A keypress that silently moves the user's view is worse than a menu in a slightly odd spot.
- **Nothing measurable at all**: no anchor is sent, and Rust falls through to plain `popup()` at the pointer. A mounted
  pane always has a surface, so this is the degenerate case, not a design.
- **The MOUSE path is untouched**: it passes no anchor, Rust calls `popup()`, macOS uses the pointer. That's why nothing
  about right-click behavior moved in this work.

## The context menu's header line

The native file context menu opens with a line naming what it will act on (`photo.jpg · 2.1 MB`, or `3 items · 3.2 MB`
when the right-click landed inside the selection). Rust picks which of those shapes to draw, from the target count it
derives itself (`src-tauri/src/menu/DETAILS.md` § "The context menu's header line"); the frontend supplies every word
and digit inside, because only it can honour `appearance.fileSizeFormat`, `listing.sizeUnit`, a locale's grouping
separator, and a plural form. The rules and helpers live in `../selection/context-menu-target.ts`; what each caller here
can answer:

- `pane-pointer.ts::handleContextMenu`: the right-clicked row's own size when the click landed OUTSIDE the selection,
  and the pane's selection total when it landed inside — through the `getSelectedFilesTotalSize` dep, which `FilePane`
  fills from the same `ListingStats` the status bar reads. A pane can't hand its rows over (the listing lives outside
  reactivity by design), so the backend's totals stand in. `countText` comes off `paths.length`, the same array the
  backend re-counts.
- `SearchResultsView.svelte`: its snapshot holds its own rows, so `snapshotContextMenuRows` answers both cases. ❗ That
  function and `snapshotContextMenuPaths` are one rule in two shapes on purpose — a second walk could aim the header at
  a different set than the actions.

❌ No stand-in number when there's no honest size (a folder, a row with no size yet, a selection holding a folder): the
header shows the name or the count alone.

## Sharing a row

The native context menu's `Share` (macOS) is a submenu listing what macOS can send the right-clicked selection to. The
services and the submenu live in Rust (`crates/cmdr-file-tools/DETAILS.md` § "The Share submenu"); what this directory
owns is whether the item MAY appear, pushed as `PaneContextMenuFacts.canShare` from
`pane-pointer.ts::handleContextMenu`. Rust adds one more condition of its own: macOS has to actually offer a service.
The same flag gates the context menu's `Services` submenu, which asks the same question for the same reason (a macOS
service takes file URLs too): `src-tauri/src/menu/DETAILS.md` § "Services in the right-click menu".
`PaneContextMenuFacts.canTag`, the Finder tag colors, is `rowCanHoldTags`: the volume's `canStoreXattrs` plus the same
row checks, ❌ not `rowIsOsVisible` (a tag goes through the volume, so a share whose mount is gone still takes one).
Why: `crates/cmdr-file-tools/DETAILS.md` § "Finder tags". `PaneContextMenuFacts.canChangeAttributes`, the "Change
attributes…" row, is `rowCanChangeAttributes`: the volume's `canChangeAttributes` plus the same row checks (a `.zip`
FILE stays offered, what's inside it doesn't). The search-results snapshot and the Search dialog leave it out: the
dialog reads one pane's selection.

A share service takes file URLs, so the question is whether the right-clicked ROW has a real file behind it, and it
needs three inputs rather than one kind lookup (`rowIsOsVisible` in `volume/row-capabilities.ts`):

1. The VOLUME's kind, via the pure `paneRowsAreOsVisible`: `local`, `smb`, and `search-results` yes; `mtp`, `adb`,
   `network`, `archive`, `git-portal` no.
2. The ROW's path, for an archive's insides — `pathInsideArchive`, the NARROW check, so the `.zip` file itself stays
   shareable.
3. The ROW's path again, for the virtual `.git` portal, and only while `showVirtualGitPortal` is on.

**This is deliberately NOT `canOpenTerminalHere`, and the two part company in both directions.** The terminal item asks
about the pane's own FOLDER, so a search-results snapshot answers no while every row in it is a real file; an
archive-inner pane answers yes (the terminal opens the folder holding the `.zip`) while its rows have nothing behind
them. Folding them into one flag would be wrong for both panes.

The two surfaces that show search hits, the snapshot pane and the Search dialog, pass `canShare` and `canTag` as `true`
from one place, `#lib/search/search-hit-menu.ts`: every hit is a real file the index walked, so there's no per-row
question to ask. Any other surface leaves both at their `false` default, the "a surface that can't answer says nothing"
default the whole `PaneContextMenuFacts` object takes.

## Feeding the macOS Services menu

`Cmdr > Services` acts on whatever is selected RIGHT NOW, at any moment, so the pane pushes it rather than answering a
question. AppKit asks synchronously on the main thread and can't await IPC; the mechanism, the send types, and the
pasteboard layout are Rust's (`src-tauri/src/services_menu/DETAILS.md`).

What this directory owns is the payload, built by the pure `services-selection.ts` and pushed by `FilePane.svelte`'s
`debouncedServicesSelection`:

- **Selected rows travel as listing INDICES**, not resolved paths, and the backend reads the paths out of the listing
  cache only when a service asks. A held ⇧↓ across a 500k-row folder would otherwise ship the whole path array on every
  keystroke. The search-results snapshot is the exception: its rows live here, so they travel as paths, resolved through
  a `pathAt` accessor so the cost is per SELECTED row rather than per row.
- **The payload is built inside the debounce, not at the trigger**, so the index-array copy happens on the timer.
  `syncPaneStateToMcp` reads its selection the same way and for the same reason, and ships it as a `PaneSelection`
  (`IndexSelection.toMirror`: a range minus exceptions, or the rows, whichever is shorter), so a ⌘A over 200k rows costs
  a few numbers per push. Rust readers ask `len` / `contains` / `iter_within` and never expand it
  (`crates/cmdr-listing/src/pane_selection.rs`). The Services push and the stats IPC send the same shape in backend rows
  (`apps/desktop/src/lib/file-explorer/selection/backend-selection.ts`, `toBackendSelection`), so ⌘A plus a deselection
  stays a few numbers there too (#1969).
- **The trigger is `createSelectionState`'s `onChanged`**, which fires once per real mutation. ❌ Not a `$effect` on
  `selectedIndices.size`: a gesture that swaps WHICH rows are selected without changing HOW MANY would push nothing, and
  a service would then act on the previous set. Everything else the payload reads (focus, cursor entry, listing id,
  `caps.kind`, hidden files, `hasParent`) rides a plain `$effect` beside the menu-context one.
- **The pane-level gate is `paneRowsAreOsVisible(capabilitiesForPane(...).kind)`**, and it's the WIDE archive check on
  purpose, unlike `rowIsOsVisible` above: the question here is about the pane's rows as a set, so a pane sitting INSIDE
  a `.zip` offers nothing while a pane merely CONTAINING one offers everything. A pane that fails the gate pushes both
  fields empty, leaving the Services menu exactly as it was before this feature.
- **Both panes run the effect; only the focused one pushes**, same as the menu context. Taking focus is itself a
  trigger, so the newly-focused pane overwrites the other's push.

This push is the MENU BAR's answer. The right-click menu's `Services` submenu overrides it with the right-clicked rows
for as long as that menu is up, out of the `paths` argument `handleContextMenu` already computes; nothing extra is
pushed for it (`src-tauri/src/services_menu/DETAILS.md` § "The right-click menu's Services submenu").

## Full-view columns: visibility and automatic widths

The per-tab Full-view columns themselves (the registry, visibility, the fit, auto or manual widths, the drag) are
`../views/DETAILS.md` § "Column model" and § "Resizable columns (#804)". This directory wires the tab state to the pane
and to the three places each toggle lives (the View menu, the header's right-click popup, the palette).

- `DualPaneExplorer` hands `FilePane` the active tab's `columnWidths` and `visibleColumns`, each with a setter that only
  replaces the tab's field; the persistence subscriber saves the pane's tabs (its `getPaneColumnsKey`, both fields). The
  search-results snapshot pane gets no setters, so its Full view stays auto with no handles, and toggles do nothing
  there.
- `toggleAutoColumnWidths(pane?)` and `toggleColumn(column, pane?)` (the palette commands `view.toggleAutoColumnWidths`
  and `view.toggleColumn{Tags,Size,Date,Attributes}`, the View menu rows, and the header popup's rows via ONE
  `onFullColumnsPick`) ask `FilePane`, which reaches the mounted `FullList` (`setAutoColumnWidths`, `setColumnVisible`),
  so an untick of auto seeds manual from the widths on screen.
- `full-columns-menu-sync.svelte.ts`: `autoColumnWidthsOf(tab)`, `visibleColumnsOf(tab)`, and `headerColumnsOf(tab)` are
  the ONE answer (`null` in Brief view or on a snapshot pane) read by the header popup's rows, the availability rule
  (`volume/focused-pane-availability.svelte.ts` greys the View rows and the commands on `null`), and the toggles.
  `startFullColumnsMenuSync()` (main window, `window-services.ts`) pushes the focused tab's mode and visible columns to
  the View menu's checks (`update_auto_column_widths_menu`, `update_visible_columns_menu`), each deduped. **Why the
  frontend pushes**: only it knows the focused tab; Rust puts muda's self-toggle back on click (`menu_handlers.rs`) and
  waits for the push, so a click refused behind a dialog leaves the check right.
- The tab mirror (`mcp/tab-mcp-sync.svelte.ts`) sends `manualColumnWidths` and `visibleColumns`, shown as
  `[manual columns]` and (off the default Size and Date only) `[columns: …]` on the tab's line in `cmdr://state`.

## Analytics emitted from this directory

Two of this directory's modules are analytics chokepoints, and they're chokepoints on purpose — a per-call-site event
drifts the moment a fourth trigger appears. A third module reaches one that lives elsewhere.

- `tab-operations.ts` emits the five `tab_*` events. It's the layer every trigger funnels through (the tab bar, the File
  menu, the keyboard, the palette, the MCP `tab` tool), and the pure `tabs/tab-state-manager.svelte.ts` beneath it is
  deliberately left alone: unit tests drive it directly, so emitting there would fire events from the test suite.
- `drag-drop-controller.svelte.ts::handleDrop` emits `drop_received` on EVERY arm, refusals included.
- `volume-selection.ts` does NOT emit its own `favorite_opened`. Its `category === 'favorite'` branch calls
  `../navigation/open-favorite.ts`, which owns the single emit and takes the `{ surface, via }` payload from whichever
  surface made the pick. A favorite the pane can't go to comes back as `unreachable-favorite` with its worded reason,
  which MCP `select_volume` replies with (`routes/(main)/mcp-volume-select.ts`). There's no lower chokepoint than that
  module: every route folds onto `navigate({ to: { selectVolume } })`, which by then holds the containing volume's id
  and can't tell a favorite from a drive.

Vocabulary and props: `src-tauri/src/analytics/DETAILS.md` § "Starter event set".

## A dialog outcome that navigates

`DialogStateDeps.getExplorer()` hands a dialog outcome the five-method `PaneRevealAPI`
(`../navigation/navigate-and-select.ts`): `getFocusedPane`, `setFocusedPane`, `getPaneLocation`, `navigate`,
`moveCursor`. That's everything the reveal primitives use and nothing else.

`DualPaneExplorer` builds it from its OWN exports, so no handle travels back in from the route: the component already
has the five functions as locals. `ExplorerAPI` satisfies the interface structurally, so the older call sites (⌘J, ⌘G,
search-result reveal) keep passing the whole explorer unchanged.

**Why narrow rather than pass `ExplorerAPI`.** The alternative was routing `explorerRef` back down as a prop from
`+page.svelte`, which means handing a component its own handle. Narrowing the dependency instead keeps the direction of
knowledge one-way, and a dialog gets no reach into tabs, volumes, quick-look, or the MCP surface it has no business
touching.

**Snapshot it at raise time.** The trash toast holds the handle for as long as it's on screen (the same shape as the
downloads toast). The object is a snapshot; the methods inside it read live state, so a pane that moves under the toast
still resolves correctly when the button is finally pressed. First consumer:
`#lib/file-operations/delete/go-to-trash.ts`.

## The connect views

`RemoteConnectView.svelte` is the pane while a remote place is on its way in or has stopped short, and it holds no state
of its own: the caller hands it a typed `remote-connect-state.ts` value and the callbacks that go with it. Every state
says what is happening in one sentence, and every state with a process behind it has a cancel. A spinner with no words
is the failure shape it replaces: a person can't tell a slow handshake from a wedged one, and has no way out of either.

The producers:

- `place-connect.svelte.ts` owns the first-dial `connecting` and `refused`, for a pane landing on a `saved` place. It
  dials once per landing (a `dialed` guard), and its Cancel aims at the attempt id `connect-flow.ts` hands out before
  the dial.
- `smb-view-state.svelte.ts` maps the reconnect manager's status onto `connecting` (with a `cycle`), `signed_out`,
  `host_key_changed`, and `guest_session_refused`, in ONE exhaustive `switch`. ❗ Exhaustive, ❌ not a list of
  per-status booleans: a status without its own arm used to render a plain listing over a dead session. A volume that
  reads `os_mount` ends the cycle: its direct session was switched off, and the mount serves the share.
- `device-connect.svelte.ts` owns `waiting_for_device` and a phone's `connecting` / `refused`. Its sentences come from
  `#lib/adb/adb-connect-errors.ts`, so the view stays generic and the words stay Android's.
- `share-mount.svelte.ts` (rendered by `FilePane.svelte` on a share list) owns a share mount's states: its wait as
  `connecting`, passing the view's optional `server` (the share's server by its friendly name, so the identity line
  reads "testshare on Testnas"), with a `hint` once it runs past 10 s (`../network/DETAILS.md` § "A mount that waits");
  an `auth_required` refusal as `signed_out` with the producer's own `title` and `hint` ("Sign in to open …", ❌ not
  "Signed out of …": nothing dropped) and a `back`, with the sheet opened over it at once since the person just started
  the mount; and every other `MountError` as `refused` with the `renderMountError` sentence, `retry`, and `back`
  (`direct_connection_off` has `switchOnDirect` instead of `retry`, here and in `place-connect.svelte.ts`:
  `../network/DETAILS.md`; a place whose server was removed has `addServer` there: `#lib/servers/DETAILS.md` § "The
  three arms"). ❗ The controller keeps no password: Try again mounts with no credentials, and a sheet's answer the
  server never judged (out of reach, share missing) is already the backend's session credential
  (`share_list_sign_in.rs::mount_with_sheet_answer`); only the username stays, as the sheet's prefill. `back` (both
  arms, "Go back") returns to the share list. The view is keyed on "is it a wait", so a Try again's wait starts quiet
  again like a fresh one.

**A wait starts quiet.** Until `WAIT_REVEAL_AFTER_MS` (800 ms, `#lib/ui/wait-reveal.ts`, the one reveal a slow folder's
loading view shares), a `connecting` or `waiting_for_device` state renders the view's live region and nothing in it, so
a connect that lands inside that window never flashes a spinner. The words and Cancel MOUNT at the reveal and fade in
with the shared `.wait-reveal` class, so nothing invisible can be clicked or announced. It lives in the view, so every
producer gets it, and it counts from the view's mount (when the wait began): a dial that turns into a backoff loop keeps
showing. Every other state speaks at once, since it has something to read and act on. The pane's list is already gone
while it's quiet, so focus goes home to the explorer container through `list-focus`'s unmount (`isFocusAdrift` →
`focusHome`), and keys keep reaching the pane.

**A backoff loop wears the `connecting` state, with a `cycle` payload.** It says how long the loop keeps going and which
attempt it is on, drains a bar toward the next attempt, and offers Try now beside Cancel and Disconnect. ❗ The
countdown and Try now are not decoration: without the bar a person can't tell a slow handshake from a wedged one, and
without Try now they sit out a delay for a server they can see is back. The payload is plain data plus callbacks, so the
view holds no reference to the reconnect manager and a second backend's loop renders through it unchanged. `waiting` is
`null` while an attempt is actually in flight — nothing to draw, nothing to skip — and the spinner carries the motion.

**A single dial may carry a `hint`**, a finished sentence from a producer that knows more about this wait than the
generic "This can take a few seconds". The type rules out a `hint` beside a `cycle`, which brings its own `lines`.

❗ **The cycle's Cancel and Disconnect both LEAVE the volume, for home on the root volume, ❌ never a walk-up.** With
the session down, a walk-up can only land on the same volume (an SFTP path stops at its scheme root), which re-listed
the failure under the view the person had just dismissed (`ERR-VZ4CV`). Disconnect picks the command by kind: a server
place (SFTP, WebDAV, S3) drops its session through `disconnectPlace`, and only an SMB share takes `disconnectSmbVolume`,
which refuses everything else.

Under the place's name, a server place also shows the `host:port` it dials (`serverAddressOf`, passed in as `address`):
a saved name says nothing about whether it points at a LAN address or a VPN one.

❗ **There is no `gave_up` state.** A loop that ran out of attempts renders `VolumeUnreachableBanner`'s `gaveUp`
variant, the app's one "couldn't reach this" surface, which already words the path, the retry, and the disconnect. Two
renderers for one state is worse than one in the file next door.

❗ **`waiting_for_device` carries no retry, deliberately.** Nothing is dialing, and the thing that would change the
state happens on the DEVICE. A "Try again" would re-ask a question already answered, and an "I tapped it" button would
be a lie about how the pane finds out (it reads the volume list). Cancel is the only control, because the wait is the
process and calling it off is the one thing a person can do from here.

❗ **A `refused` state's callbacks are all optional.** Some refusals have no move left: an unplugged phone is fixed by
the cable, an Android 6 phone by nothing. Those render the sentence with NO action row at all. ❌ Never supply a `retry`
that is guaranteed to fail again — an inert affordance is the one thing this view refuses. `openSettings` is for the
refusals only Settings can clear and never appears beside `retry`.

❗ **`signed_out` carries a `signIn` that may be `null`.** The reconnect manager stores what the backend said a sign-in
would ask for at the moment it flipped (`getSignInShape`), and a `nothing` shape means no secret a person could type
would bring the session back. The banner then says so instead of offering a button that cannot work.

❗ **A changed host key offers "Check the key" and Disconnect, ❌ never "Trust it".** Nobody can answer for a
fingerprint they haven't been shown, and nothing on this side holds one: the backend keeps no pending prompt for a
REGISTERED volume. So "Check the key" (`smb-view-state.svelte.ts::handleCheckHostKey`) drops the dead session FIRST (a
dial while it's registered answers `already_connected`), then dials the saved place through `connectPlace`'s arm 3,
whose `needs_host_key_approval` outcome is what the sheet's key step renders, with the sheet's own choices. The dial
stops at the host key, before any secret is offered. Dropping the session sends the pane home (`volume-unmounted`), so a
sheet that connects puts the pane back on the place (`enter`); a cancelled one leaves it home, where Disconnect leaves
it too. A backend command handing back the pending prompt would skip the redial.

❗ **A refused guest session (`guest_session_refused`, SMB) offers "Try another password…" and Disconnect.** A named
login answered with a guest session is usually a wrong password and rarely tampering, and the hint says both. The first
button is the signed-out banner's Sign in, so the sheet MENDS the registered volume; Disconnect unmounts the share.

❗ **A state lands only once something can act on it.** Adding one before its handler puts a button on screen that does
nothing, which is the one thing this view refuses to do (`../../servers/DETAILS.md` § "The sheet contract").

❗ **The `state` prop is destructured to a different local name.** A binding called `state` in a Svelte 5 component
makes every `$state(...)` in the file read as a store subscription instead of a rune, which the compiler reports as a
type error rather than a rename hint.
