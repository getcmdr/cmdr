/**
 * A start refused because a share's folders may be links: "Go on anyway" runs the same operation
 * with the person's word, and "Turn on direct connection" connects and asks the same question
 * again, once Cmdr is connected and ❌ never before.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createDialogState } from './dialog-state.svelte'
import type { DeleteDialogPropsData } from './dialog-props'
import type { WriteOperationError } from '../../types'
import type { FilePaneAPI } from '../types'
import { summarizeDeleteItems } from '#lib/file-operations/delete/delete-dialog-utils.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  refreshListing: vi.fn(() => Promise.resolve()),
  onDirectoryDiff: vi.fn(() => Promise.resolve(() => {})),
  findFileIndex: vi.fn(() => Promise.resolve(null)),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

const { connectDirectly } = vi.hoisted(() => ({
  connectDirectly: vi.fn<(target: { volumeId: string; shareName: string; onConnected?: () => void }) => void>(),
}))
vi.mock('../../network/direct-connect', () => ({ connectDirectly }))

const pane = {
  clearSelection: vi.fn(),
  selectAll: vi.fn(),
  snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
  clearOperationSnapshot: vi.fn(() => null),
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
