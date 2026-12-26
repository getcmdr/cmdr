/**
 * A confirm in the dialog's Extract mode, end to end through a real `createDialogState` down to the
 * backend command.
 *
 * ❗ The bug these stand against: an extract runs as a `copy` whose one source is the archive FILE, so
 * any re-dispatch that forgets the `extract` facts copies the archive into the destination instead.
 * Every road that starts an operation again is here: the password prompt in the foreground and in the
 * background, Retry from the error dialog, and Retry of a refused background start.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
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
import { copyBetweenVolumes, extractArchive, listOperations } from '#lib/tauri-commands/index.js'
import { startTransferOperation } from '#lib/file-operations/transfer/transfer-dispatch.js'
import { clearAllToasts, getToasts } from '#lib/ui/toast/index.js'
import QueueHandoffToastContent from '#lib/file-operations/queue/QueueHandoffToastContent.svelte'
import { emit } from '@tauri-apps/api/event'
import { setForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import {
  destroyOperationSessions,
  initOperationSessions,
} from '#lib/file-operations/operation-session/window-operation-sessions.svelte.js'
import type { TransferConfirmPayload, TransferProgressPropsData } from './dialog-props'
import type { FilePaneAPI } from '../types'

const FOLDER = '/Users/test/archives'
const ONE = [`${FOLDER}/one.zip`]
const THREE = [`${FOLDER}/one.zip`, `${FOLDER}/two.7z`, `${FOLDER}/three.rar`]

function makeState() {
  const clearSelection = vi.fn()
  const pane = {
    clearSelection,
    selectAll: vi.fn(),
    snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
    clearOperationSnapshot: vi.fn(() => null),
    getListingId: vi.fn(() => 'listing-1'),
    getCurrentPath: vi.fn(() => FOLDER),
    refreshVolumeSpace: vi.fn(() => Promise.resolve()),
  } as unknown as FilePaneAPI
  const onRefocus = vi.fn()
  const dialogs = createDialogState({
    getLeftPaneRef: () => pane,
    getRightPaneRef: () => pane,
    getFocusedPaneRef: () => pane,
    getShowHiddenFiles: () => false,
    getExplorer: () => undefined,
    onRefocus,
    skipsConfirmations: () => true,
    onOpenInEditor: vi.fn(),
  })
  return { dialogs, clearSelection, onRefocus }
}

/** Opens the dialog over the archives plus a text file, and confirms Extract. */
function confirmExtract(archivePaths: string[], over: Partial<TransferConfirmPayload> = {}) {
  const state = makeState()
  state.dialogs.showTransfer({
    initiator: 'user',
    operationType: 'extract',
    sourcePaths: [...archivePaths, `${FOLDER}/notes.txt`],
    extractable: { archives: archivePaths.map((path) => ({ path, name: path.slice(FOLDER.length + 1) })), skipped: 1 },
    destinationPath: '/Users/test/out',
    direction: 'right',
    currentVolumeId: 'root',
    fileCount: archivePaths.length + 1,
    folderCount: 0,
    sourceFolderPath: FOLDER,
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    duplicateFollowUp: 'openRenameEditor',
  })
  // Nothing skips this dialog, whatever "Skip confirmation" says.
  expect(state.dialogs.showTransferDialog).toBe(true)
  state.dialogs.handleTransferConfirm({
    destination: '/Users/test/out',
    volumeId: 'root',
    previewId: null,
    conflictResolution: 'stop',
    operationType: 'copy',
    preKnownConflicts: [],
    extract: { archivePaths, landing: 'ownFolder' },
    ...over,
  })
  return state
}

/** What the progress dialog does on mount, minus the dialog. */
async function mountProgress(props: TransferProgressPropsData | null): Promise<void> {
  if (!props) throw new Error('no operation to start')
  await startTransferOperation({ ...props })
}

const extracted = (): string[] => vi.mocked(extractArchive).mock.calls.map(([, archivePath]) => archivePath)

const needsPassword: WriteOperationError = {
  type: 'archive_needs_password',
  path: ONE[0],
  container: 'archive',
  wrongAttempt: false,
}
const completed = (operationId: string, filesProcessed: number): WriteCompleteEvent => ({
  operationId,
  operationType: 'copy',
  filesProcessed,
  filesSkipped: 0,
  bytesProcessed: 0,
})
const refusal = (type: WriteOperationError['type']) => Object.assign(new Error('refused'), { type, path: '/x' })

let minted = 0
beforeEach(async () => {
  vi.clearAllMocks()
  clearAllToasts()
  listeners.error = null
  minted = 0
  vi.mocked(extractArchive).mockImplementation(() =>
    Promise.resolve({ operationId: `op-${String(++minted)}`, operationType: 'copy' }),
  )
  vi.mocked(listOperations).mockResolvedValue([1, 2, 3, 4].map((n) => snapshot(`op-${String(n)}`, 'running')))
  await initOperationSessions()
})

