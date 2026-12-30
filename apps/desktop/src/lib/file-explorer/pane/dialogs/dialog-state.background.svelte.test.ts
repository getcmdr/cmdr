/**
 * The main window's half of a background start (#381): F2 (or the Background
 * button) in the copy/move/compress or trash dialog.
 *
 * What it must hold, end to end through a real `createDialogState`:
 *
 * - **The same operation Enter would start**, from the same payload, with no
 *   progress dialog EVER mounted and the progress slot left free, so the next
 *   F5 opens at once (TC's F5, F2, F5, F2).
 * - **A trash, never a permanent delete.** The delete dialog's background
 *   confirm carries no mode at all, so there is nothing to get wrong here.
 * - **Every follow-up a foreground start has still lands**, or is absent on
 *   purpose: a refused start opens the error dialog, and its Retry starts in the
 *   background again; an archive-password stop raises the prompt, and the
 *   person's submit re-dispatches in the background again.
 * - **A job sent to the background from the progress dialog gets the same
 *   password follow-up**: the backend doesn't retain that stop, so before this
 *   nothing asked.
 */

import { summarizeDeleteItems } from '#lib/file-operations/delete/delete-dialog-utils.js'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'
import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { WriteOperationError } from '../../types'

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
}))
vi.mock('#lib/file-operations/queue/queue-window.js', async () =>
  (await import('#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js')).queueWindowMock(),
)
// The real store behind a spy, so a case can read what's actually on screen.
vi.mock('#lib/ui/toast/index.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/ui/toast/index.js')>()
  return { ...actual, addToast: vi.fn(actual.addToast) }
})
vi.mock('#lib/settings/index.js', async () =>
  (await import('#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js')).settingsMock(),
)
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({ removeEntryFromAllSnapshots: vi.fn() }))
vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', () => ({ moveCursorToNewFolder: vi.fn() }))

