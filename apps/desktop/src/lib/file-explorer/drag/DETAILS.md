# Drag and drop details

Pull-tier docs for `apps/desktop/src/lib/file-explorer/drag/`: architecture, flows, and decision rationale. Must-know
invariants and gotchas live in `CLAUDE.md`.

Handles native drag-and-drop for files: dragging out to other apps, receiving drops from external sources, and
pane-to-pane drags.

## Architecture

### Drag-out (initiating drags)

One backend command, `start_drag_paths`, routed through `native_drag.rs`, for every drag:

- **Single file**: the frontend passes the row's path directly.
- **Multi-file selection**: `performSelectionDrag` first resolves the selection's paths through `readPressedRows`
  (`../pane/listing/pressed-rows.ts`), reading the pane LIVE when the drag starts: the context carries a `PressedPane`
  the view builds over its props (with the `getRowSequence` prop), never row numbers captured on the press. A busy
  folder's diffs are waited out; rows that never settle refuse the drag with the rows-still-settling toast, before any
  drag image is written: the old row numbers would drag the neighbor, to another pane or the Trash.
- **Multi-file paths-by-value**: the search-results pane (`staticEntries`) has no backend listing to resolve rows
  against, but the FE already has absolute paths on each row, so it sends them directly. Wired via the
  `PathsDragContext` variant in `drag-drop.ts`; FullList picks this branch automatically when `usingStaticEntries`.

Pasteboard layout is decided ONCE per drag session by the source volume's locality, never per item (a single drag can't
mix local and virtual items — single-pane selections, single-volume panes). The locality-aware composition is a pure,
unit-tested policy in `native_drag/type_plan.rs::plan_pasteboard_items`; `native_drag/mod.rs` is a thin executor of the
plan. The backend derives locality from `Volume::paths_are_os_visible()` on the `sourceVolumeId` `start_drag_paths`
takes (threaded from the FE drag-start path; `null` defaults to local), and from the paths themselves for a routed
(archive, `.git` portal) session.

