import type { ViewerSelection } from './opening/viewer-selection'
import type { OperationHold } from './file-operations/operation-hold.svelte'
import type { FileEntry, NetworkHost } from '../types'
import type { DragAutoScrollFrameResult, DragAutoScrollPointer } from '../drag/drag-auto-scroll'
import type { Initiator, ListingIndexSizesChanged, Location } from '#lib/tauri-commands/index.js'
import type { FavoritesMenuOpenTrigger } from '../navigation/favorites-analytics'
import type { HistoryCursor } from '../navigation/navigation-history'
import type { PaneRowState } from './listing/pane-row-state'
import type { TagFilterOpening } from './dialogs/tag-filter-slot.svelte'
import type { SortHold } from './sorting/sort-hold.svelte'
import type { ShareToMount } from './servers/share-list-arrival.svelte'
import type { CursorReadOptions } from './listing/pressed-rows'
import type { CreatePress } from './dialogs/dialog-props'
import type { CursorItemDescription, ToolOpenAnswer, ToolOpenGate } from './opening/entry-activation'
import type { ResortResult, SortColumn } from '../types'
import type { AttributeChangeRequest, ListingError, PaneSelection } from '#lib/ipc/bindings.js'
import type { ToggleableColumn } from '../views/full-list-column-model'

/** Options for `startRename`. */
export interface StartRenameOptions {
  /** The pane whose cursor item to rename, defaulting to the focused one. */
  pane?: 'left' | 'right'
  /** Who asked, for the operation log. Absent, it's a person's F2. */
  initiator?: Initiator
  /** It opened by itself, so the editor must arm before a keystroke can touch it. */
  guard?: boolean
  /** The MCP round trip that asked: answered when the editor is on its way, or with why it isn't. */
  mcpRequestId?: string
  /**
   * Suppresses the extension-change confirmation for THIS auto-started rename
   * only (used by paste-clipboard-as-file, where renaming a fresh `pasted.txt`
   * to `notes.md` must not pop the dialog). User-initiated renames (F2) omit it
   * and keep the warning.
   */
  suppressExtensionWarning?: boolean
  /**
   * Seeds the editor with this value instead of the entry's current name. The
   * MCP `initiate_rename` tool passes the proposed `newName` so the user reviews it before
   * pressing Enter (the human-review affordance). Omitted for user-initiated
   * renames (F2), which seed the current name.
   */
  initialName?: string
  /**
   * The exact name the rename MUST activate on. For an auto-started rename
   * (paste-clipboard-as-file), the optimistic cursor move can resolve before the
   * FE row array applies the new file's synthetic diff, so the entry under the
   * cursor may still be a DIFFERENT file — activating on it would let the user's
   * next keystroke rename the wrong file. When set, `startRename` refuses to
   * activate unless the entry under the cursor is exactly this name, retries
   * briefly while the diff lands, then gives up silently (file kept, no rename).
   * Omit it for user-initiated renames (F2), which activate on the cursor entry.
   */
  expectedName?: string
  /**
   * Renames THIS item to `initialName` straight away, as if Enter were pressed:
   * the Move dialog's single-item move inside its own folder
   * (`dialog-state.svelte.ts::renameInSourcePane`). Path-bound, never the cursor's
   * entry. The caller checks the pane shows the item's folder first. A conflict or
   * an extension change still asks, through the same dialogs F2 uses.
   */
  commitTarget?: { path: string; isDirectory: boolean }
}

/**
 * A deliberate volume (re)select: the target volume, its mount path, and the
 * path to land on (which may differ from the volume root for a favorite).
 * Shared by every `onVolumeChange` carrier from `VolumeBreadcrumb` down
 * through the pane's connection views to the breadcrumb-bar handlers.
 */
export interface VolumeChangePayload {
  volumeId: string
  volumePath: string
  targetPath: string
  /**
   * `targetPath` is where the pane goes, even when it's the volume's root (a favorite at
   * `/Volumes/T7`). Without it, a root target reads as a plain switch and the pane lands on
   * the other pane's or the remembered folder instead.
   */
  exact?: boolean
  /** The pane's folder went, and its volume's root with it: nobody chose this change. */
  fellOffVolume?: boolean
}

