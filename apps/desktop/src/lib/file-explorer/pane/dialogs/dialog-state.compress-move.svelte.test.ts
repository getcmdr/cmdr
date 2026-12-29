/**
 * "Move into the archive", end to end through a real `createDialogState`: the
 * confirm's choice rides the birth props, and only a COMPLETED compress hands
 * its originals to the ordinary delete flow.
 *
 * - A completion trashes them in the background (the delete dialog's F2 path,
 *   with its Undo toast), whether the compress ran in the foreground or not.
 * - Where the source has no trash, the delete confirmation opens in permanent
 *   mode instead: nothing is deleted until the person says so.
 * - A cancel, an error, or a compress that left something out removes nothing.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { VolumeInfo, WriteOperationError } from '../../types'

const volumes: { list: VolumeInfo[] } = { list: [] }

vi.mock('#lib/tauri-commands/index.js', async () => ({
  ...(await import('#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js')).tauriCommandsMock(),
  refreshListing: vi.fn(() => Promise.resolve()),
  onDirectoryDiff: vi.fn(() => Promise.resolve(() => {})),
  findFileIndex: vi.fn(() => Promise.resolve(null)),
  setArchivePassword: vi.fn(() => Promise.resolve()),
  forgetContainerPassword: vi.fn(() => Promise.resolve()),
  notifyArchivePasswordPrompt: vi.fn(() => Promise.resolve()),
  notifyArchivePasswordDismissed: vi.fn(() => Promise.resolve()),
  dismissFailedOperation: vi.fn(() => Promise.resolve()),
  trashRoutingForPaths: vi.fn(() => Promise.resolve({ routing: 'trash', folderMayHoldOnlineOnly: false })),
  statPathsKinds: vi.fn((paths: string[]) => Promise.resolve(paths.map((path) => !path.includes('.')))),
}))
vi.mock('#lib/file-operations/queue/queue-window.js', async () =>
  (await import('#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js')).queueWindowMock(),
)
vi.mock('#lib/ui/toast/index.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/ui/toast/index.js')>()
  return { ...actual, addToast: vi.fn(actual.addToast) }
})
vi.mock('#lib/settings/index.js', async () =>
  (await import('#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js')).settingsMock(),
)
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => volumes.list }))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

import { createDialogState } from './dialog-state.svelte'
import { listeners, settle, snapshot } from '#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js'
import { deleteFiles, listOperations, trashFiles } from '#lib/tauri-commands/index.js'
import { addToast, clearAllToasts } from '#lib/ui/toast/index.js'
import { setForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import { getSetting } from '#lib/settings/index.js'
import {
  destroyOperationSessions,
  initOperationSessions,
} from '#lib/file-operations/operation-session/window-operation-sessions.svelte.js'
import type { TransferCompletePayload, TransferConfirmPayload } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import type { FilePaneAPI } from '../types'

const SOURCE_FOLDER = '/Users/test/photos'
const SOURCES = [`${SOURCE_FOLDER}/a.jpg`, `${SOURCE_FOLDER}/trip`]

function makePaneRef(clearSelection = vi.fn(), clearOperationSnapshot = vi.fn(() => null)) {
  return {
    clearSelection,
    selectAll: vi.fn(),
    snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
    clearOperationSnapshot,
    getListingId: vi.fn(() => 'listing-1'),
    getCurrentPath: vi.fn(() => SOURCE_FOLDER),
    refreshVolumeSpace: vi.fn(() => Promise.resolve()),
  } as unknown as FilePaneAPI
}

function makeState(pane = makePaneRef()) {
  return createDialogState({
    getLeftPaneRef: () => pane,
    getRightPaneRef: () => pane,
    getFocusedPaneRef: () => pane,
    getShowHiddenFiles: () => false,
    getExplorer: () => undefined,
    onRefocus: vi.fn(),
    skipsConfirmations: () => false,
    onOpenInEditor: vi.fn(),
  })
}

function compressDialogProps(over: Partial<TransferDialogPropsData> = {}): TransferDialogPropsData {
  return {
    initiator: 'user',
    operationType: 'compress',
    sourcePaths: SOURCES,
    destinationPath: '/Users/test/backup',
    direction: 'right',
    currentVolumeId: 'root',
    fileCount: 1,
    folderCount: 1,
    sourceFolderPath: SOURCE_FOLDER,
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    duplicateFollowUp: 'nothing',
    ...over,
  }
}

function confirmPayload(over: Partial<TransferConfirmPayload> = {}): TransferConfirmPayload {
  return {
    destination: '/Users/test/backup/photos.zip',
    volumeId: 'root',
    previewId: 'preview-1',
    conflictResolution: 'overwrite',
    operationType: 'compress',
    preKnownConflicts: [],
    compressMovesSources: true,
    ...over,
  }
}

function completed(over: Partial<TransferCompletePayload> = {}): TransferCompletePayload {
  return {
    filesProcessed: 5,
    filesSkipped: 0,
    bytesProcessed: 1024,
    appearedDuringMove: null,
    topLevelSkipped: null,
    refused: null,
    metadataLeftBehind: null,
    mayBeDeleted: null,
    lockedKept: null,
    durabilityUnconfirmed: null,
    alreadyGone: null,
    attributeSkips: null,
    leftOut: null,
    skipReasons: [],
    outOfReach: null,
    askedAboutArchive: null,
    keptAside: [],
    unlistedInArchive: 0,
    sourceUnchecked: false,
    foldersRemoved: 0,
    nothingLeft: false,
    leftOutByFilter: 0,
    ...over,
  }
}

/** Confirms a compress in the foreground, so the progress dialog holds it. */
function confirmInForeground(dialogs: ReturnType<typeof makeState>, over: Partial<TransferConfirmPayload> = {}) {
  dialogs.showTransfer(compressDialogProps())
  dialogs.handleTransferConfirm(confirmPayload(over))
}

