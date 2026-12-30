import type { ViewerSelection } from '../opening/viewer-selection'
import { vi } from 'vitest'
import type { PaneAccess } from '../pane-access'
import type { FilePaneAPI } from '../types'
import type { RowsUnsettledBy } from '../listing/pane-row-state'
import type { SearchSnapshot } from '#lib/search/snapshot-store.svelte.js'
import type { FileEntry, VolumeInfo } from '../../types'
import type { ToastContent, ToastOptions } from '#lib/ui/toast/toast-store.svelte.js'
import type { HomeFolderAction, TrashRoutingAnswer } from '#lib/ipc/bindings.js'
import type { DeleteSelection, getDeleteSelection, getSelectionEntries } from '#lib/tauri-commands/index.js'

/**
 * Shared stubs and fixtures for the `file-operation-commands` specs
 * (`file-operation-commands.test.ts` and `file-operation-commands.search-results.test.ts`).
 *
 * This module deliberately imports NOTHING but types and `vitest`. Each spec
 * registers its own `vi.mock` factories and reaches the spies below through a
 * lazy `await import(...)` inside the factory; if this module imported
 * `./file-operation-commands`, that factory would run while this one is still
 * evaluating and read `spies` from its temporal dead zone.
 */
export const spies = {
  getFileAt: vi.fn<() => Promise<FileEntry | null>>(),
  getDeleteSelection: vi.fn<typeof getDeleteSelection>(),
  getSelectionEntries: vi.fn<typeof getSelectionEntries>(),
  trashRoutingForPaths: vi.fn<(sources: string[]) => Promise<TrashRoutingAnswer>>(),
  checkHomeFolderGuard: vi.fn<(sources: string[], volumeId: string, action: HomeFolderAction) => Promise<unknown>>(),
  addToast: vi.fn<(content: ToastContent, options?: ToastOptions) => string>(),
  getSnapshot: vi.fn<() => SearchSnapshot | undefined>(),
  openFileViewer: vi.fn<() => Promise<void>>(),
  getInitialFolderName: vi.fn<() => Promise<string>>(),
  getInitialFileName: vi.fn<() => Promise<string>>(),
  buildTransferPropsFromSelection: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
  buildTransferPropsFromCursor: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
  logWarn: vi.fn(),
  logInfo: vi.fn(),
  logDebug: vi.fn(),
}

/**
 * Stands in for the store's `resolveSnapshotEntries` (selection wins, cursor is
 * the fallback, out-of-range dropped) over whatever `spies.getSnapshot` returns.
 * The real one is unit-tested in `search/snapshot-store.svelte.ts.test.ts`; this
 * copy keeps the opener specs about WHICH rows an opener acts on.
 */
export function resolveSnapshotEntriesStub(
  _id: string,
  selectedIndices: number[],
  cursorIndex: number,
): SearchSnapshot['entries'] {
  const snap = spies.getSnapshot()
  if (!snap) return []
  const indices = selectedIndices.length > 0 ? selectedIndices : [cursorIndex]
  return indices.flatMap((i) => (i >= 0 && i < snap.entries.length ? [snap.entries[i]] : []))
}

/** Builds a `FilePaneAPI` stub exposing only the members the file-operation band reads. */
export function buildPaneRef(
  overrides: Partial<{
    listingId: string | null
    volumeId: string
    hasParent: boolean
    selectedIndices: number[]
    allSelected: boolean
    quickFilterActive: boolean
    cursorIndex: number
    currentPath: string
    pathUnderCursor: string
    startRename: () => void
    cancelRename: () => void
    isRenaming: () => boolean
    isRowStateReady: () => boolean
    whenRowStateReady: (timeoutMs: number) => Promise<boolean>
    /** What the pane's row state names as holding its rows (`PaneRowState.unsettledBy`). */
    unsettledBy: () => RowsUnsettledBy[]
    getViewGeneration: () => number
    /** What the pane's checked cursor read (`refreshCursorEntry`) answers. */
    cursorEntry: FileEntry | null
    /** The files F3 steps through (`readViewerSelection`). */
    readViewerSelection: () => Promise<ViewerSelection>
  }> = {},
): FilePaneAPI {
  const stub = {
    refreshCursorEntry: vi.fn(() => Promise.resolve(overrides.cursorEntry ?? null)),
    getListingId: () => ('listingId' in overrides ? overrides.listingId : 'listing-1'),
    getLastSequence: () => 0,
    getViewGeneration: overrides.getViewGeneration ?? (() => 0),
    isRowStateReady: overrides.isRowStateReady ?? (() => true),
    whenRowStateReady: overrides.whenRowStateReady ?? (() => Promise.resolve(true)),
    getRowState: () => ({ unsettledBy: overrides.unsettledBy ?? (() => []) }),
    getVolumeId: () => overrides.volumeId ?? 'root',
    hasParentEntry: () => overrides.hasParent ?? false,
    getSelectedIndices: () => overrides.selectedIndices ?? [],
    readViewerSelection: overrides.readViewerSelection ?? (() => Promise.resolve({ kind: 'none' })),
    isAllSelected: () => overrides.allSelected ?? false,
    isQuickFilterActive: () => overrides.quickFilterActive ?? false,
    getCursorIndex: () => overrides.cursorIndex ?? 0,
    getCurrentPath: () => overrides.currentPath ?? '/Users/x/dir',
    getPathUnderCursor: () => overrides.pathUnderCursor,
    startRename: overrides.startRename ?? vi.fn(),
    cancelRename: overrides.cancelRename ?? vi.fn(),
    isRenaming: overrides.isRenaming ?? (() => false),
  }
  return stub as unknown as FilePaneAPI
}