/**
 * A directory to load, with the entry name (if any) that should land under the
 * cursor once the listing settles. Shared by the loader's `loadDirectory` /
 * `navigateToPath` and `EntryActivationDeps.loadDirectory`: both took
 * `(path, selectName?)`, two same-typed strings a caller could drop or swap.
 */
export interface LoadDirectoryArgs {
  path: string
  selectName?: string
  /**
   * The row to land on by its entry's PATH, where the rows' names aren't what the pane left by
   * (the Servers list's friendly names over `smb://<key>`). Read when `selectName` is absent.
   */
  selectPath?: string
}

/** A directory load: the volume and path it lists, and the entry it puts under the cursor on landing. */
export interface ListingLoad extends LoadDirectoryArgs {
  volumeId: string
  /** A Back / Forward landing's remembered cursor, restored when `selectName` is absent. */
  historyCursor?: HistoryCursor
}

/** Where a history walk lands, and the cursor its entry remembers (none on a first visit's entry). */
export interface HistoryCursorTarget {
  path: string
  cursor: HistoryCursor | undefined
}

/**
 * What a cancel stopped, and what the pane last showed, bubbled from the loader up
 * through `FilePane`'s `onCancelLoading` prop. `lastShown` is the pane's last landed
 * listing (the error screen included), `null` before its first landing.
 */
export interface CancelLoadingPayload {
  cancelled: ListingLoad
  lastShown: Location | null
}

/**
 * A pane-to-pane copy: the path comes from `source` and lands in `target`.
 * Shared by `PaneMirror.copyPathBetweenPanes` and its `ExplorerAPI` re-declaration:
 * both took `(source, target)`, two same-typed `'left' | 'right'` values a caller
 * could swap.
 */
export interface CopyPathBetweenPanesArgs {
  source: 'left' | 'right'
  target: 'left' | 'right'
  /**
   * When the source pane is focused, let the cursor refine the destination (a
   * folder under the cursor opens instead of the pane's own folder). Default
   * `true`, the ⌘→ / ⌘← behavior; `pane.clone` passes `false` to copy the pane's
   * location exactly.
   */
  followCursor?: boolean
}

/**
 * Shared args for the copy / move / compress / extract dialog openers. Used by
 * `ExplorerAPI.openCopyDialog` / `.openMoveDialog` / `.openCompressDialog` / `.openExtractDialog`.
 * `pane` is the source, defaulting to the focused one. `onConflict` is an MCP
 * policy name the dialog opens on as a preset (`remembered-conflict-policy.ts`).
 * `mcpRequestId` is the round trip that asked: the opener answers it when the
 * dialog is up, or says why nothing opened.
 */
export interface OpenTransferDialogArgs {
  pane?: 'left' | 'right'
  onConflict?: string
  mcpRequestId?: string
  initiator: Initiator
  /** It opened by itself, so it must arm before a keystroke can touch it (`ModalDialog`). */
  guard?: boolean
}

/**
 * Args for `ExplorerAPI.openDeleteDialog`. `pane` and `mcpRequestId` as in
 * `OpenTransferDialogArgs`.
 */
export interface OpenDeleteDialogArgs {
  pane?: 'left' | 'right'
  permanent: boolean
  mcpRequestId?: string
  initiator: Initiator
  /** As in `OpenTransferDialogArgs`. */
  guard?: boolean
  /**
   * Act on the cursor row alone, whatever is selected, and only while it's this path: a press about one item (the
   * "Tell me about this" card's Move to Trash). A cursor that moved off it opens nothing.
   */
  cursorPath?: string
}

/** Args for `ExplorerAPI.openChangeAttributesDialog`. `pane`, `mcpRequestId`, and `guard` as in `OpenTransferDialogArgs`. */
export interface OpenChangeAttributesDialogArgs {
  pane?: 'left' | 'right'
  /** The change the dialog starts from, set as if clicked (the `initiate_change_attributes` tool). */
  prefill?: AttributeChangeRequest
  mcpRequestId?: string
  initiator: Initiator
  guard?: boolean
  /** As in `OpenDeleteDialogArgs`: the "Tell me about this" card's Permissions line. */
  cursorPath?: string
}