afterEach(() => {
  // The one thing no case may ever do.
  expect(copyBetweenVolumes).not.toHaveBeenCalled()
  destroyOperationSessions()
  setForegroundOperationId(null)
})

describe('one archive', () => {
  it('opens the progress dialog as a copy that names the archive to extract', async () => {
    const { dialogs } = confirmExtract(ONE)
    expect(dialogs.showTransferProgressDialog).toBe(true)
    expect(dialogs.transferProgressProps).toMatchObject({
      operationType: 'copy',
      sourcePaths: ONE,
      extract: { archivePath: ONE[0], landing: 'ownFolder' },
      previewId: null,
      preKnownConflicts: [],
      // Extracting beside the archive isn't a duplicate of it to rename.
      duplicateFollowUp: 'nothing',
    })
    await mountProgress(dialogs.transferProgressProps)
    expect(extractArchive).toHaveBeenCalledExactlyOnceWith(
      'root',
      ONE[0],
      'root',
      '/Users/test/out',
      'ownFolder',
      expect.objectContaining({ previewId: null, conflictResolution: 'stop' }),
      'user',
    )
  })

  it('goes to the background on F2, with the toast any copy gets', async () => {
    const { dialogs } = confirmExtract(ONE, { startInBackground: true })
    await settle()
    expect(dialogs.showTransferProgressDialog).toBe(false)
    expect(extracted()).toEqual(ONE)
    expect(getToasts().map((toast) => toast.props)).toEqual([
      expect.objectContaining({ message: 'Sent to the background.' }),
    ])
  })
})

describe('starting an extract again', () => {
  it('extracts after the password prompt in the foreground', async () => {
    const { dialogs } = confirmExtract(ONE)
    await mountProgress(dialogs.transferProgressProps)
    dialogs.handleTransferError(needsPassword, null)
    dialogs.handleUnlockSubmit({ password: 'test-password', remember: false })
    await vi.waitFor(() => {
      expect(dialogs.showTransferProgressDialog).toBe(true)
    })
    await mountProgress(dialogs.transferProgressProps)
    expect(extracted()).toEqual([ONE[0], ONE[0]])
  })

  it('extracts after the password prompt in the background', async () => {
    const { dialogs } = confirmExtract(ONE, { startInBackground: true })
    await settle()
    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()
    expect(dialogs.showUnlockDialog).toBe(true)
    dialogs.handleUnlockSubmit({ password: 'test-password', remember: false })
    await settle()
    expect(extracted()).toEqual([ONE[0], ONE[0]])
  })

  it('extracts after a password prompt for an operation the Queue button sent to the background', async () => {
    const { dialogs } = confirmExtract(ONE)
    await mountProgress(dialogs.transferProgressProps)
    dialogs.handleTransferQueue('op-1')
    listeners.error?.({ operationId: 'op-1', operationType: 'copy', error: needsPassword, progressAtStop: null })
    await settle()
    dialogs.handleUnlockSubmit({ password: 'test-password', remember: false })
    await settle()
    expect(extracted()).toEqual([ONE[0], ONE[0]])
  })

  it('extracts on Retry from the error dialog', async () => {
    const { dialogs } = confirmExtract(ONE)
    await mountProgress(dialogs.transferProgressProps)
    dialogs.handleTransferError({ type: 'io_error', path: ONE[0], message: 'stopped' }, null)
    expect(dialogs.showTransferErrorDialog).toBe(true)
    dialogs.handleTransferErrorRetry()
    await mountProgress(dialogs.transferProgressProps)
    expect(extracted()).toEqual([ONE[0], ONE[0]])
  })

  it('extracts on Retry of a refused background start', async () => {
    vi.mocked(extractArchive).mockRejectedValueOnce(refusal('destination_inside_source'))
    const { dialogs } = confirmExtract(ONE, { startInBackground: true })
    await settle()
    expect(dialogs.showTransferErrorDialog).toBe(true)
    dialogs.handleTransferErrorRetry()
    await settle()
    expect(extracted()).toEqual([ONE[0], ONE[0]])
  })
})