- **Local sessions** (real local FS, OS-mounted shares, and direct SMB — the share stays mounted alongside the smb2
  session, so `file://` URLs are real) match Finder: files only, no path text, one `NSPasteboardItem` per file:
  - Every item: `public.file-url` (the URL's `absoluteString`): Finder, IntelliJ, etc. iterate items reading this.
  - First item only: `NSFilenamesPboardType` (legacy `NSArray<NSString>` of all paths). Required for stock wry's
    `collect_paths`, which reads only this type and `unwrap()`s if absent; see
    [wry#1723](https://github.com/tauri-apps/wry/pull/1723) for the upstream fix. Drop this once wry ships a release
    containing the fix and we bump our `tauri-runtime-wry`.
  - NO `public.utf8-plain-text`. Finder publishes none, and the extra path-text item made some browser upload widgets
    treat a Cmdr drop as text rather than a file ([issue #28](https://github.com/getcmdr/cmdr/issues/28)): a file
    dragged into a `<input type="file">` was ignored where the same file from Finder worked. Terminals (Warp, etc.) read
    the file URL / filenames and insert the path themselves, exactly as for a Finder drag, so dropping the text item
    costs nothing there. Verified with a browser drop probe: Finder/Forklift expose `types: ["Files"]`, Cmdr-with-text
    exposed `["text/plain", "Files"]`.
- **Virtual sessions** (MTP, search-results, archive-inner paths — no local backing) advertise NOTHING external apps can
  materialize: no file-url, no text, no filenames, across EVERY item. A virtual path's `file://` URL is bogus and the
  legacy types are exactly what Finder turned into the `.textClipping` junk file. Promise-only items still fire wry's
  drop event with empty paths (no panic), so in-app self-drags keep working via recorded identity (below); an external
  drop fulfills the promise instead. The cost of this layout is that ONLY Finder can read it (an `NSFilePromiseReceiver`
  implementer), so a browser or mail composer refuses the drop outright: a volume whose paths other apps CAN open must
  stay local, which is why direct SMB is not on this list. The drag image and count badge are unaffected (one
  `NSDraggingItem` per file regardless; `setDraggingFrame:contents:` is writer-agnostic).

Source operation mask: permissive (`Copy | Link | Generic | Move`). macOS arbitrates the actual operation via modifier
keys (Alt → Copy, Cmd → Move, Ctrl-Alt → Link) and destination preference. Restricting the mask to a single op breaks
terminals (which only accept Copy).

Key files:

- `drag-drop.ts`: Mouse tracking, threshold detection, drag initiation
- `drag-out-event-bridge.ts`: Subscribes to the backend's `drag-out-session-started` / `drag-out-session-complete`
  events and turns each drag SESSION into one signs-of-life → completion toast (mounted from `(main)/+page.svelte`)
- `drag-out-toast.ts`: Pure `composeDragOutCompleteToast(payload)` — success counts via the shared transfer-toast
  composer, failure toast naming the file(s). Unit-tested
- `drag-image-renderer.ts`: Canvas rendering for rich OS drag preview (retina-aware, fading edges)
- `commands/file_system/drag/`: the `start_drag_paths` Tauri command (`mod.rs`), whose macOS arm (`platform/macos.rs`)
  it hops to the AppKit main thread before calling into `native_drag::start_drag`
- `native_drag.rs`: Builds `NSPasteboardItem`s as above, wraps each in an `NSDraggingItem`, and begins the dragging
  session via a custom `CmdrDragSource` that returns the permissive op mask

### Touch drags

A finger can't arm a drag on the press: a press and a swipe start the same way, and a swipe scrolls the list. So:

- **Hold to arm** (`touch-hold.ts`): a touch or pen `pointerdown` on a row starts a 300 ms timer (`TOUCH_HOLD_MS`).
  Moving more than 10 px first, lifting, `pointercancel`, or the OS's long-press `contextmenu` cancels it. On firing it
  calls the view's own mousedown handler with the `pointerdown` (a `PointerEvent` is a `MouseEvent`), through
  `../views/row-activation.ts`'s `hold` dep, so select-on-press, deferred selection, and the drag payload stay ONE path.
- **Pointer tracking** (`drag-drop.ts::startSelectionDragTracking`): a press that `isTouchPress` names follows its own
  `pointerId` through `pointermove` / `pointerup`, and also ends on `pointercancel` and `contextmenu`. A mouse press,
  AND a tap's compatibility `mousedown` (which arrives after the tap's own `pointerup`), keep `mousemove` / `mouseup`.
  Why not pointer events for both: the compatibility `mousedown` brings no `pointerup` after it, so a pointer-tracked
  tap would wait for a release that never comes and drag on the next mouse move.
- **No scroll while held**: one non-passive `touchmove` listener on the window, installed by the first view, cancels
  every `touchmove` while a hold is active, until that finger lifts (through the async gap before the drag session too,
  where a scroll would turn into a `pointercancel`). Why one listener from the start: a browser decides whether a touch
  may scroll before any hold exists, and a `preventDefault` from a listener added mid-gesture is ignored (iOS Safari;
  dnd-kit's `TouchSensor` registers the same no-op listener for this reason). It blocks nothing until a hold is active.
- **Hold and move drags; hold still opens the menu**, as iPadOS Files does. 300 ms is under every OS long press, so the
  menu only wins when the finger stays put past it.
- The native desktop app never sees a touch, so this serves touch browsers (the browser demo, `../../demo/DETAILS.md` §
  Drag and drop). Pinned by `touch-hold.test.ts`, `drag-drop.touch.test.ts`, and
  `../views/row-activation.views.test.ts`.

### Drop-in (receiving drops)

Uses Tauri 2's `onDragDropEvent` (window-level) with DOM hit-testing to resolve target pane/folder, through
`onAppPathDragDrop` (`#lib/tauri-commands`), which crosses the payload's native paths (`C:\…` on Windows) to app paths
before the controller sees them (#1311). An external drop holding a path no app path names is left whole: a toast
(`fileExplorer.drop.uncrossedPaths`) and the `nothingUsable` outcome, ❌ never a transfer of the rest.

Key files:

- `drop-target-hit-testing.ts`: Pure logic: `document.elementsFromPoint()` (past the pane divider's unpainted grab
  areas) + `data-drop-target-path` walk
- `drop-target-validation.ts`: Pure logic: blocks drops onto the source itself or into a descendant
- `drag-auto-scroll.ts`: Pure edge-band math for native drag auto-scroll. Full mode passes `axis: 'vertical'`; Brief
  mode passes `axis: 'horizontal'`.
- `DragOverlay.svelte` + `drag-overlay.svelte.ts`: Floating label near cursor
- `../modifier-key-tracker.svelte.ts`: Alt/Cmd/Shift state (DragDropEvent doesn't include modifiers; lives in parent
  `file-explorer/` directory)
- `drop-operation.ts`: Pure logic: resolves the `'move' | 'copy'` operation from source/target paths, the volumes list,
  and the current modifier state. Same function feeds the overlay label and the actual drop, so the displayed and
  executed operation can never disagree. `findVolumeIdForPath` is a raw longest-prefix matcher; `isSameVolume` (which
  `pickDropOperation` uses for the same-volume Move default) filters FAVORITES (`category === 'favorite'`) out of the
  candidate set first — a favorite's root is a real local path, so a Desktop→Documents drag is local→local (Move), not
  cross-favorite (Copy). Same favorites-blindness fix as `resolveSourceVolumeId`, kept at the affinity layer so the raw
  matcher stays pure.
- `drag-position.ts`: Corrects Tauri coords for docked DevTools (dev-only, zero overhead in prod)
- Integration in `DualPaneExplorer.svelte`

### Self-drag identity (in-app drops never trust the pasteboard round-trip)

An in-app drag puts the source listing's paths on the pasteboard. MTP paths are **volume-relative**
(`/photos/sunset.jpg`), and after a round-trip through wry's native drop event they look exactly like a local absolute
path. The drop resolver can't tell them apart, mis-resolves the source to the local volume, and the transfer dialog
reports 0 bytes / 0 files (and the move-vs-copy badge can read wrong).

**Direct SMB is NOT one of the relative-path cases**, despite being non-local for every other purpose:
`SmbVolume::list_directory_impl` builds each entry's path from `to_display_path()`, which prefixes the OS mount point,
so an SMB pane holds `/Volumes/testshare/photos/sunset.jpg`. The reverse direction agrees: `to_smb_path` has an explicit
branch for "paths that start with the mount path (absolute paths from frontend)". An SMB self-drag would therefore
resolve correctly through the resolver too; it takes the recorded-identity path for consistency, not out of necessity.
This also means an SMB pane's drag-out publishes REAL file URLs (see `native_drag/type_plan.rs`) — the paths are
genuinely openable, which is the whole reason the locality flag has to say so.

The fix: record the drag's **true identity** at drag start and consume it on our own drop, sidestepping the lossy
round-trip entirely.

- **Record (drag start).** Each `perform{SingleFile,Selection,Paths}Drag` in `drag-drop.ts` calls
  `recordSelfDragIdentity(sourceVolumeId, sourcePaths, fileInfos)`, storing them with `startedAt` in module state.
  `sourcePaths` are the paths AS THE SOURCE VOLUME KNOWS THEM: the single path for a `single` drag, the FE-resolved
  paths for a `paths` drag, and the revision-checked snapshot's paths (the SAME set the drag itself carries) for a
  `selection` drag. `sourceVolumeId` is threaded as a prop into `FullList` / `BriefList` (`'root'` for a local pane, the
  `mtp-*` / SMB id for a virtual one, `'search-results'` for a snapshot pane).
- **Consume (drop).** `drag-drop-controller.svelte.ts::handleDrop` reads the recorded identity via
  `consumableSelfDragIdentity()` — but ONLY when `getIsDraggingFromSelf()` is true (the existing self-drag detection,
  NOT a parallel one) AND the recorded `sourceVolumeId` is a REGISTERED backend-real volume (present in `getVolumes()`).
  When trusted, `handleFileDrop` builds the transfer from `{ sourceVolumeId, sourcePaths }` and skips both the resolver
  and the local kind probe (a volume-relative path can't be stat'd locally — the approximate count shape is the honest
  fallback). The recorded source-volume ROOT also feeds `pickDropOperation`, so a same-volume MTP/SMB self-drag resolves
  to Move, not Copy.
- **Why the registry-membership gate.** It's what makes a `search-results` self-drag (virtual `'search-results'` id, but
  real ABSOLUTE paths that span volumes, with no single dispatchable source id) fall through to the resolver — which
  matches each absolute path to its real volume. That's a membership check, not a virtual-id string compare.
- **Overlay icons.** `buildOverlayFileInfos` takes each row's kind and icon from the identity's `fileInfos`, matched by
  name, and the names from the dragged paths: the infos cover only the rows the pane had loaded on the press.
- **Clear (every termination).** `clearSelfDragIdentity()` runs on `cancelDragTracking` (ESC / mouseup-before-threshold)
  and on the webview 'drop' branch. It does NOT run on 'leave': the self-drag flag is reset there, so a lingering record
  can't be consumed unless re-entry restores the flag via the fingerprint — same lifecycle as the fingerprint, which
  keeps an exit-and-re-enter self-drag working.

External drops (no in-flight self-drag) keep the resolver path: their paths are genuine local absolute paths from Finder
et al.

### Drag-out of a non-local pane to external apps (file promises — downloads on drop)

Dragging a file or folder from an MTP / SMB pane OUT to Finder or the Desktop **downloads it there**, under the exact
filename the destination chose (Finder uniquifies collisions, "sunset 2.jpg", and we honor that leaf). Each dragged item
carries an `NSFilePromiseProvider` instead of a `file://` URL: the provider promises Finder "I'll produce this file's
bytes when you ask," and Finder asks by calling our delegate's `writePromiseToURL:` on drop, which streams the real
bytes off the device into the Finder-chosen destination. Multi-select works; folders download recursively. The drag
image and count badge are unaffected (one `NSDraggingItem` per item; `setDraggingFrame:contents:` is writer-agnostic).
The promise machinery, delegate, fulfillment service, and the completion toasts live in
`apps/desktop/src-tauri/src/native_drag/CLAUDE.md`. The pasteboard-layout and folder-promise verdicts behind the design
are recorded in `docs/notes/drag-out-promises-spike.md`.

- **No more `.textClipping` junk file.** A virtual session advertises NO materializable representations besides the
  promise (no file-url, no text, no filenames), so an app that accepts neither promises nor our remaining types makes a
  clean no-op instead of the old garbage. The old layout published a bogus volume-relative `file://` URL plus a path
  string, and Finder materialized the string into `photos:sunset.jpg.textClipping`.
- **Terminals get no text from a virtual pane.** A virtual session advertises only a promise (no file-url, no
  filenames), so dropping a phone file into Warp inserts nothing. A local-pane drag inserts the path because the
  terminal reads the file URL / filenames itself, exactly as for a Finder drag, no path-text item needed.
- **In-app drops are unaffected** — they use the recorded self-drag identity above, NOT the pasteboard paths, and the
  promise-only layout still fires wry's drop event (empty path vec, no panic). So a virtual self-drag still works. The
  promise is fulfilled only when an EXTERNAL consumer (Finder) asks, so it never touches in-app behavior.
- **Completion feedback.** Finder shows nothing while a promise downloads, so Cmdr surfaces a signs-of-life in-progress
  toast when fulfillment starts and a completion (or failure) toast when the session drains — one toast per drag
  SESSION, not per file. See the native_drag doc § "Completion toasts".

Drop preparation runs through the shared transfer entry seam (`pane/file-operations/transfer-entry.ts`), the SAME path
F5/F6 and clipboard paste use, so all three entry points prepare a transfer identically. On drop,
`drag-drop-controller.svelte.ts::handleFileDrop`:

- **Runs the shared destination guard** (`checkTransferDestinationGuard`) FIRST. Dropping onto a read-only volume shows
  the same "Read-only device" alert F5 shows (not a copy dialog the backend would later reject); dropping onto a
  search-results pane shows the not-a-folder toast. The guard short-circuits before any stat / volume-resolution work.
- **Resolves the REAL source volume** via `resolveSourceVolumeId` (frontend `findVolumeIdForPath` longest-prefix →
  backend `resolve_path_volume` for the common parent → honest-unknown `root` default) and passes it to
  `buildTransferPropsFromDroppedPaths`. This is what feeds the dialog's byte scan (`startScanPreview`'s `sourceVolumeId`
  arg), so an MTP→local / local→MTP drop stats the right volume and the counters fill. The old hardcoded
  `sourceVolumeId = destVolumeId` placeholder stat'd the source paths as the wrong shape and reported 0 bytes / 0 files.
  `resolveSourceVolumeId` NEVER ships a knowingly-wrong id — when sources span volumes or resolution fails, it returns
  `root` (the honest unknown, today's degraded-but-correct behavior).
- **Fetches each dropped path's top-level kind** (file vs. folder) in one batched `stat_paths_kinds` IPC before opening
  the confirmation dialog, so both the dialog and the completion toast report the real "N files and M folders" split.
  The stat runs under the backend read timeout (2 s) and falls back to all-unknown on a hung mount, so it never blocks
  the drop. The split is all-or-nothing: if ANY path's kind is unknown (a virtual MTP/SMB path that landed on the
  pasteboard, a vanished entry, a stat timeout, or a length mismatch), `buildTransferPropsFromDroppedPaths` reverts the
  whole batch to the legacy approximate shape (`fileCount = count`, `folderCount = 0`), which makes the toast composer
  fall back to flattened file-count wording. Honest beats half-right — a partial split would misreport.
- **Respells the dropped paths in the source volume's own spelling** (`storedSpellings`, once, after the kind probe).
  Finder hands over kernel-mount paths, which spell accented names decomposed; a share on a direct SMB connection may
  store them composed and match bytes exactly. The paste path does the same. Rule and rationale:
  `crates/cmdr-listing/DETAILS.md` § "A pane path the volume stores another way".

### Drops from other apps

A drag from an app that has no file on disk to offer (an image in Chrome or Safari, a Mail attachment, a Photos item)
puts a file PROMISE on the pasteboard, often with the image bytes and a URL, and no `public.file-url`. wry reads file
URLs only, so its `enter` / `over` / `drop` fire with empty `paths`. Before
[issue #1035](https://github.com/getcmdr/cmdr/issues/1035) folders lit up, the drop did nothing, and analytics counted
it as a `transfer`.

How it works now (backend: `apps/desktop/src-tauri/src/drop_in/CLAUDE.md`; frontend: `promise-drop.ts` and
`promise-drop-controller.ts`):

- **Enter**: the swizzle classifies the pasteboard (`fileUrls` / `promises` / `imageData` / `inApp` / `nothing`) and
  emits `drag-payload-kind` before wry's enter. `handleDragOver` treats `nothing` like a drop onto its own source: no
  highlight, "Can't drop here".
- **Drop**: for `promises` / `imageData` the swizzle receives the files into a fresh drop folder and emits
  `promise-drop-started` before wry's drop. `handleDrop` sees empty paths, reports `promise` (or `nothingUsable` for
  anything else, ❌ never `transfer`), and hands the resolved target (pane + folder row) to the pairing. When
  `promise-drop-ready` lands, the normal external path (`handleFileDrop`) opens the Copy dialog with the drop folder's
  files and a source line from `dropSourceLabel` ("cat.jpg from Google Chrome (example.com)"), ❌ never the folder path.
  A drop that takes over 400 ms shows a "Getting the dropped file…" toast meanwhile.
- **Cleanup**: a cancelled dialog, a refused drop, or a drop that hit no target releases the folder
  (`release_promise_drop`); a started copy owns it until it completes or is cancelled. Detail: `drop_in/DETAILS.md`.

#### What the pasteboard holds (verified vs. assumed)

- **Chrome (verified from source, Chromium `main` on 2026-11-07,
  `content/app_shim_remote_cocoa/web_drag_source_mac.mm`)**: one pasteboard item with the Carbon-style promise
  `com.apple.pasteboard.promised-file-url` + `com.apple.pasteboard.promised-file-content-type` (Chromium deliberately
  doesn't use `NSFilePromiseProvider`), the image bytes under their UTI (`public.jpeg`, `public.png`, …), `public.url`,
  `public.url-name`, Chromium's own tags, and HTML under a Chromium-only type. No `public.file-url`. The destination
  asks for `promised-file-url` after setting `com.apple.pastelocation`; Chrome writes the file there and answers its
  URL.
- **Safari (verified from source, WebKit commits)**: since WebKit `1cea00ee072a` (2026-03-25, "Move away from -[NSView
  dragImage:...] in WebViewImpl::startDrag()") image drags carry an `NSFilePromiseProvider` plus URL data. Older Safari
  wrote the legacy `NSFilesPromisePboardType` with TIFF and URL types. Which Safari release ships the new path is not
  checked.
- **Mail (verified from source, WebKit `9a5dd61958c8`, 2026-05-06)**: an inline image carries `WebArchivePboardType` +
  the legacy `NSFilesPromisePboardType`. A Mail attachment's layout is assumed to be a promise too.
- **`NSFilePromiseReceiver` reads all three styles (verified with a standalone Swift probe on macOS 27.0.1,
  2026-11-07)**: a Chrome-shaped item (data provider for `promised-file-url` / `-content-type` / `public.png`) yields
  one receiver with `fileTypes = ["public.png"]`, a legacy `NSFilesPromisePboardType` declaration yields one with
  `["png"]`, and a text-only pasteboard yields none. AppKit derives the legacy types from the Carbon ones on its own.
  `fileNames` is empty before receiving. `readableDraggedTypes` is `com.apple.NSFilePromiseItemMetaData`, one `dyn.*`
  type (the legacy promise), and `com.apple.pasteboard.promised-file-content-type`.
- **Assumed, not verified (needs a real drag)**: that `receivePromisedFilesAtDestination:` fulfills Chrome's Carbon
  promise and Safari's provider into our folder; that WKWebView's registered types (plus the promise types we add) let a
  Mail attachment reach `draggingEntered:`; that the frontmost app during the drag is the source app. The probe could
  only instantiate receivers: calling `receivePromisedFiles…` outside a drop raises `NSInternalInconsistencyException`.

#### Manual QA plan (#1035)

Run `pnpm dev`, two panes on local folders. For each, check the dialog's source line, the copied file, and that
`<data dir>/drops/` is empty afterwards.

1. Chrome: drag an image from a web page onto a pane, then onto a folder row. Copy dialog opens, source reads "name from
   Google Chrome (host)", the file lands in the right folder.
2. Safari: the same.
3. Mail: drag an attachment, and an inline image, onto a pane.
4. Finder: drag a file in: unchanged (dialog shows the folder path, Move/Copy default as before).
5. Self-drag: pane to pane, local and from an MTP or SMB pane: unchanged.
6. Text: drag selected text or a bare link from Chrome: no folder lights up, overlay says "Can't drop here", nothing
   happens.
7. Drop the Chrome image onto an SMB pane and an MTP pane: copies there; onto an open archive: refused as today.
8. Cancel the dialog: the drop folder goes. Drop outside both panes: nothing opens, the folder goes.
9. A big image on a slow connection (Network Link Conditioner, or a large file): the "Getting the dropped file…" toast
   shows, then the dialog.

### Drag image detection (macOS-specific hack)

**Problem**: Tauri's `DragDropEvent` doesn't include drag image size. Need size to decide whether to suppress Cmdr's
overlay (large source preview) or show it (tiny/no preview).

**Solution**: Method swizzling on `WryWebView`'s `draggingEntered:`. Reads `NSDraggingItem.draggingFrame()` via
`enumerateDraggingItems`, emits `drag-image-size` event. Feature request to wry:
[wry#1669](https://github.com/tauri-apps/wry/issues/1669). If accepted, swizzle can be removed.

Key files:

- `drag_image_detection.rs`: Swizzle install + `draggingEntered:`/`draggingUpdated:`/`draggingExited:`/
  `performDragOperation:` overrides (the last two hooks feed `drop_in/`, § "Drops from other apps")
- `drag_image_swap.rs`: Image swapping logic for self-drags (transparent inside window, rich outside)

## Key decisions

- **Decision**: Always show confirmation dialog on drop
  - **Why**: Drag-and-drop is imprecise. The dialog is the safety net regardless of which operation is preselected.
- **Decision**: A background drop in the pane the drag started in does nothing unless Option forces a copy
  - **Why**: three cases, one rule. A plain drag that starts and ends inside its own pane is most often an aborted drag,
    so it stays silent, the way Finder does. An Option-held drag says the user meant it, so it duplicates the selection
    in place. A drop that crosses into the OTHER pane is deliberate by itself and always dispatches, even when both
    panes show the same folder: with no modifier the same-volume rule preselects Move there, which the backend counts as
    done and writes nothing for an item already in its destination. What the backend does with a copy that lands on its
    own source: `crates/cmdr-operations/src/transfer/DETAILS.md` § "Self-collision (duplicating in place)".
  - **Gotcha**: the verdict keys on the FORCED copy (`drop-operation.ts::isForcedCopyDrag`), never on the operation
    `pickDropOperation` resolved. Copy is also that function's fallback when the source path matches no registered
    volume root, so reading the resolved operation as intent would turn a slip into a duplicate.
  - Dropping onto a subfolder ROW inside the same pane was always valid, and the controller keeps drag auto-scroll alive
    through a background no-op, because scrolling is how the user reveals that subfolder target.
  - A drop never opens the rename editor a paste or an F5 duplicate ends in (`DROP_DUPLICATE_FOLLOW_UP`); a drag ends
    with the mouse. The split between the gestures that ask for a name and the ones that don't lives in
    `#lib/file-operations/transfer/DETAILS.md`.
  - No E2E covers the verdict, and the adjacent infrastructure only looks like it does: `triggerFileDrop` /
    `triggerSelfFileDrop` enter at `handleFileDrop`, downstream of the hit test, the modifier read, and this gate.
- **Decision**: Native drag auto-scroll is controller-driven and list-executed
  - **Why**: The controller owns drag lifecycle (`enter` / `over` / `drop` / `leave`) and can stop the
    `requestAnimationFrame` loop on every terminal path. The list owns layout-specific scroll state. FullList scrolls
    vertically when the pointer enters its top/bottom edge bands; BriefList scrolls horizontally when the pointer enters
    its left/right edge bands. After any scroll frame moves content, the controller re-runs hit testing at the last drag
    position so a stationary cursor can target newly revealed folder rows. Drop uses the final hit test's folder path,
    not stale highlight state.
- **Decision**: Block drops onto the source itself or into a descendant
  - **Why**: Dragging `/a/b` onto `/a/b` or into `/a/b/c` can't produce a sensible result. Invalid targets don't
    highlight and show "Can't drop here" in the overlay, matching the pre-existing same-pane no-op behavior. The check
    applies to both folder-row and pane-level targets, and covers external drags too.
- **Decision**: The ".." row is a regular folder drop target pointing to the parent path
  - **Why**: Gives users a quick "drop into parent" gesture. The source-descendant check exempts it naturally (the
    ancestor isn't a descendant of its children).
- **Decision**: Rich PNG drag image for external visibility, transparent 1x1 inside window
  - **Why**: Self-drags swap images mid-drag via `setDraggingFrame:contents:` (entered → transparent, exited → rich).
    DOM overlay provides feedback inside.
- **Decision**: Custom `native_drag/` module instead of the upstream `drag` crate
  - **Why**: The upstream crate uses a single-op mask (Move OR Copy) and doesn't publish `NSFilenamesPboardType`, which
    fails two ways: (1) wry's `collect_paths` reads `NSFilenamesPboardType` and panics if the auto-derivation fails, see
    [wry#1723](https://github.com/tauri-apps/wry/pull/1723) for the upstream fix; (2) terminals only accept
    `NSDragOperationCopy`, so a Move-only source mask makes them reject the drop entirely. For a LOCAL session our
    version advertises file-URL + legacy filenames (matching Finder) and always publishes a permissive op mask.
    Finder/IntelliJ behavior is unchanged (they read file URLs); terminals read the file URL / filenames and insert the
    path themselves; macOS modifier keys arbitrate the operation natively. For a VIRTUAL session each item carries an
    `NSFilePromiseProvider` and no legacy types (see the locality-aware layout above), so an external drop downloads the
    real bytes instead of materializing garbage.
- **Decision**: Local drags publish NO `public.utf8-plain-text` (match Finder exactly)
  - **Why**: Publishing the file path as `public.utf8-plain-text` (a "drop into terminal" affordance) maps to a
    `text/plain` item in a browser's `DataTransfer`. Some upload widgets branch on that and treat the drop as text, not
    a file, so a file dragged from Cmdr into a `<input type="file">` was ignored where the same file from Finder worked
    ([issue #28](https://github.com/getcmdr/cmdr/issues/28)). Finder and Forklift publish files only, and terminals read
    the file URL / filenames and insert the path themselves (a Finder drag into Warp inserts the path with no text
    item), so the text representation bought nothing and broke browser uploads.
  - **Guardrail**: don't re-add `public.utf8-plain-text` to local drags. If a future terminal genuinely needs it, scope
    it so it never rides alongside a file representation a browser would read.
- **Decision**: Modifier keys tracked via NSEvent.modifierFlags
  - **Why**: Tauri doesn't expose modifier state in DragDropEvent. Emits `drag-modifiers` event only when state changes.
- **Decision**: Drop operation follows Finder's volume-aware default plus Alt/Cmd/Shift modifiers
  - **Default**: same volume → Move, cross-volume → Copy (matches Finder's behavior on a stock macOS install).
  - **Alt (Option)** held → force Copy. Beats Cmd/Shift if both are held: the user is asking for Copy.
  - **Cmd** held → force Move. Matches Finder's force-move modifier.
  - **Shift** held → force Move. Windows convention; included as a friendly accelerator for cross-platform users.
  - **Why**: Earlier we kept Copy-as-default for safety, but it created a confusing inconsistency: dragging out of Cmdr
    to the Desktop becomes Move (macOS arbitrates the outgoing operation from the source mask + modifiers), so the same
    gesture meant different things inside vs. outside the app. Matching Finder removes that surprise. The confirmation
    dialog still catches mistakes, so we don't lose the safety net.
  - The same `pickDropOperation` runs for both the live overlay (`handleDragOver`) and the actual drop (`handleDrop`),
    fed by ONE source reader (`dropSource`: the recorded self-drag identity when there is one, else the pasteboard
    paths), so the two can't diverge. **Gotcha**: the overlay once read the pasteboard path while the drop read the
    recorded volume's root, so a drag out of a zip showed Copy and then opened the Move dialog; and an MTP self-drag the
    reverse.
  - **Out of an archive defaults to Copy** (`sourceInsideArchive`, by the recorded paths: a pasteboard path of an
    archive entry names no archive). The archive's drive is the target's, but taking a file out isn't a move on one
    disk, and only a zip can give one up. Cmd or Shift still forces Move.
  - **Into an archive defaults to Copy** too (`targetInsideArchive`, `dropTarget`: the WIDE
    `pathCrossesArchiveBoundary`, so a drop onto a `.zip` row counts as well as one inside an open zip). A Move would
    take the original off the disk, which Finder never does when adding to an archive. Cmd or Shift still forces Move.
  - **Gotcha**: a pane can sit at `~` or `~/Downloads` (a first run, the Home shortcut), which no volume root matches,
    so a same-disk drop onto such a pane read as cross-volume and preselected Copy, and the descendant guard compared
    two spellings of one folder. `targetPathOf` spells a `~` pane path out from the home folder (`toCanonical`, home
    fetched once by the controller, injectable as `homeDir`, the backend's app-path `getHomeFolder` by default) before
    either rule reads it. Found on the browser demo, whose panes start at `~` (2026-11-04).
- **Decision**: Internal-drop modifier semantics align with the outgoing arbitration macOS does for us
  - **Why**: For drags out to other apps, AppKit arbitrates the operation from the source mask plus modifiers (Alt →
    Copy, Cmd → Move, Ctrl-Alt → Link). We own the choice for internal drops, so we replicate the same Alt/Cmd
    convention. Shift is an extra Move accelerator for Windows-trained users; Link isn't supported.
- **Decision**: Viewport position correction only in dev mode
  - **Why**: DevTools docked mode shrinks viewport but Tauri reports window-relative positions. Offset computed via
    `outerSize()` vs `innerHeight`. Zero overhead in prod.
- **Decision**: Self-drag op override: swizzle returns our resolved `NSDragOperation`, not wry's
  - **Why**: Wry's stock `draggingEntered:`/`draggingUpdated:` returns `NSDragOperation::Copy` unconditionally for file
    pasteboards. Without an override, macOS would always draw the green "+" copy badge inside our window even when the
    user is performing a Move. The swizzle in `drag_image_detection.rs` forwards to wry's implementation (so Tauri's
    `onDragDropEvent` keeps firing), then substitutes the return value with our resolved op when `SELF_DRAG_ACTIVE` is
    true. The frontend pushes the resolved op via `setSelfDragResolvedOperation` from both `handleDragOver` (target
    hover changes) and the `drag-modifiers` event handler (modifier-only changes), deduped to op transitions only so IPC
    traffic is minimal. External drag-in is unaffected (`SELF_DRAG_ACTIVE` is false then, so wry's default applies).

## Gotchas

- **Gotcha**: `startDrag()` resolves before macOS delivers drag events
  - **Why**: Self-drag state (rich image path, active flag) must NOT be cleared from async JS after `startDrag`. Only
    cleared on drop/leave via `endSelfDragSession()`. Temp PNG files survive entire drag session (cleanup deferred via
    `pendingImagePath`).
- **Gotcha**: Each drag owns a uniquely named temp image (`$TEMP/cmdr-drag-<time>-<n>-<random>.png`)
  - **Why**: The drop handler ends a session with `void endSelfDragSession()`, whose remove runs after an overlay IPC.
    With one shared file name, a drag started right after a drop wrote the file, then the old session's late remove
    deleted it, and the backend refused the start with "Drag icon missing" (ERR-R53YX). A session now removes only its
    own path. A session that never reached a drop (it ended outside the window) gets its file removed when the next drag
    claims its own (`claimTempDragImage`); the OS runs one drag at a time, so that drag is over. The random part keeps a
    dev and a prod instance, which share `$TEMP`, apart.
- **Gotcha**: The threshold handler fires `perform*Drag` with `void`, so each runs through `endDragOnFailure`
  - **Why**: Any step can reject (the selection snapshot, an overlay IPC, the backend refusing the start). Uncaught, it
    became an `FE:uncaught` that auto-sent an error report for a drag the user simply retries. The wrapper logs WARN and
    runs `endNativeDrag`, so a refused start leaves no self-drag flag, identity, or temp image behind.
- **Gotcha**: Swizzle must catch panics across FFI boundary
  - **Why**: All native calls wrapped in `catch_unwind` + `warn_once` to prevent crashes mid-drag. Gracefully degrades
    if wry renames `WryWebView` or Apple removes deprecated APIs.
- **Gotcha**: `setDraggingFrame:contents:` modifications persist globally
  - **Why**: Transparent swap in `draggingEntered:` would remain visible outside without swap-back in `draggingExited:`.
    Session-level image (from `startDrag`) is separate.
- **Gotcha**: Re-entry detection uses fingerprint (count + first 5 paths)
  - **Why**: O(1) check on drag enter, avoids iterating 50k+ paths. Restores `isDraggingFromSelf` flag if match.
- **Gotcha**: Icon loading is async
  - **Why**: Canvas renderer preloads all icons in parallel. Falls back to geometric shapes (filled rect = file, open
    rect = folder) on cache miss.
- **Gotcha**: Middle-truncation preserves extensions
  - **Why**: `"very-long-filename.txt"` → `"very-lon…me.txt"`. Splits basename, keeps extension intact.
- **Gotcha**: External drags with large images suppress overlay
  - **Why**: If source preview is > 32x32, hide Cmdr's overlay. Self-drags always show overlay (OS image is transparent
    inside).
- **Gotcha**: Drag image shows 12 names max, overlay shows 20 max
  - **Why**: Different limits: canvas is fixed-size retina-aware, DOM is flexible. Truncation: first 8/10 + "and N
    more".
- **Gotcha**: `public.file-url` must be set with `setString:` not `setPropertyList:`
  - **Why**: Setting it via the property-list path (e.g., from `NSURL.pasteboardPropertyListForType:`) produces a value
    AppKit can't parse back into a URL. It logs "An invalid URL was found on the pasteboard" and breaks downstream
    derivations like `NSFilenamesPboardType`. Use `[item setString: url.absoluteString forType: "public.file-url"]`.
- **Gotcha**: Stock wry panics on self-drag re-entry without `NSFilenamesPboardType`
  - **Why**: `wry-0.54.x::wkwebview::drag_drop::collect_paths` reads only the legacy `NSFilenamesPboardType` and
    `unwrap()`s. AppKit advertises the type as "available" via auto-derivation but fails to produce the property list,
    hitting the unwrap. We always publish `NSFilenamesPboardType` explicitly on the first dragging item.
    [wry#1723](https://github.com/tauri-apps/wry/pull/1723) fixes this upstream by switching `collect_paths` to
    `readObjectsForClasses:[NSURL]options:`. Once that PR lands and the fix ships in a wry release we consume, drop our
    `NSFilenamesPboardType` publishing.
- **Gotcha**: Source op mask must include the destination's required operation
  - **Why**: The destination's `draggingEntered:` is constrained to the source's mask. Terminals only accept
    `NSDragOperationCopy`; if the source publishes Move-only, the drop is rejected and the drag animates back. Publish a
    permissive mask (`Copy | Link | Generic | Move`) and let macOS modifier keys arbitrate.
- **Gotcha**: The green "+" copy badge and the red multi-item count circle are macOS-rendered, not ours
  - **Why**: AppKit's dragging service composites both adornments on top of whatever drag image we hand it. There's no
    public API to disable, restyle, or recolor them: they're system UI. The "+" tracks the resolved `NSDragOperation`
    (`Copy` → green +, `Link` → curly arrow, `Move`/`Generic` → no badge); the count circle appears whenever there are
    > 1 `NSDraggingItem`s on the pasteboard. Even when the OS image is swapped to transparent for self-drags, the badges
    > still draw because they're separate sprites near the cursor, not painted onto the image surface. Don't try to
    > replace or skin them. Invest custom branding into `DragOverlay.svelte` instead, which is fully under our control.
- **Gotcha**: For cross-volume self-drags, the "+" badge may appear ~1–2 frames late
  - **Why**: Both `performSingleFileDrag` and `performSelectionDrag` seed the swizzle with `'move'` via
    `setSelfDragResolvedOperation` right before `startDrag`, so the same-volume case (the default, most common) shows no
    "+" from frame one. For cross-volume drags the resolved op is `'copy'`, but JS only learns the target volume after
    the first `handleDragOver`, so the badge flips from "no +" to "+" on the next `draggingUpdated:`, a slight "+"
    appearing late, ~5–30ms. Picked this direction over the reverse because a badge appearing later feels intentional,
    while a badge appearing-then-disappearing reads as a glitch.

## Windows

Code: `apps/desktop/src-tauri/src/commands/file_system/drag/platform/windows/` (`mod.rs` drag out and install,
`drop_target.rs`, `data_object.rs`, `effects.rs` for the pure rules, `tests.rs` on the Windows CI lane). Locality is
shared with macOS (`apps/desktop/src-tauri/src/commands/file_system/drag/platform/locality.rs`).

### Drag in (#1311)

- **Why #1311 broke drops** (diagnosed from code, wry 0.57.0 and tauri-runtime-wry 2.12.5, 2026-11-24): the paths were
  already crossed (commit `093de07e20`), but (1) wry's `ScreenToClient` positions are PHYSICAL pixels, passed through
  as-is, while macOS's are points, so at any display scale above 100 % the hit test read a spot 1.25–2 times further
  right and down: the wrong row, the wrong pane, or nothing; (2) no modifier reached the page (OLE holds the keyboard
  during a drag and nothing sent `drag-modifiers`), and the keys meant were Finder's; (3) wry shows Copy for every drag
  and never sets the effect a drop answers, so the source read back every effect it allowed, Move included.
- **Cmdr's own `IDropTarget`** (`drop_target.rs`) is registered on each webview's windows in place of wry's, from
  `apps/desktop/src-tauri/src/tauri_builder.rs`'s webview hook, by enumerating the controller's parent window's children
  as wry does and replacing only where a target was revoked. It sends `native-drag-drop` (paths crossed in Rust through
  `commands/native_paths.rs::answer`) and `drag-modifiers` (OLE's key state) to its own webview. The door listens to
  Tauri's event too, so a window whose replacement didn't take still works as before.
- **Cursor**: the frontend pushes its resolved op for every drag (`setSelfDragResolvedOperation`, `none` where nothing
  can be dropped), and `DragOver` shows it, falling back to an effect the source allows. Nothing pushed yet reads Copy.
  Another app's drag starts with nothing resolved; Cmdr's own keeps the `move` seeded at drag start.
- **Drop answers Copy at most** (`effects::drop_effect`), and nothing where the frontend resolved no target. Cmdr's
  dialog does the move itself after the person confirms; telling the source Move would let it delete the originals first
  (the Shell's non-optimized move).
- **Taken drags**: `CF_HDROP`, or anything carrying Cmdr's private format (a phone or search-results self-drag offers no
  files). Text, links, and browser images (`CFSTR_FILEDESCRIPTOR`) are refused, as wry did; the Windows twin of macOS's
  promise drops is open work.
- **Temp-backed sources** (7-Zip and archivers like it extract to `%TEMP%` for the drag and delete the files once their
  `DoDragDrop` returns, which is right after our `Drop`): the dialog opens on paths that are already gone. The kind
  probe reads them as unknown (approximate counts), and the transfer stops with the copy engine's "source is gone"
  dialog. Honest, not useful; copying such a drop needs the bytes taken during `Drop` (with `CFSTR_FILEDESCRIPTOR`, open
  work). Unverified on a real Windows machine.
- **UI thread**: every `IDropTarget` method runs there, inside the source's drag loop: it reads the data object (memory)
  and emits, with no disk I/O. Emits from the UI thread run at once (tauri-runtime-wry's `send_user_message`).

### Drag out (task 42b)

- **`SHDoDragDrop` with the Shell's own data object** (`BHID_DataObject` on a Shell item array of the dragged items' ID
  lists): the object Explorer drags, so every target that takes an Explorer drag takes Cmdr's (`CF_HDROP`, the ID list,
  drop descriptions), and the Shell draws Explorer's drag image (thumbnails, count). No `DROPFILES` is written. The
  frontend's PNG drag image is unused on Windows. Items from several folders: `files_data_object` checks the object
  carries every item as `CF_HDROP` and else builds it from absolute ID lists under the desktop
  (`SHCreateDataObject(NULL, …)`); a test drags two folders' files. Search results drag as a virtual session today
  (macOS parity), so a pane never sends several folders yet.
- **Offered effects**: Copy, Move, and Link, Explorer's own set; the target picks by its rules and the keys (Explorer:
  Move on the same drive, Copy across, Ctrl copies, Shift moves, Alt makes a shortcut). Explorer does the file operation
  itself. A target that does a non-optimized move (copies, then leaves the delete to its source) gets a copy: Cmdr
  deletes nothing when the drag returns.
- **Threads**: `start_drag_paths` returns at once (the frontend expects that, as on macOS). The ID lists
  (`SHParseDisplayName`, which asks the file system and can wait on a share) are built on a fresh 8 MB-stack thread in
  an STA (`platform::shell::in_apartment`); the drag then runs on the UI thread through `run_on_main_thread`.
  `SHDoDragDrop` is modal and pumps messages, so the window paints and IPC answers (wry completes requests through its
  window's messages); events other threads post through Tauri's event loop wait for the drop.
- **Every end reaches the frontend** (`drag_out.rs::DragOutEnd`, event `drag-out-ended`, handled by
  `drag-out-event-bridge.ts` → `drag-drop.ts::endNativeDrag`): dropped, cancelled, or never started. A drag that never
  started otherwise left the self-drag flag and identity set, and the next drop from Explorer moved the OLD selection.
  It never starts when the button came up during the lookup (checked before each item and again before the drag, since
  starting then would drop wherever the cursor is), when the apartment, window, or data object fails, or when an item
  has no Shell name: that refuses the whole drag with the existing drag-out failure toast naming it
  (`drag-out-session-complete`, nothing copied), ❌ never a drag that quietly leaves it out. A drag still looking up
  items when a newer one starts gives way silently (a generation counter), so two modal drags never queue; the newer one
  owns the frontend's state. A refused `startDragPaths` ends it the same way (`startNativeDrag`).
- **Long and verbatim paths**: each item is parsed in its plain form first (`C:\…`, `\\server\share\…`), then as sent
  (`data_object.rs::shell_spellings`). Past `MAX_PATH` the Shell names the file but its data object offers no `CF_HDROP`
  for it (Windows CI runner, `tests.rs`, 2026-11-25), so no target could take it: such an item refuses the drag with the
  failure toast naming it (`fits_cf_hdrop`), as an item without a Shell name does. Explorer can't drag these either.
- **Drop targets are revoked** when their window is destroyed (`WindowEvent::Destroyed`; a child already gone answers an
  error, harmlessly).
- **Virtual sessions** (phone, a server Cmdr reaches itself, search results, inside an archive or a repo's history)
  carry Explorer's virtual-file formats (task 43; code: `windows/virtual_files/` for the COM objects,
  `platform/virtual_offer/` for the walk, the reader, and the outcome fold, plain Rust tested on every OS):
  - **`CFSTR_FILEDESCRIPTORW`**: one descriptor per entry, every dragged folder flattened into `Trip\Day 1\x.jpg`
    relative paths, parents before children, with size, write time, attributes, and `FD_PROGRESSUI` (Explorer's own
    progress and its "Replace or skip" dialog). The walk runs the first time a target asks (lazy: a big folder doesn't
    delay the drag's start, and a drop back on Cmdr never walks) and is kept for the session. It's heap-held and
    link-guarded like the macOS promise walk.
  - **`CFSTR_FILECONTENTS`**: per file index, an `IStream` reading the volume (`OfferReader`, opened on the first
    `Read`, which fills the buffer and goes short only at the end). Explorer's Cancel releases the stream, which drops
    the volume's read stream and stops the transfer. A failed read answers a Win32 code typed from the `VolumeError`
    (`win32_code_for`), so Explorer's own error dialog names the cause.
  - **Off the UI thread, by apartment**: both objects live in the multithreaded apartment (`Agile = false`, so ❌ never
    the free-threaded marshaler), made and marshaled on an MTA thread
    (`platform::apartment::in_multithreaded_apartment`, which holds the MTA for the process's life), and the UI thread
    drags a proxy. Explorer's calls from its process, the walk and every `Read` included, then run on COM's MTA threads,
    where blocking on a phone is fine.
  - **Asynchronous** (`IDataObjectAsyncCapability`): Explorer copies on a thread of its own and `SHDoDragDrop` returns
    at the drop, so Cmdr's event loop doesn't wait out a long copy.
  - **Errors**: Explorer shows its own progress and errors; Cmdr adds the existing drag-out failure toast
    (`drag-out-session-complete`) only when it saw a failure, once the target has let go of the object and its streams.
    An item whose tree can't be read, or that holds a name a descriptor can't carry (a `\` from a POSIX server, a
    character Windows refuses) or a path past `MAX_PATH`, is left out whole and named in that toast, ❌ never a folder
    that quietly lands without a file. No new copy.
  - **Mixed selections**: one locality per session (`locality.rs`). A selection holding any routed item (inside a
    `.zip`) goes virtual whole, its real files read through the same volume. Mixing `CF_HDROP` and descriptors in one
    object isn't offered: Explorer prefers `CF_HDROP` and would drop the virtual items silently.
  - **Gaps**: no drag image beyond the Shell's default; the downloads watcher may toast a drop into Downloads (macOS
    notes Cmdr's own writes there, Windows knows no destination); a walk Explorer waits on can't be cancelled
    mid-folder.
  - **Unverified on a real desktop** (an OLE drag needs real hands): the CI lane drives the object through its COM
    interfaces and a proxy, and `explorers_folder_takes_the_virtual_drop` (ignored, run on a Windows desktop) drops it
    on Explorer's own folder target. Manual checklist: drag to Explorer and to the desktop, from a phone, a direct-SMB
    share, SFTP, WebDAV, S3, and inside a `.zip`: one file, several, a folder tree, a name collision (Explorer's
    dialog), a 1 GB file (Explorer's progress, Cancel stops the device transfer), unplugging mid-copy (Explorer's error
    plus Cmdr's toast), dropping back on Cmdr (no walk, the self-drag path), and the UI staying live throughout.
- **Decision: no `drag` crate** (crabnebula-dev/drag-rs 2.1.1, 121 stars, pushed 2026-11-24, checked 2026-11-24 via the
  GitHub API): its Windows arm links `windows` 0.52 (a second copy beside our 0.62), offers ONE effect (Copy or Move,
  the single-op mask the macOS decision above already rejected), `unwrap()`s the Shell calls, and parses paths on the UI
  thread. Its Shell-data-object approach is the one adopted here.

### Modifier keys

The `dropModifiers` platform convention (`#lib/platform`, from `platform/conventions.rs`) says what the keys mean:
Finder's (Option copies, Cmd or Shift moves) on macOS, Explorer's (Ctrl copies, Shift moves) on Windows and Linux.
Ctrl+Shift copies (Cmdr makes no links; Ctrl wins as Option does), and Alt or the Windows key force nothing.
`isForcedCopyDrag` follows it, so a background drop in its own pane duplicates with Ctrl on Windows.

### Right-button drags

The `rightDrag` convention (`platform/conventions.rs`) says whether the right button drags: `asksOnDrop` on Windows
(Explorer's right-drag), `none` on macOS (Finder has none) and Linux (wry's GTK drop doesn't say which button carried
it, and Cmdr drags nothing out there).

- **Drag start**: where it's `asksOnDrop` (`drag-drop.ts::rightButtonDrags`), a right press on a row arms the same drag
  tracking a left one does (`full-list-mouse.ts::planRowMouseDown`, for both views), but never moves the cursor,
  selects, or starts a rename on press: the pressed row gets the cursor only once the drag starts, so a right-click with
  no drag stays the context menu's. Crossing the threshold also arms a one-shot `contextmenu` swallower until the next
  press, in case the release raises one after OLE's drag loop ends.
- **The button on drop**: OLE's key state at `Drop` no longer holds the released button, so `drop_target.rs` remembers
  `MK_RBUTTON` from `DragEnter` / `DragOver` and sends `rightButton` on `native-drag-drop`'s drop. That covers drags
  from Explorer and Cmdr's own (`SHDoDragDrop`'s default drop source runs a right-button drag as well; unverified on a
  real Windows machine, 2026-12-08). The drop still answers its source Copy at most.
- **The menu**: `handleDrop` runs every guard first (no target, same pane, into itself), then asks through
  `#lib/context-menu/window-context-menu.ts::askDropChoice`: Copy here, Move here, a line, Cancel, the plain drop's
  operation first where Explorer puts its bold default (`drop-choice-menu.ts`). A pick opens the transfer dialog with
  that operation; Cancel or a dismissal reports `drop_received{outcome: cancelled}` and does nothing. No "Create
  shortcuts here": Cmdr makes no links.
- **A right-drag out to Explorer** gets Explorer's own menu: the target asks there, not Cmdr.

## Tests

- **The drag-drop controller suite is split in two on purpose**: `drag-drop-controller.svelte.test.ts` (handler
  contracts, including the self-drag-identity scenarios) and `drag-drop-controller.listeners.svelte.test.ts` (Tauri
  listener registration + the enter→over→drop cycle), sharing volume constants and builders from
  `drag-drop-controller.test-fixtures.ts` (scaffolding, no tests of its own). The `vi.mock` blocks stay DUPLICATED per
  file: vitest hoists them per module, so they can't move into the shared fixtures.

The drag-drop controller owns native drag auto-scroll lifecycle because it sees every terminal drag path (`drop`,
`leave`, `cleanup`). `FilePane.autoScrollDuringDrag` forwards one animation-frame scroll request to the active list; the
list owns whether that means vertical Full-mode scroll or horizontal Brief-mode scroll.

## Platform support

macOS and Windows as above. Linux takes drops through wry with no drag out (`platform/linux.rs`), untested.
`drag-image-size` fires on macOS only (elsewhere the overlay always shows).