/** Args for `ExplorerAPI.openNewFolderDialog` and `.openNewFileDialog`. */
export interface OpenNamingDialogArgs {
  pane?: 'left' | 'right'
  mcpRequestId?: string
  initiator: Initiator
  /** As in `OpenTransferDialogArgs`. */
  guard?: boolean
}

/** Args for `ExplorerAPI.createFolderDirect` and `.createFileDirect` (the MCP create tools given a name). */
export interface CreateDirectArgs {
  name: string
  /** Defaults to the focused pane. */
  pane: 'left' | 'right' | undefined
  initiator: Initiator
  /** The folder the backend's write-target gate checked; the pane refuses with `paneMoved` if it isn't there any more. */
  checkedFolder?: string
}

/** State snapshot for swapping panes without backend calls. */
export interface SwapState {
  currentPath: string
  listingId: string
  totalCount: number
  /** The hidden items the pane's empty state names: it travels with the rows. */
  hiddenCount: number
  /** The files the listing's archive holds and can't show: it travels with the rows. */
  unlistedCount: number
  /** The column the listing's rows are ordered by: it travels with them. */
  effectiveSortBy: SortColumn | null
  cursorIndex: number
  selectedIndices: number[]
  lastSequence: number
}

/** Typed interface for FilePane's exported methods. */
export interface FilePaneAPI {
  toggleVolumeChooser(): void
  openVolumeChooser(): void
  toggleFavoritesMenu(): void
  /** Whether the volume switcher OR the favorites menu is up over this pane's header. */
  isHeaderMenuOpen(): boolean
  closeHeaderMenu(): void

  getListingId(): string
  /** "Automatic column widths" for the tab's Full view: `true` back to auto, `false` manual from what's on screen. */
  setAutoColumnWidths(auto: boolean): void
  /** Shows or hides a Full-view column in the active tab (`views/full-list-column-model.ts`). */
  setColumnVisible(column: ToggleableColumn, on: boolean): void
  isLoading(): boolean
  /** Whether a picked server is connecting, its opening folder (and so its listing) still to come. */
  isOpeningPlace(): boolean
  /**
   * The re-sort hold ("Reading tags…"): a re-sort the backend keeps waiting until every
   * row's tags are read. Escape cancels it; `isLoading` doesn't cover it (the listing is settled).
   */
  getSortHold(): SortHold
  /** The quick filter waits the same way, for the tags a typed `tag:red` asks about; Escape clears it. */
  isFilterHeld(): boolean
  /** Whether the folder stopped answering mid-read (`listing-stalled`); the load stays in flight. */
  isStalled(): boolean
  /**
   * Resolves when the current load (if any) settles. Used by callers that need
   * a stable `listingId` for a backend call (for example, the MCP `move_cursor`
   * tool) to avoid the race where the FE has set a fresh `listingId` but
   * `list_directory_start_streaming` hasn't yet inserted the listing into the
   * backend's listing cache. Resolves immediately when no load is pending.
   */
  whenLoadSettles(): Promise<void>
  getFilenameUnderCursor(): string | undefined
  /** Reactive: reads the entry-under-cursor `$state`, so `$effect`s tracking this stay subscribed. */
  getPathUnderCursor(): string | undefined
  /** Full FileEntry under the cursor (incl. `..` synthetic entry), or null. */
  getCursorEntry(): FileEntry | null
  /**
   * Re-reads the cursor entry and returns it, checked against the revision the pane
   * applied. `getCursorEntry` is one IPC behind a cursor move and unchecked, which is
   * fine to DISPLAY and not fine to ACT on. `null` also when the rows never settled.
   */
  refreshCursorEntry(options?: CursorReadOptions): Promise<FileEntry | null>
  setCursorIndex(index: number): Promise<void>
  getCursorIndex(): number
  /** The entry rows (incl. the `..` row; snapshot count for snapshot panes), never a trailing action row. */
  getEffectiveTotalCount(): number
  /** Every row the cursor reaches: the entry rows plus a kind's trailing action row (`trailing-row-pane.ts`). */
  getCursorRowCount(): number
  /** The trailing action row's index when `name` names it (MCP `move_cursor`), else `null`. */
  trailingRowIndexNamed(name: string): number | null
  /**
   * Awaitable, immediate MCP state push (skips the debounce). `false`: the rows never held still, so
   * the mirror's row numbers may name other files. A tool goes through `mcp/pane-flush.ts`.
   */
  syncStateToMcpNow(): Promise<boolean>
  /**
   * Queues a "land the cursor on this filename once the next directory-diff
   * applies" intent. Used by mkdir/mkfile/rename to defeat the structural
   * cursor-shift the diff handler would otherwise apply when an entry is
   * inserted at or above the cursor's index.
   */
  setPendingCursorName(name: string | null): void
  /**
   * A Back / Forward landing: put the cursor where it last sat in the destination
   * history entry once that entry's rows are on screen (`pane/navigate/history-cursor-sync.svelte.ts`).
   */
  restoreHistoryCursor(target: HistoryCursorTarget): void
  hasParentEntry(): boolean
  /**
   * The last `directory-diff` sequence applied: which state of the listing the rows
   * show. Row numbers the backend read at another sequence don't fit them.
   */
  getLastSequence(): number
  getViewGeneration(): number
  isRowStateReady(): boolean
  /** Resolves `true` once the rows are settled, `false` after `timeoutMs` (`PaneRowState.whenReady`). */
  whenRowStateReady(timeoutMs: number): Promise<boolean>
  getRowState(): PaneRowState
  /** Installs count, cursor, and selection synchronously; row-state owns the revision. */
  applyRowResult(result: ResortResult): () => void
  getCurrentPath(): string
  getVolumeId(): string
  isMtp(): boolean
  /**
   * The column the shown rows are ordered by: the requested sort, or Modified for a date
   * the location doesn't record. A snapshot pane answers its snapshot's (`null` while
   * ranked); `null` before any listing landed. The requested sort stays the tab's.
   */
  getEffectiveSortBy(): SortColumn | null
  getSwapState(): SwapState
  adoptListing(state: SwapState): void