import { createDialogState } from './dialog-state.svelte'
import { listeners, settle, snapshot } from '#lib/file-operations/transfer/test-transfer-progress-harness.svelte.js'
import { copyBetweenVolumes, deleteFiles, listOperations, trashFiles } from '#lib/tauri-commands/index.js'
import { dispatchTransferOperation } from '#lib/file-operations/transfer/transfer-dispatch.js'
import { addToast, clearAllToasts, getToasts } from '#lib/ui/toast/index.js'
import QueueHandoffToastContent from '#lib/file-operations/queue/QueueHandoffToastContent.svelte'
import { queueHandoffToastId, showQueueHandoffToast } from '#lib/file-operations/queue/queue-handoff-toast.js'
import { OWN_PRESS_MS, startOwnPressWatch } from '#lib/ui/own-press.js'
import { emit } from '@tauri-apps/api/event'
import { setForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import TrashCompleteToastContent from '#lib/file-operations/delete/TrashCompleteToastContent.svelte'
import {
  destroyOperationSessions,
  initOperationSessions,
} from '#lib/file-operations/operation-session/window-operation-sessions.svelte.js'
import type { DeleteDialogPropsData, TransferConfirmPayload } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import type { FilePaneAPI } from '../types'

const SOURCE_FOLDER = '/Users/me/photos'

function makePaneRef() {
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

function makeState() {
  const onRefocus = vi.fn()
  const left = makePaneRef()
  const right = makePaneRef()
  const dialogs = createDialogState({
    getLeftPaneRef: () => left,
    getRightPaneRef: () => right,
    getFocusedPaneRef: () => left,
    getShowHiddenFiles: () => false,
    getExplorer: () => undefined,
    onRefocus,
    skipsConfirmations: () => false,
    onOpenInEditor: vi.fn(),
  })
  return { dialogs, onRefocus, left }
}

function transferDialogProps(): TransferDialogPropsData {
  return {
    initiator: 'user',
    operationType: 'copy',
    sourcePaths: [`${SOURCE_FOLDER}/a.jpg`, `${SOURCE_FOLDER}/b.jpg`],
    destinationPath: '/Users/me/backup',
    direction: 'right',
    currentVolumeId: 'root',
    fileCount: 2,
    folderCount: 0,
    sourceFolderPath: SOURCE_FOLDER,
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    duplicateFollowUp: 'nothing',
  }
}

function confirmPayload(over: Partial<TransferConfirmPayload> = {}): TransferConfirmPayload {
  return {
    destination: '/Users/me/backup',
    volumeId: 'root',
    previewId: 'preview-1',
    conflictResolution: 'stop',
    operationType: 'copy',
    preKnownConflicts: ['b.jpg'],
    ...over,
  }
}

function deleteDialogProps(): DeleteDialogPropsData {
  return {
    sourcePaneSide: 'left',
    initiator: 'user',
    items: summarizeDeleteItems([{ name: 'a.jpg', isDirectory: false, isSymlink: false, size: 10 }]),
    itemSizes: [10],
    sourcePaths: [`${SOURCE_FOLDER}/a.jpg`],
    sourceFolderPath: SOURCE_FOLDER,
    isPermanent: false,
    supportsTrash: true,
    isFromCursor: true,
    sourceVolumeId: 'root',
  }
}

const needsPassword: WriteOperationError = {
  type: 'archive_needs_password',
  path: '/Users/me/secret.zip',
  container: 'archive',
  wrongAttempt: false,
}

/** Starts a copy in the background from an open transfer dialog. */
async function startCopyInBackground(operationType: 'copy' | 'move' = 'copy') {
  const state = makeState()
  state.dialogs.showTransfer({ ...transferDialogProps(), operationType })
  state.dialogs.handleTransferConfirm(confirmPayload({ operationType, startInBackground: true }))
  await settle()
  return state
}

beforeEach(async () => {
  vi.clearAllMocks()
  clearAllToasts()
  listeners.error = null
  listeners.complete = null
  vi.mocked(listOperations).mockResolvedValue([snapshot('op-1', 'running')])
  await initOperationSessions()
})

afterEach(() => {
  destroyOperationSessions()
  setForegroundOperationId(null)
})

describe('F2 in the transfer dialog', () => {
  it('starts exactly the operation Enter would, from the same payload', async () => {
    // What Enter would dispatch: the birth props the progress dialog mounts with.
    const enter = makeState()
    enter.dialogs.showTransfer(transferDialogProps())
    enter.dialogs.handleTransferConfirm(confirmPayload())
    const enterProps = enter.dialogs.transferProgressProps
    if (!enterProps) throw new Error('Enter started nothing')
    await dispatchTransferOperation(enterProps)
    const enterCall = vi.mocked(copyBetweenVolumes).mock.calls[0]
    vi.mocked(copyBetweenVolumes).mockClear()

    await startCopyInBackground()

    expect(copyBetweenVolumes).toHaveBeenCalledOnce()
    expect(vi.mocked(copyBetweenVolumes).mock.calls[0]).toEqual(enterCall)
  })

  it('mounts no progress dialog, closes the setup dialog, and gives the pane its keys back', async () => {
    const { dialogs, onRefocus } = await startCopyInBackground()

    expect(dialogs.showTransferProgressDialog).toBe(false)
    expect(dialogs.transferProgressProps).toBeNull()
    expect(dialogs.showTransferDialog).toBe(false)
    expect(onRefocus).toHaveBeenCalled()
  })

  it('leaves the progress slot free, so the next F5 opens at once', async () => {
    const { dialogs } = await startCopyInBackground()

    dialogs.showTransfer(transferDialogProps())
    expect(dialogs.showTransferDialog).toBe(true)
    dialogs.handleTransferConfirm(confirmPayload({ destination: '/Users/me/second' }))
    expect(dialogs.showTransferProgressDialog).toBe(true)
    // The second operation took the slot, rather than being refused over the first.
    expect(dialogs.transferProgressProps?.destinationPath).toBe('/Users/me/second')
  })
})

describe('an MCP confirm in the background', () => {
  // The `dialog_confirm` round-trip's id rides the press into the start, which
  // answers it with the id the backend minted.
  it('answers its round-trip with the started copy’s operationId', async () => {
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())

    dialogs.handleTransferConfirm(confirmPayload({ startInBackground: true, mcpRequestId: 'req-7' }))
    await settle()

    expect(emit).toHaveBeenCalledWith('mcp-response', { requestId: 'req-7', ok: true, operationId: 'op-1' })
  })

  it('answers its round-trip with the started trash’s operationId', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())

    dialogs.handleTrashInBackground('preview-9', { mcpRequestId: 'req-8' })
    await settle()

    expect(emit).toHaveBeenCalledWith('mcp-response', { requestId: 'req-8', ok: true, operationId: 'op-1' })
  })
})

