/**
 * A start refused because a share's folders may be links: "Go on anyway" runs the same operation
 * with the person's word, and "Turn on direct connection" connects and asks the same question
 * again, once Cmdr is connected and ❌ never before.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createDialogState } from './dialog-state.svelte'
import type { DeleteDialogPropsData, TransferProgressPropsData } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import type { WriteOperationError } from '../../types'
import type { FilePaneAPI } from '../types'
import type { ProgressAtStop } from '#lib/ipc/bindings.js'
import { summarizeDeleteItems } from '#lib/file-operations/delete/delete-dialog-utils.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  refreshListing: vi.fn(() => Promise.resolve()),
  onDirectoryDiff: vi.fn(() => Promise.resolve(() => {})),
  findFileIndex: vi.fn(() => Promise.resolve(null)),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

const { startInBackground } = vi.hoisted(() => ({
  startInBackground: vi.fn<(props: TransferProgressPropsData) => Promise<void>>(() => Promise.resolve()),
}))
vi.mock('../file-operations/background-operations.svelte', async (importOriginal) => {
  const original = await importOriginal<typeof import('../file-operations/background-operations.svelte')>()
  return {
    createBackgroundOperations: (deps: Parameters<typeof original.createBackgroundOperations>[0]) => {
      onStartRefused = (props, error) => {
        deps.onStartRefused(props, error, null)
      }
      return { ...original.createBackgroundOperations(deps), start: startInBackground }
    },
  }
})
/** What the background module calls when the backend turns a start down. */
let onStartRefused: (props: TransferProgressPropsData, error: WriteOperationError) => void = () => {}

const { connectDirectly } = vi.hoisted(() => ({
  connectDirectly: vi.fn<(target: { volumeId: string; shareName: string; onConnected?: () => void }) => void>(),
}))
vi.mock('../../network/direct-connect', () => ({ connectDirectly }))

const clearSelection = vi.fn()
const clearOperationSnapshot = vi.fn(() => null)
const pane = {
  clearSelection,
  selectAll: vi.fn(),
  snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
  clearOperationSnapshot,
  getListingId: vi.fn(() => 'listing-1'),
  getCurrentPath: vi.fn(() => '/mnt/share'),
  refreshVolumeSpace: vi.fn(() => Promise.resolve()),
} as unknown as FilePaneAPI