  /**
   * Opens `host`'s share list in this pane, mounting `arrival.mount` once it lands when
   * named (`share-list-arrival.svelte.ts`).
   */
  openShareList(host: NetworkHost, arrival?: ShareToMount): void
  /** On the Servers list: lands the cursor on the row whose id is `rowId`, now or once a re-list brings it. */
  selectServerRowWhenListed(rowId: string): void

  getSelectedIndices(): number[]
  /** The selected files F3 steps through, with the cursor on one of several (`opening/viewer-selection.ts`). */
  readViewerSelection(): Promise<ViewerSelection>
  /** The selection in the mirror's shape (frontend rows): a range and its exceptions after ⌘A, never every row. */
  getMirrorSelection(): PaneSelection
  isAllSelected(): boolean
  setSelectedIndices(indices: number[]): void
  clearSelection(): void
  /**
   * Select every row but `..` and the rows an overlay adds beside real files (`overlay-rows.ts`).
   * Answers `false`, with nothing selected, when those rows never held still.
   */
  selectAll(deadline?: number): Promise<boolean>
  /** Flip every selectable row; `..` and overlay rows stay unselected. `false` as for `selectAll`. */
  invertSelection(): Promise<boolean>
  /**
   * ADD every row of the same kind as the one under the cursor (every folder, or
   * every file sharing its extension) to the selection, without clearing it and
   * without moving the cursor. No-op on the `..` row. Async: it re-reads the
   * cursor row and the pane's whole-listing snapshot.
   */
  selectSameKind(): Promise<void>
  /** The cursor row's element, else the list surface, else the pane: what the tag editor hangs off. */
  getCursorRowElement(): HTMLElement | null
  /**
   * Open the native context menu on the CURSOR row (`⌃⏎`), anchored just under it
   * rather than at the pointer. Acts on the whole selection when the cursor sits
   * inside it, on that one row otherwise — the same rule a right-click follows,
   * through the same code. No-op on a pane with no file list.
   * Async: it re-reads the cursor row first.
   */
  openContextMenuAtCursor(): Promise<void>
  /** Browse inside the cursor's entry (⌘↓), else open it like Enter. No-op with nothing under the cursor. */
  browseInsideCursorItem(): Promise<void>
  /** Open the cursor's entry in its default app (⇧⏎). No-op with nothing under the cursor. */
  openCursorItemInDefaultApp(): Promise<void>
  /** View the cursor's entry in the app a Cmdr rule names for it (⌥F3), else open it like ⇧⏎. No-op with nothing under the cursor. */
  viewCursorItemInApp(): Promise<void>
  /** Open the "Open with" menu (⌃O) for the selection, else the cursor's entry, or close it. */
  toggleOpenWithMenu(): Promise<void>
  /** Open the cursor's folder in a new tab of this pane and switch to it. No-op on anything but a folder. */
  openCursorFolderInNewTab(): Promise<void>
  /** Where the cursor folder's new tab would land (`..` is the parent), or `null` for a row with none. */
  getCursorFolderTabLocation(): Promise<Location | null>
  toggleSelectionAtCursor(): void
  toggleSelectionAndMoveDownAtCursor(): void
  selectRange(startIndex: number, endIndex: number): void
  /** Bulk-add or bulk-remove indices (used by the Selection dialog at commit time). */
  applyIndices(idxs: number[], mode: 'add' | 'remove'): void
  /**
   * Snapshot of the pane's entries for the Selection dialog. Indices in the
   * returned array match the pane's selection-state indices (`..` row included
   * at index 0 when `hasParent`).
   */
  getEntriesSnapshot(): Promise<import('../types').FileEntry[]>
  /** Cursor index inside the entries-snapshot returned by `getEntriesSnapshot()`. */
  getEntriesCursorIndex(): number
  snapshotSelectionForOperation(): Promise<void>
  /** The operation ended; answers what it held of the selection. */
  clearOperationSnapshot(): OperationHold
  /** A tool selects here: a running operation no longer restores or clears this selection. */
  releaseSelectionFromOperation(): void