describe('F2 in the delete dialog', () => {
  it('trashes in the background, never deletes, and mounts no progress dialog', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())

    dialogs.handleTrashInBackground('preview-9')
    await settle()

    expect(trashFiles).toHaveBeenCalledWith(
      [`${SOURCE_FOLDER}/a.jpg`],
      [10],
      expect.objectContaining({ previewId: 'preview-9' }),
      'user',
    )
    expect(deleteFiles).not.toHaveBeenCalled()
    expect(dialogs.showDeleteDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})

describe('a background job that finishes', () => {
  function complete(
    operationType: 'trash' | 'copy' | 'move',
    refused: { itemCount: number; reason: 'notPermitted' } | null,
  ) {
    listeners.complete?.({
      operationId: 'op-1',
      operationType,
      filesProcessed: 1,
      filesSkipped: 0,
      bytesProcessed: 10,
      refused,
    })
  }

  it('says so for a trash, with the toast that carries Undo and Go to trash', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())
    dialogs.handleTrashInBackground('preview-9')
    await settle()
    vi.mocked(addToast).mockClear()

    complete('trash', null)
    await settle()

    expect(addToast).toHaveBeenCalledOnce()
    const [content, options] = vi.mocked(addToast).mock.calls[0] ?? []
    expect(content).toBe(TrashCompleteToastContent)
    expect(options).toMatchObject({
      level: 'success',
      props: { message: 'Moved 1 file to trash', operationId: 'op-1', sourceFolderPath: SOURCE_FOLDER },
    })
  })

  // A queued trash whose items all left while it waited completes having moved
  // nothing (ERR-962JD); the sources-gone toast says why, and an Undo toast for
  // "Moved 0 files to trash" would offer to undo nothing.
  it('stays quiet for a trash that had nothing left to move', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())
    dialogs.handleTrashInBackground('preview-9')
    await settle()
    vi.mocked(addToast).mockClear()

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'trash',
      filesProcessed: 0,
      filesSkipped: 2,
      bytesProcessed: 0,
      refused: null,
    })
    await settle()

    expect(addToast).not.toHaveBeenCalled()
  })

  it('names what a partly refused background trash left behind, beside the Undo toast', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())
    dialogs.handleTrashInBackground('preview-9')
    await settle()
    vi.mocked(addToast).mockClear()

    complete('trash', { itemCount: 1, reason: 'notPermitted' })
    await settle()

    expect(addToast).toHaveBeenCalledTimes(2)
    expect(vi.mocked(addToast).mock.calls[0]?.[0]).toBe(TrashCompleteToastContent)
    expect(vi.mocked(addToast).mock.calls[1]?.[1]).toMatchObject({ level: 'warn' })
  })

  // One keypress, one toast: a plain local trash finishes about as fast as the
  // handoff toast appears, and "Sent to the background" is stale once it's done.
  it('replaces the handoff toast with the Undo toast, rather than stacking both', async () => {
    const { dialogs } = makeState()
    dialogs.showDeleteConfirmation(deleteDialogProps())
    dialogs.handleTrashInBackground('preview-9')
    await settle()
    expect(getToasts().map((t) => t.content)).toEqual([QueueHandoffToastContent])

    complete('trash', null)
    await settle()

    expect(getToasts().map((t) => t.content)).toEqual([TrashCompleteToastContent])
  })

  it.each(['copy', 'move'] as const)(
    'lets a clean %s’s result take the handoff toast’s place while it’s up',
    async (operationType) => {
      await startCopyInBackground(operationType)
      expect(getToasts().map((t) => t.content)).toEqual([QueueHandoffToastContent])

      complete(operationType, null)
      await settle()

      expect(getToasts()).toHaveLength(1)
      expect(getToasts()[0]).toMatchObject({
        content: operationType === 'copy' ? 'Copied 2 files.' : 'Moved 2 files.',
        dismissal: 'transient',
      })
    },
  )

  it('stays quiet for a clean copy whose handoff toast has gone', async () => {
    await startCopyInBackground()
    clearAllToasts()
    vi.mocked(addToast).mockClear()

    complete('copy', null)
    await settle()

    expect(addToast).not.toHaveBeenCalled()
    expect(getToasts()).toEqual([])
  })

  it('leaves another job’s handoff toast alone', async () => {
    await startCopyInBackground()
    clearAllToasts()
    showQueueHandoffToast('Sent to the background.', 'op-other')

    complete('copy', null)
    await settle()

    expect(getToasts().map((t) => t.id)).toEqual([queueHandoffToastId('op-other')])
  })

  // Nobody watched it, so the toast is the only one to say it (#1631 made this the everyday copy).
  it.each([
    ['its files aren’t confirmed on the disk', { durabilityUnconfirmed: { volumeName: 'Stick' } }, 'Stick'],
    ['the archive still holds files no pane shows', { unlistedInArchive: 2 }, '2'],
    ['nobody could check the disk image', { sourceUnchecked: true }, ''],
    [
      'the destination couldn’t keep the creation dates',
      { metadataLeftBehind: { classes: [{ class: 'creationDates', itemCount: 1 }] } },
      'creation dates',
    ],
  ] satisfies [string, Partial<WriteCompleteEvent>, string][])(
    'says so for a copy when %s',
    async (_what, ending, words) => {
      await startCopyInBackground()
      vi.mocked(addToast).mockClear()

      listeners.complete?.({
        operationId: 'op-1',
        operationType: 'copy',
        filesProcessed: 1,
        filesSkipped: 0,
        bytesProcessed: 10,
        ...ending,
      })
      await settle()

      expect(addToast).toHaveBeenCalledWith(expect.stringContaining(words), expect.anything())
    },
  )

  it('leaves that to the view, when the job is watched through Show', async () => {
    await startCopyInBackground()
    vi.mocked(addToast).mockClear()
    setForegroundOperationId('op-1')

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'copy',
      filesProcessed: 1,
      filesSkipped: 0,
      bytesProcessed: 10,
      sourceUnchecked: true,
    })
    await settle()

    expect(addToast).not.toHaveBeenCalled()
  })

  it('still says that Cmdr can’t open an archive the person had made anyway', async () => {
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(
      confirmPayload({ operationType: 'compress', destination: '/Users/me/a.zip', startInBackground: true }),
    )
    await settle()
    vi.mocked(addToast).mockClear()

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'compress',
      filesProcessed: 3,
      filesSkipped: 0,
      bytesProcessed: 1,
      askedAboutArchive: { kind: 'madeAnyway' },
    })
    await settle()

    expect(addToast).toHaveBeenCalledWith(
      expect.stringContaining('Cmdr can’t open this archive, but other apps may.'),
      expect.objectContaining({ level: 'info' }),
    )
  })
})

