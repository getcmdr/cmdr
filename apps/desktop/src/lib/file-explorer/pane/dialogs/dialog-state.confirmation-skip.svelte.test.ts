/**
 * The "Skip confirmation" setting at the one place every entry point opens a
 * confirmation: `showTransfer` and `showDeleteConfirmation` start the operation
 * straight away when it's on and the confirmation may be skipped, and show the
 * dialog otherwise. Which confirmations qualify: `confirmation-skip.test.ts`.
 */

import { summarizeDeleteItems } from '#lib/file-operations/delete/delete-dialog-utils.js'
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { createDialogState } from './dialog-state.svelte'
import type { DeleteDialogPropsData, TransferProgressPropsData } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import type { FilePaneAPI } from '../types'

vi.mock('#lib/tauri-commands/index.js', () => ({
  refreshListing: vi.fn(() => Promise.resolve()),
  onDirectoryDiff: vi.fn(() => Promise.resolve(() => {})),
  findFileIndex: vi.fn(() => Promise.resolve(null)),
  dismissFailedOperation: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [{ id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }],
}))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))

/** "Use the trash", which `showDeleteConfirmation` reads as it opens; each `makeState` sets it. */
const settings = vi.hoisted(() => ({ useTrash: true }))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: (id: string) => (id === 'fileOperations.useTrash' ? settings.useTrash : undefined),
}))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

const { startInBackground } = vi.hoisted(() => ({ startInBackground: vi.fn((_props: unknown) => Promise.resolve()) }))
vi.mock('../file-operations/background-operations.svelte', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../file-operations/background-operations.svelte')>()
  return {
    ...actual,
    createBackgroundOperations: (...args: Parameters<typeof actual.createBackgroundOperations>) => ({
      ...actual.createBackgroundOperations(...args),
      start: startInBackground,
      startAll: ([first]: TransferProgressPropsData[]) => startInBackground(first),
    }),
  }
})

const SOURCE_FOLDER = '/Users/me/photos'

function makePaneRef(): FilePaneAPI {
  return {
    clearSelection: vi.fn(),
    selectAll: vi.fn(),
    snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
    clearOperationSnapshot: vi.fn(() => null),
    getListingId: vi.fn(() => 'listing-1'),
    getCurrentPath: vi.fn(() => SOURCE_FOLDER),
    refreshVolumeSpace: vi.fn(() => Promise.resolve()),
  } as unknown as FilePaneAPI
}

function makeState(skip: boolean, usesTrash = true) {
  settings.useTrash = usesTrash
  const pane = makePaneRef()
  return createDialogState({
    getLeftPaneRef: () => pane,
    getRightPaneRef: () => pane,
    getFocusedPaneRef: () => pane,
    getShowHiddenFiles: () => false,
    getExplorer: () => undefined,
    skipsConfirmations: () => skip,
    onRefocus: vi.fn(),
    onOpenInEditor: vi.fn(),
  })
}

function transferProps(overrides: Partial<TransferDialogPropsData> = {}): TransferDialogPropsData {
  return {
    initiator: 'user',
    operationType: 'copy',
    sourcePaths: [`${SOURCE_FOLDER}/first.jpg`],
    destinationPath: '/Users/me/backup',
    direction: 'left',
    currentVolumeId: 'root',
    fileCount: 1,
    folderCount: 0,
    sourceFolderPath: SOURCE_FOLDER,
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    duplicateFollowUp: 'openRenameEditor',
    ...overrides,
  }
}