  isRenaming(): boolean
  /** The MCP `dialog_confirm`: commits the open editor, under `name` when given. */
  commitRenameFromTool(name?: string): Promise<CreatePress>
  startRename(options?: StartRenameOptions): void
  cancelRename(): void

  refreshView(): void
  refreshVolumeSpace(): Promise<void>
  refreshIndexSizes(): void
  /** Applies a pushed `listing-index-sizes-changed` for this pane's listing. */
  applyIndexSizes(change: ListingIndexSizesChanged): void

  navigateToParent(): Promise<boolean>
  /**
   * Resolves when the listing lands. Rejects on a listing error, with
   * `NavigationCancelled` when its load is cancelled, or with `NavigationSuperseded`
   * when a newer navigation takes over; only those last two are safe to drop unawaited.
   */
  navigateToPath(path: string, selectName?: string): Promise<void>
  handleCancelLoading(): void

  handleKeyDown(e: KeyboardEvent): void
  handleKeyUp(e: KeyboardEvent): void
  /**
   * Focuses whichever file list the pane shows (Brief, Full, or search results), without
   * scrolling. False when it shows none (loading error, a connect view): the
   * explorer container is the keyboard home then.
   */
  focusList(): boolean
  /** Focuses the location bar's first control, the keyboard way into the pane's chrome (`pane-chrome.ts`). */
  focusControls(): boolean
  /**
   * Says `message` to a screen reader through the pane's one polite live region, after
   * whatever it's saying now. Every pane announcement goes through here, never a second region.
   */
  announce(message: string): void

  /** Opens the entry under the cursor; awaits directory load or OS handoff. */
  openCursorItem(): Promise<void>
  /** What opening the entry under the cursor would do, `null` with nothing to say about. */
  describeCursorItem(): CursorItemDescription | null
  /** `openCursorItem` for a tool, checked against what a person agreed to. */
  openCursorItemForTool(gate: ToolOpenGate): Promise<ToolOpenAnswer>

  /** Type-to-jump: route one printable keystroke into the pane's buffer. */
  handleJumpKeystroke(char: string): void
  /** Type-to-jump: true while the buffer has content (before the reset timeout empties it). */
  isJumpActive(): boolean
  /** Type-to-jump: drop the buffer's last character and re-jump; emptying it ends the jump. */
  backspaceJump(): void
  /** Type-to-jump: clear the buffer + hide the indicator immediately. */
  clearJumpState(): void
  /** Typing intercept: whether the Backspace being held edited a pattern (`routeTypingKey`, #1642). */
  isBackspaceHoldClaimed(): boolean
  setBackspaceHoldClaimed(claimed: boolean): void