describe('a copy of only some files (#707)', () => {
  const onlyFiles = { include: ['*.jpg'], exclude: [] }

  it('says in the background too how many files it left out', async () => {
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ onlyFiles, startInBackground: true }))
    await settle()
    expect(vi.mocked(copyBetweenVolumes).mock.calls[0][4]).toMatchObject({ onlyFiles })
    vi.mocked(addToast).mockClear()

    listeners.complete?.({
      operationId: 'op-1',
      operationType: 'copy',
      filesProcessed: 1,
      filesSkipped: 0,
      bytesProcessed: 1,
      topLevelSkipped: { files: 1, folders: 0, kindUnknown: 0 },
      leftOutByFilter: 1,
    })
    await settle()

    expect(addToast).toHaveBeenCalledWith(
      'Copied 1 file.\nYour filter left out 1 file.',
      expect.objectContaining({ level: 'success' }),
    )
  })

  it('keeps the filter on a Retry', async () => {
    const refusal = Object.assign(new Error('inside'), { type: 'destination_inside_source', path: '/src' })
    vi.mocked(copyBetweenVolumes).mockImplementationOnce(() => Promise.reject(refusal))
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ onlyFiles, startInBackground: true }))
    await settle()

    dialogs.handleTransferErrorRetry()
    await settle()

    expect(copyBetweenVolumes).toHaveBeenCalledTimes(2)
    expect(vi.mocked(copyBetweenVolumes).mock.calls[1][4]).toMatchObject({ onlyFiles })
  })

  it('hands no filter to a move or a compress, which would refuse it', () => {
    for (const operationType of ['move', 'compress'] as const) {
      const { dialogs } = makeState()
      dialogs.showTransfer(transferDialogProps())
      dialogs.handleTransferConfirm(confirmPayload({ operationType, onlyFiles }))
      expect(dialogs.transferProgressProps).not.toHaveProperty('onlyFiles')
    }
  })
})