beforeEach(async () => {
  vi.clearAllMocks()
  // The harness's own answers: every setting but the compression level reads as 200, so the trash is on.
  vi.mocked(getSetting).mockImplementation((key: string) => (key === 'behavior.archiveCompressionLevel' ? 6 : 200))
  clearAllToasts()
  volumes.list = [{ id: 'root', supportsTrash: true } as VolumeInfo]
  listeners.error = null
  listeners.complete = null
  vi.mocked(listOperations).mockResolvedValue([snapshot('op-1', 'running')])
  await initOperationSessions()
})

afterEach(() => {
  destroyOperationSessions()
  setForegroundOperationId(null)
})

describe('a foreground compress that moves its sources', () => {
  it('carries the choice into the birth props', () => {
    const dialogs = makeState()
    confirmInForeground(dialogs)
    expect(dialogs.transferProgressProps?.compressMovesSources).toBe(true)
  })

  it('trashes the originals once it completed', async () => {
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferComplete(completed())
    await settle()

    expect(trashFiles).toHaveBeenCalledOnce()
    expect(vi.mocked(trashFiles).mock.calls[0]?.[0]).toEqual(SOURCES)
    expect(deleteFiles).not.toHaveBeenCalled()
  })

  it('removes nothing when it was cancelled', async () => {
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferCancelled(2)
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(deleteFiles).not.toHaveBeenCalled()
  })

  it('removes nothing when it failed', async () => {
    const dialogs = makeState()
    confirmInForeground(dialogs)
    const ioError: WriteOperationError = { type: 'io_error', path: SOURCES[0], message: 'disk went away' }
    dialogs.handleTransferError(ioError, null)
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(deleteFiles).not.toHaveBeenCalled()
  })

  it('keeps every original, and says so, when the archive left something out', async () => {
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferComplete(completed({ filesSkipped: 1 }))
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(addToast).toHaveBeenCalledWith(
      'The originals stayed where they were: 1 item couldn’t go into the archive.',
      expect.objectContaining({ level: 'warn' }),
    )
  })

  it('asks before a permanent delete where the source has no trash, and deletes nothing yet', async () => {
    volumes.list = [{ id: 'root', supportsTrash: false } as VolumeInfo]
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferComplete(completed())
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(deleteFiles).not.toHaveBeenCalled()
    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.deleteDialogProps).toMatchObject({ sourcePaths: SOURCES, isPermanent: true, supportsTrash: false })
  })

  it('names the compress on the confirmed permanent delete, so originals that changed since stay', async () => {
    volumes.list = [{ id: 'root', supportsTrash: false } as VolumeInfo]
    setForegroundOperationId('op-compress')
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferComplete(completed())
    await settle()
    dialogs.handleDeleteConfirm(null, true)

    expect(dialogs.transferProgressProps).toMatchObject({ operationType: 'delete', packedBy: 'op-compress' })
  })

  it('takes the delete confirmation, permanent and saying why, when the trash is turned off in Settings', async () => {
    vi.mocked(getSetting).mockImplementation((key: string) => (key === 'fileOperations.useTrash' ? false : 200))
    const dialogs = makeState()
    confirmInForeground(dialogs)
    dialogs.handleTransferComplete(completed())
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(deleteFiles).not.toHaveBeenCalled()
    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.deleteDialogProps).toMatchObject({ isPermanent: true, trashTurnedOff: true })
  })

  it('leaves the originals of an ordinary compress alone', async () => {
    const dialogs = makeState()
    confirmInForeground(dialogs, { compressMovesSources: undefined })
    dialogs.handleTransferComplete(completed())
    await settle()

    expect(trashFiles).not.toHaveBeenCalled()
    expect(dialogs.showDeleteDialog).toBe(false)
  })
})

describe('a background compress that moves its sources', () => {
  it('trashes the originals once its completion lands', async () => {
    const dialogs = makeState()
    dialogs.showTransfer(compressDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ startInBackground: true }))
    await settle()

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'compress',
      filesProcessed: 5,
      filesSkipped: 0,
      bytesProcessed: 1024,
    })
    await settle()

    expect(trashFiles).toHaveBeenCalledOnce()
    expect(vi.mocked(trashFiles).mock.calls[0]?.[0]).toEqual(SOURCES)
  })

  it('leaves the selection made since alone when it trashes the originals', async () => {
    const clearSelection = vi.fn()
    const clearOperationSnapshot = vi.fn(() => null)
    const dialogs = makeState(makePaneRef(clearSelection, clearOperationSnapshot))
    dialogs.showTransfer(compressDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ startInBackground: true }))
    await settle()
    // The start itself drops the selection it packed; what's selected from here on is new.
    expect(clearSelection).toHaveBeenCalledOnce()

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'compress',
      filesProcessed: 5,
      filesSkipped: 0,
      bytesProcessed: 1024,
    })
    await settle()

    expect(trashFiles).toHaveBeenCalledOnce()
    expect(clearSelection).toHaveBeenCalledOnce()
    expect(clearOperationSnapshot).toHaveBeenCalledOnce()
  })
})