  /** Quick filter: `pane.quickFilter` (⌃S), which opens the badge or switches it between Filter and Jump. */
  cycleQuickFilter(): void
  /** Quick filter: true when typing in this pane edits a pattern (the setting, or an open ⌃S badge). */
  isQuickFilterMode(): boolean
  /** Quick filter: true while a pattern narrows the list or a ⌃S badge is open. */
  isQuickFilterActive(): boolean
  /** Quick filter: append one printable character to the pattern. */
  appendQuickFilter(char: string): void
  /** Quick filter: drop the pattern's last character. */
  backspaceQuickFilter(): void
  /** Quick filter: clear the pattern and show every row again. */
  clearQuickFilter(): void
  /** Quick filter: whether the person is still typing into it (`quick-filter-typing.ts`). */
  isFilterTypingLive(): boolean
  /** A quote is open after `tag:`, so Space types into the filter. */
  isFilterQuoteOpen(): boolean
  /** Quick filter: the cursor moved, so the next bound key runs its command. */
  endFilterTyping(): void
  /** Quick filter: a key that could have typed `char` ran its command (the once-ever hint). */
  noteFilterKeyRanCommand(char: string): void
  /** "Filter by tag…" on this pane's folder, or `null` where its rows can't hold Finder tags. */
  getTagFilterOpening(): TagFilterOpening | null
  /** Ends a running jump, ⌃S's too; a filter stays. */
  endJump(): void
  /** What the person typed (the filter's name, or the jump buffer, taken whole) for quick find. */
  takeTypedPattern(): string

  /** Debug only: inject a typed listing error into this pane's error state. */
  injectError(error: ListingError): void
  /** Reactive: the full-pane error the pane renders, or `null` when it shows none. */
  getErrorState(): PaneErrorState | null
  /** Native drag auto-scroll: scrolls one animation frame when the pointer is in this pane's edge band. */
  autoScrollDuringDrag(position: DragAutoScrollPointer, elapsedMs: number): DragAutoScrollFrameResult
}

/**
 * A full-pane error, by which retry fits it. `listing-failed`: the listing failed (`ErrorPane`,
 * a share list's sign-in and refusal screens included), and re-navigating to the same path is
 * its Try again. `unreachable`: the volume didn't resolve (`VolumeUnreachableBanner`), retried
 * through the edge flow.
 */
export type PaneErrorState = 'listing-failed' | 'unreachable'

/** Typed interface for `ErrorPane`'s exported methods used by FilePane. */
export interface ErrorPaneAPI {
  /** Focuses Sign in, where a cancelled share-list sign-in leaves the pane; false when the screen offers none. */
  focusSignIn: () => Promise<boolean>
  /** Scrolls the screen on a bare arrow, Page, Home, or End key; answers whether it took the key. */
  handleKeyDown: (event: KeyboardEvent) => boolean
}

/** Typed interface for `RemoteConnectView`'s exported methods used by FilePane. */
export interface RemoteConnectViewAPI {
  /** Focuses the sign-in state's Sign in, where a cancelled mount sign-in leaves the pane; false when it shows none. */
  focusSignIn: () => Promise<boolean>
}

/** Typed interface for BriefList/FullList exported methods used by FilePane. */
export interface ListViewAPI {
  /** Focuses the listbox without scrolling; false when it isn't mounted. */
  focusList(): boolean
  scrollToIndex(index: number): void
  refreshIndexSizes(): void
  /** Applies a pushed `listing-index-sizes-changed` to the cached rows (no IPC). */
  applyIndexSizes(change: ListingIndexSizesChanged): void
  getEntryAt(globalIndex: number): FileEntry | undefined
  /** The UI index of a loaded row, or `undefined` when it isn't in the window. */
  indexOfEntry(path: string): number | undefined
  /** BriefList only */
  handleKeyNavigation?(key: string, event?: KeyboardEvent): { newIndex: number; overflow: boolean } | undefined
  /** BriefList only: refetch per-column text widths after a listing change. */
  refetchColumnWidths?(): void
  /** FullList only */
  getVisibleItemsCount?(): number
  /** FullList only: "Automatic column widths" (`views/full-list-column-widths.ts`). */
  setAutoColumnWidths?(auto: boolean): void
  /** FullList only: shows or hides a toggleable column (`views/full-list-column-model.ts`). */
  setColumnVisible?(column: ToggleableColumn, on: boolean): void
  /** Native drag auto-scroll: scrolls one animation frame when the pointer is in this list's edge band. */
  autoScrollDuringDrag?(position: DragAutoScrollPointer, elapsedMs: number): DragAutoScrollFrameResult
}

