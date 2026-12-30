/**
 * A password-protected compress and the paths that could carry its password
 * somewhere it must not go: Retry, the error dialog, and the archive-password
 * re-dispatch.
 *
 * The password is the zip's lock, kept only in the birth slot until the slot is
 * nulled. A retry without it would quietly write an UNPROTECTED zip, so a
 * protected compress is never offered a Retry at all.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { createDialogState } from './dialog-state.svelte'
import { retryPropsFrom } from './restart-props'
import type { TransferProgressPropsData, TransferConfirmPayload } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import {
  clearForegroundOperation,
  setForegroundFailureId,
  setForegroundOperationId,
} from '#lib/file-operations/foreground-operation.svelte.js'
import type { WriteOperationError } from '../../types'
import type { FilePaneAPI } from '../types'

const SECRET = 'correct horse battery staple'

vi.mock('#lib/tauri-commands/index.js', () => ({
  refreshListing: vi.fn(() => Promise.resolve()),
  onDirectoryDiff: vi.fn(() => Promise.resolve(() => {})),
  findFileIndex: vi.fn(() => Promise.resolve(null)),
  setArchivePassword: vi.fn(() => Promise.resolve()),
  forgetContainerPassword: vi.fn(() => Promise.resolve()),
  notifyArchivePasswordPrompt: vi.fn(() => Promise.resolve()),
  notifyArchivePasswordDismissed: vi.fn(() => Promise.resolve()),
  dismissFailedOperation: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

function makePaneRef(): FilePaneAPI {
  return {
    clearSelection: vi.fn(),
    selectAll: vi.fn(),
    snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
    clearOperationSnapshot: vi.fn(() => null),
    getListingId: vi.fn(() => 'listing-1'),
    getCurrentPath: vi.fn(() => '/Users/me/photos'),
    refreshVolumeSpace: vi.fn(() => Promise.resolve()),
  } as unknown as FilePaneAPI
}

function makeState() {
  const pane = makePaneRef()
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

function compressProps(over: Partial<TransferProgressPropsData> = {}): TransferProgressPropsData {
  return {
    initiator: 'user',
    operationType: 'compress',
    sourcePaths: ['/Users/me/photos/a.raw'],
    sourceFolderPath: '/Users/me/photos',
    sourcePaneSide: 'right',
    destinationPath: '/Users/me/backup/photos.zip',
    direction: 'left',
    previewId: 'preview-1',
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    conflictResolution: 'overwrite',
    duplicateFollowUp: 'nothing',
    ...over,
  }
}

const ioError: WriteOperationError = { type: 'io_error', path: '/Users/me/photos/a.raw', message: 'disk went away' }
const needsPassword: WriteOperationError = {
  type: 'archive_needs_password',
  path: '/Users/me/secret.zip/a.raw',
  container: 'archive',
  wrongAttempt: false,
}

function failInForeground(
  dialogs: ReturnType<typeof makeState>,
  props: TransferProgressPropsData,
  error: WriteOperationError,
): void {
  dialogs.startTransferProgress(props)
  setForegroundOperationId('op-7')
  dialogs.handleTransferError(error, null)
  clearForegroundOperation('op-7')
}

beforeEach(() => {
  vi.clearAllMocks()
  setForegroundOperationId(null)
  setForegroundFailureId(null)
})

describe('retry props for a compress', () => {
  it('offers none for a password-protected compress', () => {
    expect(retryPropsFrom(compressProps({ compressPassword: SECRET }))).toBeNull()
  })

  it('still offers a retry for an unprotected compress, which carries no password', () => {
    const retry = retryPropsFrom(compressProps())
    expect(retry).not.toBeNull()
    expect(retry && 'compressPassword' in retry && retry.compressPassword).toBeFalsy()
  })

  it('never carries a password into any retry, whatever the operation says it is', () => {
    // A password riding on a non-compress is a bug upstream; the retry must not echo it either way.
    const retry = retryPropsFrom(compressProps({ operationType: 'copy' }))
    expect(JSON.stringify(retry)).not.toContain(SECRET)
  })
})

describe('retry props for a move', () => {
  it('count nobody as warned about lost data: no dialog is on screen at a Retry', () => {
    const retry = retryPropsFrom(compressProps({ operationType: 'move', warnedOfLostStreams: true }))
    expect(retry?.warnedOfLostStreams).toBeUndefined()
  })

  it('are no paste of a cut, though the first run was', () => {
    const retry = retryPropsFrom(compressProps({ operationType: 'move', pastesCut: true }))
    expect(retry?.pastesCut).toBeUndefined()
  })

  it('say that an agent started it first, on a second Retry too', () => {
    const own = retryPropsFrom(compressProps({ operationType: 'move', initiator: 'user' }))
    expect(own?.firstStartedByAgent).toBe(false)
    for (const initiator of ['aiClient', 'agent', 'agentEdited'] as const) {
      const retry = retryPropsFrom(compressProps({ operationType: 'move', initiator }))
      expect(retry).toMatchObject({ initiator: 'user', firstStartedByAgent: true })
      expect(retry && retryPropsFrom(retry)).toMatchObject({ initiator: 'user', firstStartedByAgent: true })
    }
  })
})

describe('a protected compress that fails in the foreground', () => {
  it('opens the error dialog with no Retry, and the birth slot (the password) is gone', () => {
    const dialogs = makeState()
    failInForeground(dialogs, compressProps({ compressPassword: SECRET }), ioError)

    expect(dialogs.showTransferErrorDialog).toBe(true)
    expect(dialogs.transferErrorProps?.retry).toBeNull()
    expect(dialogs.transferProgressProps).toBeNull()
    expect(JSON.stringify(dialogs.transferErrorProps)).not.toContain(SECRET)
  })

  it('starts nothing when a Retry is pressed anyway (an MCP key press, say)', () => {
    const dialogs = makeState()
    failInForeground(dialogs, compressProps({ compressPassword: SECRET }), ioError)

    dialogs.handleTransferErrorRetry()

    expect(dialogs.showTransferErrorDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
    expect(dialogs.transferProgressProps).toBeNull()
  })

  it('does not raise the archive-password prompt, which would re-dispatch with the password', () => {
    const dialogs = makeState()
    failInForeground(dialogs, compressProps({ compressPassword: SECRET }), needsPassword)

    expect(dialogs.showUnlockDialog).toBe(false)
    expect(dialogs.showTransferErrorDialog).toBe(true)
    expect(dialogs.transferErrorProps?.retry).toBeNull()
  })

  it('keeps the unprotected compress retryable, and its archive-password prompt', () => {
    const dialogs = makeState()
    failInForeground(dialogs, compressProps(), ioError)
    expect(dialogs.transferErrorProps?.retry).not.toBeNull()

    const prompted = makeState()
    prompted.startTransferProgress(compressProps())
    prompted.handleTransferError(needsPassword, null)
    expect(prompted.showUnlockDialog).toBe(true)
  })
})

describe('confirming a compress', () => {
  function transferDialogProps(operationType: 'compress' | 'copy'): TransferDialogPropsData {
    return {
      initiator: 'user',
      operationType,
      sourcePaths: ['/Users/me/photos/a.raw'],
      destinationPath: '/Users/me/backup',
      direction: 'left',
      currentVolumeId: 'root',
      fileCount: 1,
      folderCount: 0,
      sourceFolderPath: '/Users/me/photos',
      sourceVolumeId: 'root',
      destVolumeId: 'root',
      duplicateFollowUp: 'nothing',
    }
  }

  function payload(over: Partial<TransferConfirmPayload>): TransferConfirmPayload {
    return {
      destination: '/Users/me/backup/photos.zip',
      volumeId: 'root',
      previewId: null,
      conflictResolution: 'overwrite',
      operationType: 'compress',
      preKnownConflicts: [],
      ...over,
    }
  }

  it('moves the password from the payload into the birth slot, for a compress only', () => {
    const dialogs = makeState()
    dialogs.showTransfer(transferDialogProps('compress'))
    dialogs.handleTransferConfirm(payload({ compressPassword: SECRET }))
    expect(dialogs.transferProgressProps?.compressPassword).toBe(SECRET)
  })

  it('drops a password on any other operation', () => {
    const dialogs = makeState()
    dialogs.showTransfer(transferDialogProps('copy'))
    dialogs.handleTransferConfirm(payload({ operationType: 'copy', compressPassword: SECRET }))
    expect(dialogs.transferProgressProps).not.toBeNull()
    expect(dialogs.transferProgressProps?.compressPassword).toBeUndefined()
  })
})