describe('several archives', () => {
  it('starts them one after the other in the picked order, with no progress dialog and one toast', async () => {
    const finish: Array<() => void> = []
    vi.mocked(extractArchive).mockImplementation(
      () =>
        new Promise((resolve) => {
          finish.push(() => {
            resolve({ operationId: `op-${String(++minted)}`, operationType: 'copy' })
          })
        }),
    )
    const { dialogs, clearSelection, onRefocus } = confirmExtract(THREE)
    expect(dialogs.showTransferProgressDialog).toBe(false)
    expect(onRefocus).toHaveBeenCalled()

    for (let started = 1; started <= 3; started++) {
      await settle()
      expect(extracted()).toEqual(THREE.slice(0, started))
      // Dropped with the first start: what's selected while the slow ones go on was picked since.
      expect(clearSelection).toHaveBeenCalledTimes(started === 1 ? 0 : 1)
      expect(getToasts()).toHaveLength(0)
      finish[started - 1]()
    }
    await settle()

    expect(clearSelection).toHaveBeenCalledOnce()
    const toasts = getToasts()
    expect(toasts).toHaveLength(1)
    expect(toasts[0].content).toBe(QueueHandoffToastContent)
    expect(toasts[0].props).toEqual({ message: 'Sent 3 archives to the background.' })
  })

  it('goes on past a refused one, and names it once with the reason', async () => {
    vi.mocked(extractArchive)
      .mockResolvedValueOnce({ operationId: 'op-1', operationType: 'copy' })
      .mockRejectedValueOnce(refusal('destination_inside_source'))
      .mockResolvedValueOnce({ operationId: 'op-2', operationType: 'copy' })
    const { dialogs } = confirmExtract(THREE)
    await settle()

    expect(extracted()).toEqual(THREE)
    expect(dialogs.showTransferErrorDialog).toBe(false)
    const texts = getToasts().flatMap((toast) => (typeof toast.content === 'string' ? [toast.content] : []))
    expect(texts).toHaveLength(1)
    const [headline, name, reason] = texts[0].split('\n')
    expect(headline).toBe('1 archive couldn’t start extracting:')
    expect(name).toBe('two.7z')
    expect(reason).toBeTruthy()
  })

  it('names several refused with different reasons, and gives none', async () => {
    vi.mocked(extractArchive)
      .mockRejectedValueOnce(refusal('destination_inside_source'))
      .mockRejectedValueOnce(refusal('source_not_found'))
      .mockRejectedValueOnce(refusal('source_not_found'))
    const { clearSelection } = confirmExtract(THREE)
    await settle()
    expect(getToasts().map((toast) => toast.content)).toEqual([
      '3 archives couldn’t start extracting:\none.zip\ntwo.7z\nthree.rar',
    ])
    // Nothing started, so the picked rows stay picked.
    expect(clearSelection).not.toHaveBeenCalled()
  })

  it('extracts the one that wanted a password again, after the prompt', async () => {
    const { dialogs } = confirmExtract(THREE)
    await settle()
    listeners.error?.({
      operationId: 'op-2',
      operationType: 'copy',
      error: { ...needsPassword, path: THREE[1] },
      progressAtStop: null,
    })
    await settle()
    expect(dialogs.unlockProps?.path).toBe(THREE[1])
    dialogs.handleUnlockSubmit({ password: 'test-password', remember: false })
    await settle()
    expect(extracted()).toEqual([...THREE, THREE[1]])
    expect(dialogs.showTransferProgressDialog).toBe(false)
  })

  it('asks for the password of one refused for want of it, rather than calling it refused', async () => {
    vi.mocked(extractArchive).mockRejectedValueOnce(Object.assign(new Error('refused'), { ...needsPassword }))
    const { dialogs } = confirmExtract(THREE)
    await settle()
    expect(dialogs.showUnlockDialog).toBe(true)
    expect(getToasts()).toHaveLength(1)
  })

  it('says so when one that ran in the background landed nothing, and stays quiet about the rest', async () => {
    confirmExtract(THREE)
    await settle()
    clearAllToasts()
    listeners.complete?.(completed('op-1', 3))
    listeners.complete?.(completed('op-2', 0))
    listeners.complete?.({ ...completed('op-3', 0), nothingLeft: true })
    await settle()
    expect(getToasts().map((toast) => toast.content)).toEqual(['There were no files to extract from “two.7z”.'])
  })

  it('answers an MCP confirm once, with the first operation that started', async () => {
    vi.mocked(extractArchive).mockRejectedValueOnce(refusal('source_not_found'))
    confirmExtract(THREE, { mcpRequestId: 'req-1' })
    await settle()
    const answers = vi.mocked(emit).mock.calls.filter(([event]) => event === 'mcp-response')
    expect(answers).toEqual([['mcp-response', { requestId: 'req-1', ok: true, operationId: 'op-1' }]])
  })

  it('answers an MCP confirm with the refusal when none started', async () => {
    vi.mocked(extractArchive).mockRejectedValue(refusal('source_not_found'))
    confirmExtract(THREE, { mcpRequestId: 'req-1' })
    await settle()
    const answers = vi.mocked(emit).mock.calls.filter(([event]) => event === 'mcp-response')
    expect(answers).toEqual([['mcp-response', expect.objectContaining({ requestId: 'req-1', ok: false })]])
  })
})
