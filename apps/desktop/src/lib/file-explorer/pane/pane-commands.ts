import {
  findFileIndex,
  findFileIndices,
  getSelectionSnapshot,
  refreshListing,
  toggleTags,
} from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { NO_LISTING, resolveSnapshotPaths, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { McpSelectMode, McpSelectRows, ConfirmDialogType } from '#lib/commands/index.js'
import type { CursorItemDescription, ToolOpenAnswer, ToolOpenGate } from './opening/entry-activation'
import { createViewerStepFollower } from './opening/viewer-step-follower'
import { routeTypingKey } from './type-to-jump/type-to-jump-keys'
import { readPressedRows } from './listing/pressed-rows'
import { applyOnceRowsHold, viewChangeLanded } from './listing/settled-rows'
import { flushPaneForTool, rowsChanged, rowsUnsettled, settleForTool } from './mcp/pane-flush'
import {
  findResultPaths as findPathsAmongResults,
  findResultRows,
  refuseSharedNames,
  type NamedResult,
  type ResultRows,
} from './mcp/result-rows'
import { capabilitiesForPane } from './volume/volume-capabilities'
import {
  readSelectedPathsForCopy as readSelectedPathsForCopyFrom,
  type SelectedPathsRead,
} from '../selection/selected-paths-read'
import {
  readSelectionAttachments as readSelectionAttachmentsFrom,
  type SelectionAttachmentsRead,
} from '../selection/selection-attachments-read'
import type { SelectionActionArgs } from '../../../routes/(main)/explorer-api'
import type { QuickLookKeyEventPayload } from '../quick-look/quick-look-state.svelte'
import type { FilePaneAPI } from './types'
import type { RowStateToken } from './listing/pane-row-state'
import type { FileEntry } from '../types'
import type { ListingError } from '#lib/ipc/bindings.js'
import type { createDialogState } from './dialogs/dialog-state.svelte'
import type { ConfirmOptions } from './dialogs/dialog-props'
import { verdictForNamePress, type ProgrammaticConfirmVerdict } from './dialogs/programmatic-confirm'
import type { PaneAccess } from './pane-access'
import { announceRowsStillSettling } from './file-operations/operation-start-gate'
import { toBackendSelectionOrCursor } from '#lib/file-operations/transfer/transfer-dialog-utils.js'

type DialogState = ReturnType<typeof createDialogState>

/** What the Multi-Rename Tool opens a session over (`openMultiRename`). */
export interface MultiRenameSelection {
  listingId: string
  /** Backend row numbers in row order, or `null` for every row the pane shows. */
  selectedIndices: number[] | null
  /** The pane's applied listing sequence the row numbers belong to. */
  expectedSequence: number
}

/**
 * Read-only / delegating command bodies for the MCP + palette surface, lifted
 * out of `DualPaneExplorer` so the action-routing, key-intercept, and snapshot
 * branches are headless-testable. Reads pane state through `PaneAccess`; the
 * component keeps one-line `export function` delegates for every member.
 *
 * State writers (navigation, focus, sort, volume change) stay in the component
 * this phase: extracting them would mean threading mutable state through
 * callbacks, which is the explorer-store phase's job, not this factoring.
 */
export function createPaneCommands(access: PaneAccess, dialogs: DialogState) {
  function confirmDialog(
    dialogType: ConfirmDialogType,
    onConflict?: string,
    options?: ConfirmOptions,
  ): Promise<ProgrammaticConfirmVerdict> {
    if (dialogType === 'rename') return commitOpenRename(options?.name)
    return dialogs.confirmOpenDialog(dialogType, onConflict, options)
  }

  /** The rename editor belongs to a pane, so it's looked for on both. */
  async function commitOpenRename(name: string | undefined): Promise<ProgrammaticConfirmVerdict> {
    const pane = (['left', 'right'] as const).map((side) => access.getPaneRef(side)).find((ref) => ref?.isRenaming())
    if (!pane) return { pressed: false, refusal: 'notReady' }
    return verdictForNamePress(await pane.commitRenameFromTool(name))
  }

  /**
   * Open/toggle volume chooser for the specified pane.
   * Closes the other pane's header menu, so only one is open across the whole window.
   */
  function toggleVolumeChooser(pane: 'left' | 'right') {
    access.getPaneRef(access.otherPane(pane))?.closeHeaderMenu()
    access.getPaneRef(pane)?.toggleVolumeChooser()
  }

  /**
   * Open volume chooser for the focused pane.
   * Closes the other pane's header menu first.
   */
  function openVolumeChooser() {
    access.getPaneRef(access.otherPane(access.getFocusedPane()))?.closeHeaderMenu()
    access.getPaneRef(access.getFocusedPane())?.openVolumeChooser()
  }

  /**
   * Open/toggle the FOCUSED pane's favorites menu (⌃D). Same one-at-a-time rule: the other
   * pane's header menu closes, and the chip itself keeps the switcher and this one apart.
   */
  function toggleFavoritesMenu() {
    access.getPaneRef(access.otherPane(access.getFocusedPane()))?.closeHeaderMenu()
    access.getPaneRef(access.getFocusedPane())?.toggleFavoritesMenu()
  }

  /** `pane.quickFilter` (⌃S), on the FOCUSED pane. */
  function cycleQuickFilter() {
    access.getPaneRef(access.getFocusedPane())?.cycleQuickFilter()
  }

  /**
   * Close whichever header menu is open, on both panes.
   */
  function closeHeaderMenus() {
    for (const side of ['left', 'right'] as const) {
      access.getPaneRef(side)?.closeHeaderMenu()
    }
  }

  /**
   * Get the path and filename of the file under the cursor in the focused pane.
   *
   * ❗ Re-reads the row (`refreshCursorEntry()`), ❌ never the displayed cursor entry:
   * that one refetches a beat after a cursor move, so arrow-down then F4 would act on
   * the row the cursor just left. The entry's own `path` is the answer on every pane,
   * including search results, whose `currentPath` is an opaque `search-results://` URL.
   */
  async function getFileAndPathUnderCursor(): Promise<{
    path: string
    filename: string
    iconId: string
    isDirectory: boolean
  } | null> {
    const entry = await access.getPaneRef(access.getFocusedPane())?.refreshCursorEntry()
    if (!entry || entry.name === '..') return null
    return { path: entry.path, filename: entry.name, iconId: entry.iconId, isDirectory: entry.isDirectory }
  }

  /**
   * The path the "copy path" command puts on the clipboard: the cursor entry's own
   * path, or — when the cursor sits on the synthetic `..` row — the focused pane's
   * OWN directory. Standing on `..` in `~/Downloads` copies `/Users/…/Downloads`,
   * the same path you'd get by navigating up and putting the cursor on that folder.
   *
   * Null when the pane has no cursor entry at all (an empty listing with no `..`
   * row), so the caller no-ops rather than copying a pane path nobody pointed at.
   * The `..` row only exists where `hasParent` holds, which the snapshot pane never
   * does — so the pane path read here is always a real filesystem path, never the
   * opaque `search-results://<id>` URL.
   */
  async function getPathToCopyUnderCursor(): Promise<string | null> {
    const focusedPane = access.getFocusedPane()
    const entry = await access.getPaneRef(focusedPane)?.refreshCursorEntry()
    if (!entry) return null
    if (entry.name !== '..') return entry.path
    return access.getPanePath(focusedPane) || null
  }

  /** The focused pane's selection as paths for copy-path / copy-filename (`selected-paths-read.ts`). */
  function readSelectedPathsForCopy(): Promise<SelectedPathsRead> {
    return readSelectedPathsForCopyFrom(access)
  }

  /** The focused pane's selection (or cursor row) as Ask Cmdr attachments (`selection-attachments-read.ts`). */
  function readSelectionAttachments(): Promise<SelectionAttachmentsRead> {
    return readSelectionAttachmentsFrom(access)
  }

  /**
   * The focused pane's cursor row as "Open terminal here" needs it: a name (so the
   * synthetic `..` row can be told apart), a path, and whether it's a folder.
   *
   * Separate from `getFileAndPathUnderCursor`, which drops `..` and carries no
   * folder flag. That arm's callers act on a FILE; this one has to decide between
   * the folder under the cursor and the pane's own, and `..` is a real answer
   * there rather than "no entry". The rules themselves live in the pure
   * `#lib/open-terminal/terminal-target.ts`; this is only the read.
   *
   * ❗ `refreshCursorEntry()`, ❌ never the plain `getCursorEntry()`: that one is
   * one `get_file_at` round trip behind the cursor, so arrow-down then ⌥⌘T would
   * open the folder the cursor just LEFT.
   */
  async function getCursorRowForTerminal(): Promise<{ name: string; path: string; isDirectory: boolean } | null> {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    const entry = await paneRef?.refreshCursorEntry()
    if (!entry) return null
    return { name: entry.name, path: entry.path, isDirectory: entry.isDirectory }
  }

  /**
   * Toggle a Finder system color tag (index 1..=7) on the focused pane's selection,
   * or on the cursor entry when nothing is selected (mirrors how the file F-key ops
   * fall back to the cursor). Resolves the selection to paths through
   * `readPressedRows` (revision checked, waiting out a busy folder; rows that never
   * settle tag nothing, with the toast, never the neighbor), then calls the `toggle_tags` IPC — it writes the
   * tags and refreshes the cached listing, so the dots update without extra work here.
   * A results pane has no listing: its snapshot names the rows, as the menu's circles
   * do, and `#lib/search/snapshot-tags.ts` updates the dots.
   * Best-effort: a write failure is logged backend-side and surfaces as no visible
   * change, never a thrown dispatch.
   */
  async function toggleTagOnFocusedSelection(color: number): Promise<void> {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) return
    const snapshotId = snapshotIdFromPanePath(access.getPanePath(access.getFocusedPane()))
    if (snapshotId !== null) {
      const rows = resolveSnapshotPaths(snapshotId, paneRef.getSelectedIndices(), paneRef.getCursorIndex())
      if (rows.length > 0) await toggleTags(NO_LISTING, rows, color)
      return
    }
    const listingId = paneRef.getListingId()
    if (!listingId) return

    const includeHidden = access.getShowHiddenFiles()

    let paths: string[]
    if (paneRef.getSelectedIndices().length > 0) {
      const pressed = await readPressedRows(
        paneRef,
        async ({ backendRows, expectedSequence }) =>
          (await getSelectionSnapshot(listingId, includeHidden, backendRows, expectedSequence)).paths,
        { cursorFallback: false },
      )
      if (pressed.kind !== 'read') return
      paths = pressed.value
    } else {
      const cursorPath = paneRef.getPathUnderCursor()
      const filename = paneRef.getFilenameUnderCursor()
      if (!cursorPath || !filename || filename === '..') return
      paths = [cursorPath]
    }
    if (paths.length === 0) return
    await toggleTags(listingId, paths, color)
  }

  /**
   * Simulate a key press on the focused pane (for commands like Enter to open).
   */
  function sendKeyToFocusedPane(key: string) {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    const event = new KeyboardEvent('keydown', { key, bubbles: false })
    paneRef?.handleKeyDown(event)
  }

  /**
   *  Opens the entry under the focused pane's cursor and waits for it to complete.
   *  Unlike `sendKeyToFocusedPane('Enter')`, this returns a Promise so MCP can ack on
   *  real completion (directory listing finished, or OS open-with-default dispatched)
   *  rather than guessing via state-push heuristics that don't fire for OS-opened
   *  files. Used by the `open_under_cursor` round-trip in `mcp-listeners.ts`.
   */
  async function openItemUnderCursor(): Promise<void> {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) throw new Error('Focused pane is not available')
    await paneRef.openCursorItem()
  }

  /** What opening the focused pane's cursor entry would do, for `open_under_cursor`'s question. */
  function describeItemUnderCursor(): CursorItemDescription | null {
    return access.getPaneRef(access.getFocusedPane())?.describeCursorItem() ?? null
  }

  /** `openItemUnderCursor` for a tool, checked against what a person agreed to. */
  async function openItemUnderCursorForTool(gate: ToolOpenGate): Promise<ToolOpenAnswer> {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) throw new Error('Focused pane is not available')
    return paneRef.openCursorItemForTool(gate)
  }

  /**
   * Opens the native context menu on the focused pane's cursor row (`⌃⏎`), anchored
   * there rather than at the pointer. No pane focused, no menu.
   */
  async function openContextMenuAtCursor(): Promise<void> {
    await access.getPaneRef(access.getFocusedPane())?.openContextMenuAtCursor()
  }

  /** Browse inside the focused pane's cursor entry (the palette's Browse inside). */
  async function browseInsideItemUnderCursor(): Promise<void> {
    await access.getPaneRef(access.getFocusedPane())?.browseInsideCursorItem()
  }

  /** Open the focused pane's cursor entry in its default app (the palette's Open in app). */
  async function openItemUnderCursorInDefaultApp(): Promise<void> {
    await access.getPaneRef(access.getFocusedPane())?.openCursorItemInDefaultApp()
  }

  /** View the focused pane's cursor entry in the app a Cmdr rule names for it (View in app). */
  async function viewItemUnderCursorInApp(): Promise<void> {
    await access.getPaneRef(access.getFocusedPane())?.viewCursorItemInApp()
  }

  /** Open the focused pane's cursor folder in a new tab there (the palette and the right-click menu). */
  async function openFolderUnderCursorInNewTab(): Promise<void> {
    await access.getPaneRef(access.getFocusedPane())?.openCursorFolderInNewTab()
  }

  /**
   * Get the focused pane identifier.
   * Used by MCP context tools.
   */
  function getFocusedPane(): 'left' | 'right' {
    return access.getFocusedPane()
  }

  /**
   * Route a key event forwarded by the native Quick Look panel back into the
   * focused pane. The panel is the key window while it's open, so DOM keydowns
   * never reach our webview — `previewPanel:handleEvent:` in the Rust delegate
   * is the only path arrow keys / type-to-jump can travel.
   *
   * We synthesise a `KeyboardEvent` and hand it to the pane's `handleKeyDown`
   * directly. Plan note (specs/quick-look-plan.md "Why we forward keys via a
   * Tauri event"): re-dispatching via `paneEl.dispatchEvent` would create an
   * `isTrusted: false` event with suppressed defaults; calling the handler
   * function is the cleaner cut and matches how `sendKeyToFocusedPane` already
   * works for MCP-driven nav.
   *
   * Surface covered: ArrowUp/Down/Left/Right, PageUp/PageDown, Home/End,
   * Enter (open), Backspace (parent), and printable letters/digits for
   * type-to-jump. Shift+Space close is handled in the listener before this
   * method is called.
   *
   * Type-to-jump is intercepted by `handleKeyDown` _above_ FilePane in the
   * normal DOM path, so we mirror that intercept here: a printable letter/
   * digit goes straight to `handleJumpKeystroke`, and reset keys
   * (arrows/page/home/end/enter/tab/backspace) clear the buffer before
   * falling through to the navigation handler.
   *
   * The panel forwards no keyups, so a held Backspace's claim ends on the next
   * fresh keydown instead; `repeat` is what keeps its repeats off `nav.parent`.
   */
  function routePanelKey(payload: QuickLookKeyEventPayload) {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) return
    const event = new KeyboardEvent('keydown', {
      key: payload.key,
      code: payload.code,
      shiftKey: payload.shiftKey,
      metaKey: payload.metaKey,
      altKey: payload.altKey,
      ctrlKey: payload.ctrlKey,
      repeat: payload.repeat,
      bubbles: false,
    })
    // Mirror DualPaneExplorer's `handleKeyDown` type-to-jump intercept: the
    // panel-forwarded path bypasses the DOM listener, so without this the
    // pane's `handleKeyDown` would never see letters/digits as jump chars
    // (FilePane delegates type-to-jump to its parent — see the intercept
    // in this component's own `handleKeyDown` above).
    if (routeTypingKey(paneRef, event)) return
    paneRef.handleKeyDown(event)
  }

  /** Handle selection action from the keyboard/palette dispatch and MCP. `startIndex`/`endIndex` only matter for `'selectRange'`. */
  function handleSelectionAction({ action, startIndex, endIndex }: SelectionActionArgs) {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) return

    switch (action) {
      case 'clear':
      case 'deselectAll':
        paneRef.clearSelection()
        break
      case 'selectAll':
        void paneRef.selectAll()
        break
      case 'invert':
        void paneRef.invertSelection()
        break
      case 'selectSameKind':
        // Two round trips (the cursor row, then the whole-listing snapshot), so
        // it's the one async arm. Fire-and-forget like every other arm here: the
        // selection lands when it lands, and nothing acks this command.
        void paneRef.selectSameKind()
        break
      case 'toggleAtCursor':
        paneRef.toggleSelectionAtCursor()
        break
      case 'toggleAtCursorAndMoveDown':
        paneRef.toggleSelectionAndMoveDownAtCursor()
        break
      case 'selectRange':
        if (startIndex !== undefined && endIndex !== undefined) {
          paneRef.selectRange(startIndex, endIndex)
        }
        break
    }
  }

  /**
   * Bulk-apply matched indices to the focused pane's selection set. Called by
   * the Selection dialog on commit. Mode is `'add'` for "Select files…" and
   * `'remove'` for "Deselect files…". No-op when no pane is focused.
   */
  function applyIndicesToFocusedPane(idxs: number[], mode: 'add' | 'remove') {
    access.getPaneRef(access.getFocusedPane())?.applyIndices(idxs, mode)
  }

  /**
   * Returns a snapshot of the focused pane's entries + cursor index, for the
   * Selection dialog. The dialog uses this once at open-time; we
   * intentionally don't refresh on focused-pane change mid-dialog.
   * `isSnapshotPane` flags snapshot panes so the dialog renders the banner
   * ("Matching what is shown in the list…"). A snapshot pane is one whose kind
   * has no backend listing (`!caps.hasBackendListing`), read from the capability
   * defaults rather than a `volumeId === 'search-results'` string compare.
   * Only the search-results snapshot is `!hasBackendListing`.
   */
  async function getFocusedPaneEntries(): Promise<{
    entries: FileEntry[]
    cursorIndex: number
    isSnapshotPane: boolean
  }> {
    const pane = access.getPaneRef(access.getFocusedPane())
    if (!pane) return { entries: [], cursorIndex: 0, isSnapshotPane: false }
    const [entries, cursorIndex] = await Promise.all([
      pane.getEntriesSnapshot(),
      Promise.resolve(pane.getEntriesCursorIndex()),
    ])
    return {
      entries,
      cursorIndex,
      isSnapshotPane: !capabilitiesForPane(pane.getVolumeId(), access.getPanePath(access.getFocusedPane()))
        .hasBackendListing,
    }
  }

  /**
   * What ⌃M renames: the focused pane's selection, else the file under the cursor,
   * as F5, F6, F8, and ⇧F6 do. Backend row numbers in row order (`null` when everything
   * is selected, so a huge folder's indices stay home), with the applied sequence they
   * belong to, so the backend refuses them once the rows moved.
   *
   * `null` opens nothing: silently where the pane shows no real listing (servers, search
   * results), and with a toast while its rows settle or when there's no file to take
   * (the cursor on `..`, an empty folder).
   */
  function resolveMultiRenameTarget(): MultiRenameSelection | null {
    const pane = access.getPaneRef(access.getFocusedPane())
    if (
      !pane ||
      !capabilitiesForPane(pane.getVolumeId(), access.getPanePath(access.getFocusedPane())).hasBackendListing
    )
      return null
    const listingId = pane.getListingId()
    if (listingId === '') return null
    if (!pane.isRowStateReady()) {
      announceRowsStillSettling(undefined)
      return null
    }
    const expectedSequence = pane.getLastSequence()
    if (pane.isAllSelected()) return { listingId, selectedIndices: null, expectedSequence }
    // A folder with no `..` row and no files still has cursor 0, which would name a row that isn't there.
    const rows =
      pane.getEffectiveTotalCount() === 0
        ? []
        : toBackendSelectionOrCursor(
            [...pane.getSelectedIndices()].sort((a, b) => a - b),
            pane.getCursorIndex(),
            pane.hasParentEntry(),
          )
    if (rows.length === 0) {
      addToast(tString('multiRename.noFileSelected'), {
        id: 'multi-rename-no-file-selected',
        level: 'error',
        timeoutMs: 5000,
        report: false,
      })
      return null
    }
    return { listingId, selectedIndices: rows, expectedSequence }
  }

  /** Returns true when the cursor landed on the named item by `deadline`, false when it wasn't found. */
  async function moveCursorByName(paneRef: FilePaneAPI, name: string, deadline?: number): Promise<boolean> {
    // A kind's trailing action row ("Add server…") is no listing entry: the pane knows its index.
    const trailingIndex = paneRef.trailingRowIndexNamed(name)
    if (trailingIndex !== null) {
      await paneRef.setCursorIndex(trailingIndex)
      return true
    }
    const results = findResultRows(paneRef, [name])
    if (results) {
      refuseSharedNames(results.shared)
      if (results.missing.length > 0) return false
      await paneRef.setCursorIndex(results.rows[0])
      return true
    }
    return moveCursorByNameInFileListing(paneRef, name, { deadline })
  }

  /**
   * Returns true when the cursor landed on the named item, false when it wasn't found.
   * Throws when the rows never held still, so nobody acts on whatever row the cursor was on.
   *
   * The row number is checked against the rows on screen (`settled-rows.ts`). The pane can also
   * leave the listing while the lookup is in flight (a quick `..`), and the backend drops a
   * listing the pane abandons. An answer about a listing the pane no longer shows is "not
   * found": its index can't place a cursor on the rows on screen, and its refusal isn't a
   * failure. Told apart by listing identity, ❌ never by the refusal's message.
   */
  async function moveCursorByNameInFileListing(
    paneRef: FilePaneAPI,
    name: string,
    { deadline, isWanted }: { deadline?: number; isWanted?: () => boolean } = {},
  ): Promise<boolean> {
    if (!paneRef.getListingId()) return false
    const landing: Promise<void>[] = []
    const write = {
      read: (token: RowStateToken) => findFileIndex(token.listingId, name, token.includeHidden),
      apply: (backendIndex: number | null) => {
        // Backend index doesn't include ".." entry, but frontend does
        if (backendIndex === null) return
        landing.push(paneRef.setCursorIndex(backendIndex + (paneRef.hasParentEntry() ? 1 : 0)))
      },
      isWanted,
    }
    const outcome = await applyOnceRowsHold(paneRef.getRowState(), write, deadline)
    if (outcome === 'keptChanging') {
      throw rowsUnsettled(
        `The pane's rows kept changing, so the cursor didn't move to "${name}". Try again in a moment.`,
      )
    }
    await Promise.all(landing)
    return landing.length > 0
  }

  /** Puts a tab's cursor back on its file, unless the cursor has moved since: then it's the person's. */
  function restoreCursorByName(paneRef: FilePaneAPI, name: string): Promise<boolean> {
    const from = paneRef.getCursorIndex()
    return moveCursorByNameInFileListing(paneRef, name, { isWanted: () => paneRef.getCursorIndex() === from })
  }

  const followViewerStep = createViewerStepFollower(access, moveCursorByNameInFileListing)

  /**
   * Refresh the focused pane: re-read whatever it is showing, then re-render.
   * Behind ⌘R (`pane.refresh`) and the MCP refresh tool (a round-trip — throws on
   * failure so the adapter reports the real outcome).
   *
   * A failed listing has no listing to re-read, so there the refresh is a retry.
   * Everywhere else the re-read is the point: the whole reason a
   * caller refreshes is "I think the cache is stale", and a bare `refreshView()`
   * only re-renders the same stale cache. Hence `force: true`, which also bypasses
   * the backend's watcher short-circuit — see `refresh_listing` in
   * `commands/file_system/listing.rs` for what that costs and why the write-op
   * callers don't do it.
   */
  async function refreshPane(): Promise<void> {
    const paneRef = access.getPaneRef(access.getFocusedPane())
    if (!paneRef) throw new Error('The focused pane is unavailable')
    // A failed listing holds no listing id (`listing-loader.ts::resetLoadingState`), so there's
    // nothing to re-read: ⌘R does what the screen's Try again does. That covers any kind, a
    // share list's sign-in and refusal screens included.
    if (paneRef.getErrorState() === 'listing-failed') {
      await paneRef.navigateToPath(paneRef.getCurrentPath())
      return
    }
    const listingId = paneRef.getListingId()
    if (listingId) {
      const result = await refreshListing(listingId, true)
      if (result.timedOut) {
        // The re-read outlived the backend's wait but is still running (it emits its
        // diff whenever it lands), so tell the user and let the agent's round-trip
        // report the honest "not done yet" instead of a premature OK.
        addToast(tString('fileExplorer.pane.refreshStillRunningToast'), { level: 'info' })
        throw new Error('The re-read is still running past its wait; the pane updates when it lands')
      }
    }
    paneRef.refreshView()
  }

  /** Debug only: inject a typed listing error into the specified pane. */
  function injectError(pane: 'left' | 'right', error: ListingError) {
    access.getPaneRef(pane)?.injectError(error)
  }

  /** Debug only: reset a pane's error state by re-navigating to its current path. */
  function resetError(pane: 'left' | 'right' | 'both') {
    if (pane === 'both' || pane === 'left') {
      void access.getPaneRef('left')?.navigateToPath(access.getPanePath('left'))
    }
    if (pane === 'both' || pane === 'right') {
      void access.getPaneRef('right')?.navigateToPath(access.getPanePath('right'))
    }
  }

  /**
   * Combines `rows` with the pane's selection AS IT IS NOW, in one synchronous write.
   *
   * ❗ The tool's selection takes over from an operation still running from this pane: its snapshot
   * goes, or the next diff would select the operation's files again after the tool said OK, and
   * canceling a ⌘A operation would select everything. Its end leaves the selection alone too, or a
   * `delete` after it would fall back to the cursor's file, which nobody named.
   */
  function selectRows(paneRef: FilePaneAPI, rows: number[], mode: McpSelectMode): void {
    paneRef.releaseSelectionFromOperation()
    if (mode === 'replace') {
      paneRef.setSelectedIndices(rows)
      return
    }
    const selection = new Set<number>(paneRef.getSelectedIndices())
    for (const row of rows) {
      if (mode === 'add') selection.add(row)
      else selection.delete(row)
    }
    paneRef.setSelectedIndices([...selection])
  }

  function selectionUnsettled(pane: 'left' | 'right') {
    return rowsUnsettled(
      `The ${pane} pane's rows kept changing, so the selection didn't change. Try again in a moment.`,
    )
  }

  /** Select-all for a tool: again when a re-sort started under it, which lands with the selection from before. */
  async function selectEverything(paneRef: FilePaneAPI, pane: 'left' | 'right', deadline: number): Promise<void> {
    const rowState = paneRef.getRowState()
    for (;;) {
      const { listingId } = rowState.capture()
      const generation = rowState.getGeneration()
      if (!(await paneRef.selectAll(deadline))) throw selectionUnsettled(pane)
      if (rowState.getGeneration() === generation) return
      if (rowState.capture().listingId !== listingId) throw selectionUnsettled(pane)
      if (!(await viewChangeLanded(rowState, deadline))) throw selectionUnsettled(pane)
    }
  }

  /** The range's rows that hold a file: `..` would aim the next tool at the folder above, and a count can pass the end. */
  function fileRowsInRange(paneRef: FilePaneAPI, start: number, count: number): number[] {
    const first = Math.max(start, paneRef.hasParentEntry() ? 1 : 0)
    const end = Math.min(start + count, paneRef.getEffectiveTotalCount())
    return Array.from({ length: Math.max(0, end - first) }, (_, offset) => first + offset)
  }

  /**
   * Handle unified select command from MCP.
   * @param pane - Which pane to select in
   * @param rows - Everything, nothing, or a range, which names its rows by the revision they were read at
   * @param mode - 'replace', 'add', or 'subtract'
   * @param focusPane - Moves the pane focus along. A refused row number leaves it where it is.
   */
  async function handleMcpSelect(
    pane: 'left' | 'right',
    rows: McpSelectRows,
    mode: McpSelectMode,
    focusPane: () => void = () => {},
  ): Promise<void> {
    const paneRef = access.getPaneRef(pane)
    if (!paneRef) throw new Error(`The ${pane} pane is unavailable`)
    if (typeof rows === 'string') focusPane()
    const deadline = await settleForTool(paneRef, pane)

    if (rows === 'none') {
      selectRows(paneRef, [], 'replace')
    } else if (rows === 'all') {
      // Select all, awaited so the sync below carries it
      await selectEverything(paneRef, pane, deadline)
      // As `selectRows` does, once there's a new selection to keep.
      paneRef.releaseSelectionFromOperation()
    } else {
      // ❗ In the same turn as the write below: the rows can change across any `await`.
      if (paneRef.getRowState().getRevision() !== rows.rowRevision) throw await rowsChanged(paneRef, pane)
      const { start, count } = rows
      const files = fileRowsInRange(paneRef, start, count)
      if (files.length === 0) {
        throw new Error(`No files at rows ${String(start)}–${String(start + count - 1)} in the ${pane} pane`)
      }
      focusPane()
      selectRows(paneRef, files, mode)
    }
    // Push the new selection to the backend's PaneStateStore BEFORE the round-trip
    // replies ok, so a follow-up tool call (select → copy) reads fresh state.
    await flushPaneForTool(paneRef, pane)
  }

  /**
   * Select specific files by name (MCP `select` tool's `names` mode), so agents
   * don't have to map names → indexes themselves. Throws when the pane is
   * unavailable, any name isn't in the listing, or the rows never held still, with
   * the selection untouched; the MCP adapter forwards the message as the round-trip error.
   *
   * @param mode - 'replace', 'add', or 'subtract'
   */
  async function handleMcpSelectNames(pane: 'left' | 'right', names: string[], mode: McpSelectMode): Promise<void> {
    const paneRef = access.getPaneRef(pane)
    if (!paneRef) throw new Error(`The ${pane} pane is unavailable`)

    const deadline = await settleForTool(paneRef, pane)
    const results = findResultRows(paneRef, names)
    if (results) selectResults(paneRef, results, pane, mode)
    else await selectNamesInListing(paneRef, names, { pane, mode, deadline })
    // Push the new selection to the backend's PaneStateStore BEFORE the round-trip
    // replies ok. Without this, select → copy reads stale (empty) selection in the
    // backend pre-check and the copy is wrongly rejected.
    await flushPaneForTool(paneRef, pane)
  }

  function refuseMissing(pane: 'left' | 'right', missing: string[]): void {
    if (missing.length > 0) throw new Error(`Not found in the ${pane} pane: ${missing.join(', ')}`)
  }

  function selectResults(paneRef: FilePaneAPI, results: ResultRows, pane: 'left' | 'right', mode: McpSelectMode): void {
    refuseMissing(pane, results.missing)
    refuseSharedNames(results.shared)
    selectRows(paneRef, results.rows, mode)
  }

  async function selectNamesInListing(
    paneRef: FilePaneAPI,
    names: string[],
    { pane, mode, deadline }: { pane: 'left' | 'right'; mode: McpSelectMode; deadline: number },
  ): Promise<void> {
    if (!paneRef.getListingId()) throw new Error(`The ${pane} pane has no file listing`)

    // ❗ A row number is only good for the rows it was read from: an unchecked one selected the
    // neighbor in a changing folder (#2260).
    let missing: string[] = []
    const write = {
      read: (token: RowStateToken) => findFileIndices(token.listingId, names, token.includeHidden),
      apply: (found: Partial<Record<string, number>>) => {
        missing = names.filter((name) => !Object.hasOwn(found, name))
        if (missing.length > 0) return
        // Backend indices don't include the ".." row; frontend indices do
        const offset = paneRef.hasParentEntry() ? 1 : 0
        selectRows(
          paneRef,
          names.flatMap((name) => (found[name] === undefined ? [] : [found[name] + offset])),
          mode,
        )
      },
    }
    const outcome = await applyOnceRowsHold(paneRef.getRowState(), write, deadline)
    if (outcome === 'keptChanging') throw selectionUnsettled(pane)
    if (outcome === 'otherListing') {
      throw new Error(`The ${pane} pane moved to another listing meanwhile, so nothing was selected.`)
    }
    refuseMissing(pane, missing)
  }

  /** The files each of `names` fits among a pane's search results, for the tools that act on paths. `null` on any other pane. */
  function findResultPaths(pane: 'left' | 'right', names: string[]): NamedResult[] | null {
    const paneRef = access.getPaneRef(pane)
    return paneRef ? findPathsAmongResults(paneRef, names) : null
  }

  /** What the focused pane's person typed, for quick find. Empty string when there's no pane or nothing typed. */
  function takeTypedPattern(): string {
    return access.getPaneRef(access.getFocusedPane())?.takeTypedPattern() ?? ''
  }

  return {
    confirmDialog,
    takeTypedPattern,
    toggleVolumeChooser,
    openVolumeChooser,
    toggleFavoritesMenu,
    cycleQuickFilter,
    closeHeaderMenus,
    getFileAndPathUnderCursor,
    getPathToCopyUnderCursor,
    readSelectedPathsForCopy,
    readSelectionAttachments,
    getCursorRowForTerminal,
    toggleTagOnFocusedSelection,
    sendKeyToFocusedPane,
    openItemUnderCursor,
    describeItemUnderCursor,
    openItemUnderCursorForTool,
    openContextMenuAtCursor,
    browseInsideItemUnderCursor,
    openItemUnderCursorInDefaultApp,
    viewItemUnderCursorInApp,
    openFolderUnderCursorInNewTab,
    getFocusedPane,
    routePanelKey,
    handleSelectionAction,
    applyIndicesToFocusedPane,
    getFocusedPaneEntries,
    resolveMultiRenameTarget,
    moveCursorByName,
    moveCursorByNameInFileListing,
    restoreCursorByName,
    followViewerStep,
    refreshPane,
    injectError,
    resetError,
    handleMcpSelect,
    handleMcpSelectNames,
    findResultPaths,
  }
}