/**
 * Typed interface for VolumeBreadcrumb's exported methods.
 * @public consumed via `import type` from FilePane.svelte; knip's Svelte parser misses type-only imports
 */
/**
 * The chip's commands, over BOTH menus it hosts (the volume switcher and the favorites
 * menu). ❗ No key handler: each menu is a house `Menu` and catches keys itself, on a
 * document capture listener that lives only while it's open.
 */
export interface VolumeBreadcrumbAPI {
  toggleVolumeChooser(): void
  openVolumeChooser(): void
  toggleFavoritesMenu(): void
  /** Whether ANY header menu is up, which is what suppresses the panes' keys behind it. */
  isHeaderMenuOpen(): boolean
  closeHeaderMenu(): void
  /** One of the bar's own menus opened or closed, so it joins the one-at-a-time rule. */
  noteBarMenu(change: BarMenuChange): void
}

/** The location bar's menus that don't hang off the chip: a server list's account and row menu, and the drive's status. */
export type BarMenu = 'account' | 'status'

/** What a bar menu reports as it opens or closes. */
export interface BarMenuChange {
  menu: BarMenu
  open: boolean
  close: () => void
}

/**
 * The volume switcher's own four commands, as the chip drives them.
 * @public consumed via `import type` from VolumeBreadcrumb.svelte; knip's Svelte parser misses type-only imports
 */
export interface VolumeChooserMenuAPI {
  toggle(): void
  open(): void
  close(): void
  getIsOpen(): boolean
}

/**
 * The favorites menu's, which differ in one way: opening it records WHAT brought it up,
 * so the analytics can say whether the switcher's row is how people find it.
 * @public consumed via `import type` from VolumeBreadcrumb.svelte; knip's Svelte parser misses type-only imports
 */
export interface FavoritesMenuAPI {
  toggle(trigger: FavoritesMenuOpenTrigger): void
  open(trigger: FavoritesMenuOpenTrigger): void
  close(): void
  getIsOpen(): boolean
}

/** Typed interface for SearchResultsView's exported methods. */
/**
 * Which view a pane renders, as a function of its capability KIND. `FilePane`'s
 * alt-view `{#if}` chain branches on it, and `pane-footer.ts` decides the status
 * footer from it.
 */
export type PaneViewKind = 'search-results' | 'normal'

export interface SearchResultsViewAPI {
  /** Focuses the results list without scrolling; false when it isn't mounted. */
  focusList(): boolean
  setCursorIndex(index: number): void
  findItemIndex(name: string): number
  openCursorItem(): void
  getCursorEntry(): FileEntry | undefined
  getEntries(): FileEntry[]
  isMissing(): boolean
}

/**
 * What hosts a `network` kind's row menu beside the path: `ShareListAccountChip.svelte` (a
 * share row on a share list) or `ServersListRowMenu.svelte` (a server on the Servers list).
 */
export interface RowMenuHostAPI {
  /** Opens the row's menu at `anchor` (⌃⏎'s), or where the last right-click landed. */
  openRowMenu(entry: FileEntry, anchor: { x: number; y: number } | null | undefined): void | Promise<void>
}

/**
 * Exported API of `chrome/LocationBar.svelte`, the pane's location bar: the volume chip's menus,
 * the row menu beside the path (on a share list or the Servers list), and its focus entry.
 */
export interface LocationBarAPI extends Omit<VolumeBreadcrumbAPI, 'noteBarMenu'> {
  /** Opens a share list's or the Servers list's row menu; a no-op on any other kind. */
  openRowMenu(entry: FileEntry, anchor: { x: number; y: number } | null | undefined): void
  /** Focuses the bar's first control (the volume button); false before it mounts. */
  focusControls(): boolean
}