function makeState() {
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

const question: DeleteDialogPropsData = {
  initiator: 'user',
  sourcePaneSide: 'left',
  items: summarizeDeleteItems([{ name: 'album', isDirectory: true, isSymlink: false }]),
  sourcePaths: ['/mnt/share/album'],
  sourceFolderPath: '/mnt/share',
  isPermanent: true,
  supportsTrash: false,
  isFromCursor: true,
  sourceVolumeId: 'smb-1',
}

const transfer: TransferDialogPropsData = {
  initiator: 'user',
  operationType: 'copy',
  sourcePaths: ['/mnt/share/album'],
  destinationPath: '/Users/me/backup',
  direction: 'right',
  currentVolumeId: 'root',
  fileCount: 0,
  folderCount: 1,
  sourceFolderPath: '/mnt/share',
  sourceVolumeId: 'smb-1',
  destVolumeId: 'root',
  duplicateFollowUp: 'nothing',
}

const refused = (
  why: 'switchedOffForShare' | 'notReachable',
): Extract<WriteOperationError, { type: 'folders_may_be_links' }> => ({
  type: 'folders_may_be_links',
  path: '/mnt/share/album',
  volumeId: 'smb-1',
  share: 'share',
  why,
})

/** A delete the person confirmed, refused at its start. */
function refusedDelete(why: 'switchedOffForShare' | 'notReachable') {
  const dialogs = makeState()
  dialogs.showDeleteConfirmation(question)
  dialogs.handleDeleteConfirm('preview-1', true)
  dialogs.handleTransferError(refused(why), null)
  return dialogs
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('the selection after a permanent delete stopped', () => {
  const lone: WriteOperationError = { type: 'file_locked', path: '/mnt/share/album/deep.txt' }
  const several: WriteOperationError = {
    type: 'folders_not_writable',
    path: '/mnt/share/album',
    itemCount: 3,
    ownedByAnotherUser: 0,
    readOnly: 0,
    locked: 1,
    named: [{ path: '/mnt/share/album', block: 'locked', lock: '/mnt/share/album/deep.txt' }],
  }
  const at = (filesDone: number, filesTotal: number): ProgressAtStop => ({
    filesDone,
    filesTotal,
    bytesDone: 0,
    bytesTotal: 0,
    sourcesRemoved: null,
    sourcesLeft: null,
  })
  function stopWith(error: WriteOperationError, progress: ProgressAtStop | null) {
    const dialogs = makeState()
    dialogs.showDeleteConfirmation(question)
    dialogs.handleDeleteConfirm('preview-1', true)
    dialogs.handleTransferError(error, progress)
    expect(dialogs.showTransferErrorDialog).toBe(true)
    expect(clearOperationSnapshot).toHaveBeenCalledOnce()
  }

  // On another drive only the error dialog names what's locked, and the person takes that out of the selection.
  it.each([
    { what: 'several items, some locked', error: several, progress: null },
    { what: 'a lone lock', error: lone, progress: at(0, 9) },
    { what: 'a lone lock, the files only counted', error: lone, progress: at(5000, 0) },
  ])('stays when nothing went: $what', ({ error, progress }) => {
    stopWith(error, progress)
    expect(clearSelection).not.toHaveBeenCalled()
  })

  it('goes once something was deleted', () => {
    stopWith(lone, at(4, 9))
    expect(clearSelection).toHaveBeenCalledOnce()
  })
})

describe('"Delete the other 2"', () => {
  it('starts a permanent delete of exactly those paths, with what the dialog walked', () => {
    const dialogs = makeState()
    const sourcePaths = ['/mnt/share/album', '/mnt/share/a', '/mnt/share/b']
    dialogs.showDeleteConfirmation({ ...question, sourcePaths, itemSizes: [1, 2, 3] })

    dialogs.handleDeleteConfirm('preview-1', true, undefined, ['/mnt/share/a', '/mnt/share/b'])

    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.transferProgressProps).toMatchObject({
      operationType: 'delete',
      sourcePaths: ['/mnt/share/a', '/mnt/share/b'],
      previewId: 'preview-1',
    })
    expect(dialogs.transferProgressProps?.itemSizes).toBeUndefined()
    expect(dialogs.transferProgressProps?.folderCount).toBeUndefined()
  })
})

describe('a start refused because folders may be links', () => {
  it('goes on with the person’s word, and only from that press', () => {
    const dialogs = refusedDelete('notReachable')
    expect(dialogs.showTransferErrorDialog).toBe(true)
    dialogs.handleTransferErrorGoOnAnyway()
    expect(dialogs.showTransferErrorDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(true)
    expect(dialogs.transferProgressProps).toMatchObject({
      operationType: 'delete',
      sourcePaths: ['/mnt/share/album'],
      acceptHiddenLinks: true,
    })
  })

  it('connects, and asks the same question again once connected', () => {
    const dialogs = refusedDelete('switchedOffForShare')
    dialogs.handleTransferErrorConnectDirectly()

    expect(connectDirectly).toHaveBeenCalledWith(expect.objectContaining({ volumeId: 'smb-1', shareName: 'share' }))
    expect(dialogs.showTransferErrorDialog).toBe(false)
    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)

    connectDirectly.mock.lastCall?.[0].onConnected?.()
    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.deleteDialogProps).toMatchObject({ sourcePaths: ['/mnt/share/album'], isPermanent: true })
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  // An Enter typed while the first F8 waited answered THAT question: carried over, it would confirm
  // the reopened dialog with nobody at the keys.
  it('leaves behind the keys typed ahead of the first question', () => {
    const dialogs = makeState()
    dialogs.showDeleteConfirmation({ ...question, isPermanent: false, supportsTrash: true, queuedKey: 'Enter' })
    dialogs.handleDeleteConfirm('preview-1', false)
    dialogs.handleTransferError(refused('switchedOffForShare'), null)
    dialogs.handleTransferErrorConnectDirectly()
    connectDirectly.mock.lastCall?.[0].onConnected?.()

    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.deleteDialogProps?.queuedKey).toBeUndefined()
  })

  it('leaves behind the keys typed ahead of a transfer too', () => {
    const dialogs = makeState()
    dialogs.showTransfer({ ...transfer, queuedKey: 'Enter', queuedOperations: ['move'] })
    dialogs.handleTransferConfirm({
      destination: '/Users/me/backup',
      volumeId: 'root',
      previewId: 'preview-1',
      conflictResolution: 'stop',
      operationType: 'move',
      preKnownConflicts: [],
    })
    dialogs.handleTransferError(refused('switchedOffForShare'), null)
    dialogs.handleTransferErrorConnectDirectly()
    connectDirectly.mock.lastCall?.[0].onConnected?.()

    expect(dialogs.showTransferDialog).toBe(true)
    expect(dialogs.transferDialogProps?.queuedKey).toBeUndefined()
    expect(dialogs.transferDialogProps?.queuedOperations).toBeUndefined()
  })

  // A paste asks nothing first, so there's no question to go back to: it starts, where it was started.
  it('starts a paste sent to the background there again once connected, with no progress dialog', () => {
    const dialogs = makeState()
    const paste: TransferProgressPropsData = {
      initiator: 'user',
      operationType: 'copy',
      sourcePaths: ['/mnt/share/album'],
      sourceFolderPath: '/mnt/share',
      sourcePaneSide: 'left',
      destinationPath: '/Users/me/backup',
      direction: 'right',
      previewId: null,
      sourceVolumeId: 'smb-1',
      destVolumeId: 'root',
      duplicateFollowUp: 'openRenameEditor',
      startInBackground: true,
    }
    onStartRefused(paste, refused('switchedOffForShare'))
    expect(dialogs.showTransferErrorDialog).toBe(true)
    dialogs.handleTransferErrorConnectDirectly()
    expect(startInBackground).not.toHaveBeenCalled()

    connectDirectly.mock.lastCall?.[0].onConnected?.()
    expect(startInBackground).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ sourcePaths: ['/mnt/share/album'], startInBackground: true }),
    )
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it('starts nothing when no connection comes of it', () => {
    const dialogs = refusedDelete('switchedOffForShare')
    dialogs.handleTransferErrorConnectDirectly()
    // The flow says why itself and never calls back.
    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it('steps the delete dialog aside for its own button, and brings it back', () => {
    const dialogs = makeState()
    dialogs.showDeleteConfirmation(question)
    dialogs.handleDeleteConnectDirectly(refused('switchedOffForShare'))
    expect(dialogs.showDeleteDialog).toBe(false)
    connectDirectly.mock.lastCall?.[0].onConnected?.()
    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.transferProgressProps).toBeNull()
  })
})