describe('a refused background start', () => {
  it('holds the error dialog while another dialog is up, and opens it once that closes', async () => {
    let refuse: (reason: unknown) => void = () => {}
    vi.mocked(copyBetweenVolumes).mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          refuse = reject
        }),
    )
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ startInBackground: true }))
    // The person moves on to F8 before the backend answers.
    dialogs.showDeleteConfirmation(deleteDialogProps())

    refuse(Object.assign(new Error('inside'), { type: 'destination_inside_source', path: '/src' }))
    await settle()

    expect(dialogs.showTransferErrorDialog).toBe(false)
    expect(dialogs.showDeleteDialog).toBe(true)

    dialogs.handleDeleteCancel()
    await settle()

    expect(dialogs.showTransferErrorDialog).toBe(true)
  })

  it('opens the error dialog, and its Retry starts in the background again', async () => {
    const refusal = Object.assign(new Error('inside'), { type: 'destination_inside_source', path: '/src' })
    vi.mocked(copyBetweenVolumes).mockImplementationOnce(() => Promise.reject(refusal))

    const { dialogs } = await startCopyInBackground()

    expect(dialogs.showTransferErrorDialog).toBe(true)
    expect(dialogs.transferErrorProps?.retry?.startInBackground).toBe(true)

    dialogs.handleTransferErrorRetry()
    await settle()

    expect(copyBetweenVolumes).toHaveBeenCalledTimes(2)
    expect(dialogs.showTransferErrorDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})

describe('an archive password, for a job with no dialog', () => {
  it('raises the prompt, and the submit re-dispatches in the background with a fresh scan', async () => {
    const { dialogs } = await startCopyInBackground()

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(dialogs.showUnlockDialog).toBe(true)
    expect(dialogs.showTransferProgressDialog).toBe(false)

    // A re-dispatch is a new operation with a new id, as the backend mints one
    // per start. Reusing `op-1` would hand its session op-1's ending again.
    vi.mocked(copyBetweenVolumes).mockResolvedValueOnce({ operationId: 'op-2', operationType: 'copy' })
    dialogs.handleUnlockSubmit({ password: 'hunter2', remember: false })
    await settle()

    expect(copyBetweenVolumes).toHaveBeenCalledTimes(2)
    expect(vi.mocked(copyBetweenVolumes).mock.calls[1]?.[4]).toEqual(expect.objectContaining({ previewId: null }))
    expect(dialogs.showUnlockDialog).toBe(false)
    expect(dialogs.showTransferProgressDialog).toBe(false)
    expect(dialogs.transferProgressProps).toBeNull()
  })

  // The job is over by then, and its retry brings a toast of its own.
  it('takes the stopped job’s “Sent to the background” down', async () => {
    await startCopyInBackground()
    const handoffUp = () => getToasts().some((toast) => toast.id === queueHandoffToastId('op-1'))
    expect(handoffUp()).toBe(true)

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(handoffUp()).toBe(false)
  })

  describe('whose keys it gets', () => {
    let stopPresses: () => void
    const START = 1_000_000

    beforeEach(() => {
      vi.spyOn(Date, 'now').mockReturnValue(START)
      stopPresses = startOwnPressWatch()
      press('Enter')
    })
    afterEach(() => {
      stopPresses()
      vi.mocked(Date.now).mockRestore()
    })

    function press(key: string): void {
      document.body.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
    }

    async function askForPassword(): Promise<void> {
      listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
      await settle()
    }

    it('says the person asked for it, right after their own Enter', async () => {
      const { dialogs } = await startCopyInBackground()
      vi.mocked(Date.now).mockReturnValue(START + OWN_PRESS_MS)
      await askForPassword()
      expect(dialogs.unlockProps?.arrival).toBe('ownPress')
    })

    it.each([
      [
        'it comes later',
        () => {
          vi.mocked(Date.now).mockReturnValue(START + OWN_PRESS_MS + 1)
        },
      ],
      [
        'they typed since',
        () => {
          press('j')
        },
      ],
      [
        'they pressed Enter somewhere else since',
        () => {
          press('Enter')
        },
      ],
    ])('says it came by itself when %s', async (_when, meanwhile) => {
      const { dialogs } = await startCopyInBackground()
      meanwhile()
      await askForPassword()
      expect(dialogs.unlockProps?.arrival).toBe('byItself')
    })

    it('says it came by itself when an agent started the job, whatever the person last pressed', async () => {
      const { dialogs } = makeState()
      dialogs.showTransfer({ ...transferDialogProps(), initiator: 'agent' })
      dialogs.handleTransferConfirm(confirmPayload({ startInBackground: true }))
      await settle()
      await askForPassword()
      expect(dialogs.unlockProps?.arrival).toBe('byItself')
    })

    it('leaves a prompt from the progress dialog, or a listing, as it was', () => {
      const { dialogs } = makeState()
      dialogs.showUnlockForBrowse({
        volumeId: 'root',
        path: '/Users/me/other.zip',
        container: 'archive',
        wrongAttempt: false,
        retry: vi.fn(),
      })
      expect(dialogs.unlockProps?.arrival).toBeUndefined()
    })
  })

  it('holds the prompt while a foreground operation has the slot, says so, and asks once it ends', async () => {
    const { dialogs } = await startCopyInBackground()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(confirmPayload({ destination: '/Users/me/other' }))
    const foreground = dialogs.transferProgressProps

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(dialogs.showUnlockDialog).toBe(false)
    expect(dialogs.transferProgressProps).toBe(foreground)
    expect(addToast).toHaveBeenCalledWith(
      '“secret.zip” needs its password. You’ll be asked as soon as the open dialog closes.',
      expect.objectContaining({ level: 'info' }),
    )

    dialogs.handleTransferComplete({
      filesProcessed: 1,
      filesSkipped: 0,
      bytesProcessed: 1,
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
    })
    await settle()

    expect(dialogs.showUnlockDialog).toBe(true)
    expect(dialogs.unlockProps?.path).toBe('/Users/me/secret.zip')
  })

  it('leaves the selection the person made since alone when the prompt is cancelled', async () => {
    const { dialogs, left } = await startCopyInBackground()
    // Dropped once, at the background start, like a Queue press.
    // oxlint-disable-next-line typescript/unbound-method -- vitest mock, no `this` binding
    expect(left.clearSelection).toHaveBeenCalledOnce()

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()
    dialogs.handleUnlockCancel()
    await settle()

    // oxlint-disable-next-line typescript/unbound-method -- vitest mock, no `this` binding
    expect(left.clearSelection).toHaveBeenCalledOnce()
    expect(dialogs.transferProgressProps).toBeNull()
  })

  it('never stacks the prompt over a setup dialog the person opened meanwhile', async () => {
    const { dialogs, onRefocus } = await startCopyInBackground()
    dialogs.showTransfer(transferDialogProps())
    onRefocus.mockClear()

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(dialogs.showUnlockDialog).toBe(false)
    expect(dialogs.showTransferDialog).toBe(true)
    expect(onRefocus).not.toHaveBeenCalled()

    dialogs.handleTransferCancel()
    await settle()

    expect(dialogs.showUnlockDialog).toBe(true)
  })

  it.each([
    ['the Show view reports first', false],
    ['the background watch hears it first', true],
  ])(
    'asks with the prompt, not an error dialog, when the job is being watched through Show (%s)',
    async (_, watchFirst) => {
      const { dialogs } = await startCopyInBackground()
      dialogs.foregroundOperation({
        operationId: 'op-1',
        operationType: 'copy',
        sourcePath: SOURCE_FOLDER,
        destinationPath: '/Users/me/backup',
        reverses: null,
        zipEdit: null,
      })
      expect(dialogs.showTransferProgressDialog).toBe(true)
      // What the adopted view does as it mounts.
      setForegroundOperationId('op-1')

      listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
      if (watchFirst) flushSync()
      // The adopted view reports the same stop through its own outcome callback.
      dialogs.handleAdoptedError(needsPassword, null)
      await settle()

      expect(dialogs.showUnlockDialog).toBe(true)
      expect(dialogs.showTransferErrorDialog).toBe(false)
      expect(dialogs.showTransferProgressDialog).toBe(false)
    },
  )

  it('leaves a browse password prompt that is already up alone', async () => {
    const { dialogs } = await startCopyInBackground()
    const retry = vi.fn()
    dialogs.showUnlockForBrowse({
      volumeId: 'root',
      path: '/Users/me/other.zip',
      container: 'archive',
      wrongAttempt: false,
      retry,
    })

    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(dialogs.unlockProps?.path).toBe('/Users/me/other.zip')
    expect(dialogs.transferProgressProps).toBeNull()

    // Once that prompt is answered, the held one asks.
    dialogs.handleUnlockCancel()
    await settle()

    expect(dialogs.unlockProps?.path).toBe('/Users/me/secret.zip')
  })

  it('restarts a permanent delete sent off with Queue in the progress dialog, never out of sight', async () => {
    const { dialogs } = makeState()
    dialogs.startTransferProgress({
      initiator: 'user',
      operationType: 'delete',
      sourcePaths: [`${SOURCE_FOLDER}/a.jpg`],
      sourceFolderPath: SOURCE_FOLDER,
      sourcePaneSide: 'left',
      previewId: 'preview-1',
      sourceVolumeId: 'root',
      duplicateFollowUp: 'nothing',
    })

    dialogs.handleTransferQueue('op-1')
    listeners.error?.({ operationId: 'op-1', operationType: 'delete', error: needsPassword, progressAtStop: null })
    await settle()
    dialogs.handleUnlockSubmit({ password: 'hunter2', remember: false })
    await settle()

    expect(deleteFiles).not.toHaveBeenCalled()
    expect(dialogs.showTransferProgressDialog).toBe(true)
    expect(dialogs.transferProgressProps?.startInBackground).toBeUndefined()
  })

  it('reaches a job sent to the background from the progress dialog, too', async () => {
    const { dialogs } = makeState()
    dialogs.showTransfer(transferDialogProps())
    dialogs.handleTransferConfirm(confirmPayload())

    dialogs.handleTransferQueue('op-1')
    expect(dialogs.transferProgressProps).toBeNull()
    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()

    expect(dialogs.showUnlockDialog).toBe(true)

    dialogs.handleUnlockSubmit({ password: 'hunter2', remember: false })
    await settle()

    // It lives in the background now, so it starts there again.
    expect(copyBetweenVolumes).toHaveBeenCalledOnce()
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })
})