function deleteProps(overrides: Partial<DeleteDialogPropsData> = {}): DeleteDialogPropsData {
  return {
    sourcePaneSide: 'left',
    initiator: 'user',
    items: summarizeDeleteItems([{ name: 'first.jpg', size: 10, isDirectory: false, isSymlink: false }]),
    itemSizes: [10],
    sourcePaths: [`${SOURCE_FOLDER}/first.jpg`],
    sourceFolderPath: SOURCE_FOLDER,
    isPermanent: false,
    supportsTrash: true,
    isFromCursor: true,
    sourceVolumeId: 'root',
    ...overrides,
  }
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('showTransfer with confirmations skipped', () => {
  it('starts the copy into the other pane without showing the dialog', () => {
    const dialogs = makeState(true)

    dialogs.showTransfer(transferProps())

    expect(dialogs.showTransferDialog).toBe(false)
    expect(dialogs.transferDialogProps).toBeNull()
    expect(dialogs.showTransferProgressDialog).toBe(true)
    expect(dialogs.transferProgressProps).toMatchObject({
      operationType: 'copy',
      sourcePaths: [`${SOURCE_FOLDER}/first.jpg`],
      destinationPath: '/Users/me/backup',
      destVolumeId: 'root',
      previewId: null,
      conflictResolution: 'stop',
      duplicateFollowUp: 'openRenameEditor',
    })
  })

  it('starts a move without the dialog, and says nobody was warned about what it may lose', () => {
    const dialogs = makeState(true)

    dialogs.showTransfer(transferProps({ operationType: 'move' }))

    expect(dialogs.showTransferDialog).toBe(false)
    expect(dialogs.transferProgressProps?.operationType).toBe('move')
    expect(dialogs.transferProgressProps?.warnedOfLostStreams).toBeUndefined()
  })

  it('starts once for an Enter typed while the press waited, and leaves no key behind', () => {
    const dialogs = makeState(true)
    const handleTransferConfirm = vi.spyOn(dialogs, 'handleTransferConfirm')

    dialogs.showTransfer(transferProps({ queuedKey: 'Enter' }))

    expect(handleTransferConfirm).toHaveBeenCalledTimes(1)
    expect(dialogs.showTransferDialog).toBe(false)
    expect(dialogs.transferDialogProps).toBeNull()
  })

  it('starts in the background, once, for an F2 typed while the press waited', () => {
    const dialogs = makeState(true)

    dialogs.showTransfer(transferProps({ queuedKey: 'F2', queuedOperations: ['move'] }))

    expect(startInBackground).toHaveBeenCalledTimes(1)
    expect(startInBackground).toHaveBeenCalledWith(
      expect.objectContaining({ operationType: 'copy', startInBackground: true }),
    )
    expect(dialogs.showTransferDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it('still shows the dialog when this transfer has to show it', () => {
    const dialogs = makeState(true)

    dialogs.showTransfer(transferProps({ operationType: 'compress' }))

    expect(dialogs.showTransferDialog).toBe(true)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it.each(['agent', 'agentEdited', 'aiClient'] as const)(
    'starts nothing when %s asked: a person decides',
    (initiator) => {
      const dialogs = makeState(true)

      dialogs.showTransfer(transferProps({ initiator }))

      expect(dialogs.showTransferDialog).toBe(true)
      expect(dialogs.showTransferProgressDialog).toBe(false)
    },
  )

  it('shows the dialog when the setting is off', () => {
    const dialogs = makeState(false)

    dialogs.showTransfer(transferProps())

    expect(dialogs.showTransferDialog).toBe(true)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})

describe('showDeleteConfirmation with confirmations skipped', () => {
  it('moves to the trash without showing the dialog', () => {
    const dialogs = makeState(true)

    dialogs.showDeleteConfirmation(deleteProps())

    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(true)
    expect(dialogs.transferProgressProps).toMatchObject({
      operationType: 'trash',
      sourcePaths: [`${SOURCE_FOLDER}/first.jpg`],
      previewId: null,
      itemSizes: [10],
    })
  })

  it('trashes in the background, once, for an F2 typed while the press waited', () => {
    const dialogs = makeState(true)

    dialogs.showDeleteConfirmation(deleteProps({ queuedKey: 'F2' }))

    expect(startInBackground).toHaveBeenCalledTimes(1)
    expect(startInBackground).toHaveBeenCalledWith(
      expect.objectContaining({ operationType: 'trash', startInBackground: true }),
    )
    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it('opens the dialog for an F2 on a permanent delete', () => {
    const dialogs = makeState(true)

    dialogs.showDeleteConfirmation(deleteProps({ isPermanent: true, queuedKey: 'F2' }))

    expect(dialogs.showDeleteDialog).toBe(true)
    expect(startInBackground).not.toHaveBeenCalled()
  })

  it.each(['agent', 'agentEdited', 'aiClient'] as const)(
    'trashes nothing when %s asked: a person decides',
    (initiator) => {
      const dialogs = makeState(true)

      dialogs.showDeleteConfirmation(deleteProps({ initiator }))

      expect(dialogs.showDeleteDialog).toBe(true)
      expect(dialogs.showTransferProgressDialog).toBe(false)
    },
  )

  it('always asks before a permanent delete', () => {
    const dialogs = makeState(true)

    dialogs.showDeleteConfirmation(deleteProps({ isPermanent: true }))

    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})

describe('showDeleteConfirmation with the trash turned off', () => {
  it('opens the F8 dialog as a permanent delete that says the trash is off', () => {
    const dialogs = makeState(false, false)

    dialogs.showDeleteConfirmation(deleteProps())

    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.deleteDialogProps).toMatchObject({ isPermanent: true, trashTurnedOff: true })
  })

  it('still asks with confirmations skipped: a permanent delete never starts unasked', () => {
    const dialogs = makeState(true, false)

    dialogs.showDeleteConfirmation(deleteProps())

    expect(dialogs.showDeleteDialog).toBe(true)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})