interface AccessConfig {
  focusedPane?: 'left' | 'right'
  paneRefs?: Partial<Record<'left' | 'right', FilePaneAPI | undefined>>
  volumeIds?: Partial<Record<'left' | 'right', string>>
  paths?: Partial<Record<'left' | 'right', string>>
  volumes?: VolumeInfo[]
  showHiddenFiles?: boolean
  focusActivePane?: () => void
}

export function buildAccess(config: AccessConfig = {}): PaneAccess {
  const otherPane = (pane: 'left' | 'right'): 'left' | 'right' => (pane === 'left' ? 'right' : 'left')
  const defaultRef = buildPaneRef()
  return {
    getPaneRef: (pane) => (config.paneRefs && pane in config.paneRefs ? config.paneRefs[pane] : defaultRef),
    getPanePath: (pane) => config.paths?.[pane] ?? (pane === 'left' ? '/left/dir' : '/right/dir'),
    getPaneVolumeId: (pane) => config.volumeIds?.[pane] ?? 'root',
    getPaneHistory: () => ({ stack: [], currentIndex: 0 }),
    getFocusedPane: () => config.focusedPane ?? 'left',
    otherPane,
    getShowHiddenFiles: () => config.showHiddenFiles ?? true,
    getVolumes: () => config.volumes ?? [],
    focusActivePane: config.focusActivePane ?? (() => {}),
  }
}

export interface DialogsStub {
  showAlert: ReturnType<typeof vi.fn>
  showNewFolder: ReturnType<typeof vi.fn>
  showNewFile: ReturnType<typeof vi.fn>
  showTransfer: ReturnType<typeof vi.fn>
  showDeleteConfirmation: ReturnType<typeof vi.fn>
  showHomeFolderRefusal: ReturnType<typeof vi.fn>
  showChangeAttributes: ReturnType<typeof vi.fn>
  startTransferProgress: ReturnType<typeof vi.fn>
  closeConfirmationDialog: ReturnType<typeof vi.fn>
  isConfirmationDialogOpen: ReturnType<typeof vi.fn>
}

export function buildDialogs(): DialogsStub {
  return {
    showAlert: vi.fn(),
    showNewFolder: vi.fn(),
    showNewFile: vi.fn(),
    showTransfer: vi.fn(),
    showDeleteConfirmation: vi.fn(),
    showHomeFolderRefusal: vi.fn(),
    showChangeAttributes: vi.fn(),
    startTransferProgress: vi.fn(),
    closeConfirmationDialog: vi.fn(),
    isConfirmationDialogOpen: vi.fn(() => false),
  }
}

/** A minimal VolumeInfo with overridable flags. */
export function volume(overrides: Partial<VolumeInfo> = {}): VolumeInfo {
  return {
    id: 'root',
    name: 'Macintosh HD',
    mountIsReadOnly: false,
    supportsTrash: true,
    ...overrides,
  } as unknown as VolumeInfo
}

export function snapshotEntry(
  overrides: Partial<SearchSnapshot['entries'][number]> = {},
): SearchSnapshot['entries'][number] {
  return {
    name: 'doc.txt',
    path: '/real/dir/doc.txt',
    parentPath: '/real/dir',
    isDirectory: false,
    size: 42,
    modifiedAt: null,
    iconId: 'ext:txt',
    shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
    ...overrides,
  }
}

/** A snapshot of `entries`, found by a search that covered `volumeId`. */
export function snapshot(entries: SearchSnapshot['entries'], volumeId = 'root'): SearchSnapshot {
  return { entries, volumeId } as unknown as SearchSnapshot
}

export function fileEntry(overrides: Partial<FileEntry> = {}): FileEntry {
  return {
    name: 'doc.txt',
    path: '/Users/x/dir/doc.txt',
    isDirectory: false,
    isSymlink: false,
    size: 10,
    recursiveSize: undefined,
    recursiveFileCount: undefined,
    ...overrides,
  } as unknown as FileEntry
}

/**
 * What the backend's `get_delete_selection` answers for these rows (`cmdr-listing`'s `DeleteSelection::of`):
 * every path, the first `previewLimit` rows whole, and the counts, a link to a folder counting as a file.
 */
export function deleteSelectionOf(entries: FileEntry[], previewLimit = 10): DeleteSelection {
  const deletesAsFolder = (e: FileEntry) => e.isDirectory && !e.isSymlink
  const folderCount = entries.filter(deletesAsFolder).length
  const sizes = entries.map((e) => (deletesAsFolder(e) ? e.recursiveSize : e.size))
  return {
    paths: entries.map((e) => e.path),
    preview: entries.slice(0, previewLimit),
    fileCount: entries.length - folderCount,
    folderCount,
    symlinkCount: entries.filter((e) => e.isSymlink).length,
    itemSizes: sizes.every((s): s is number => s != null) ? sizes : null,
  }
}
