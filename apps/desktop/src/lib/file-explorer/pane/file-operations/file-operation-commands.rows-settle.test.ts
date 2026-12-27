import { describe, it, expect, vi, beforeEach } from 'vitest'

// The F5/F6 wait for settled source rows, and the Enter or Escape typed during it
// (`pending-press-keys.ts`). Stubs and fixtures are shared with `file-operation-commands.test.ts`
// through `file-operation-commands.test-harness.ts`, which each factory below reaches by a
// lazy `await import`.
vi.mock('#lib/tauri-commands/index.js', async () => {
  const { spies } = await import('./file-operation-commands.test-harness')
  return {
    DEFAULT_VOLUME_ID: 'root',
    getFileAt: spies.getFileAt,
    trashRoutingForPaths: spies.trashRoutingForPaths,
    checkHomeFolderGuard: spies.checkHomeFolderGuard,
  }
})

vi.mock('#lib/ui/toast/index.js', async () => ({
  addToast: (await import('./file-operation-commands.test-harness')).spies.addToast,
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

vi.mock('./transfer-operations', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./transfer-operations')>()
  const { spies } = await import('./file-operation-commands.test-harness')
  return {
    ...actual,
    buildTransferPropsFromSelection: spies.buildTransferPropsFromSelection,
    buildTransferPropsFromCursor: spies.buildTransferPropsFromCursor,
  }
})

vi.mock('#lib/logging/logger.js', async () => {
  const { spies } = await import('./file-operation-commands.test-harness')
  return { getAppLogger: () => ({ error: vi.fn(), warn: spies.logWarn, info: spies.logInfo, debug: spies.logDebug }) }
})

import { createFileOperationCommands } from './file-operation-commands'
import { createPendingPressKeys, type PendingPressKeys } from './pending-press-keys'
import {
  spies,
  buildAccess,
  buildDialogs,
  buildPaneRef,
  volume,
  type DialogsStub,
} from './file-operation-commands.test-harness'

const {
  buildTransferPropsFromSelection: buildFromSelectionSpy,
  buildTransferPropsFromCursor: buildFromCursorSpy,
  checkHomeFolderGuard: homeGuardSpy,
} = spies

function create(
  access: ReturnType<typeof buildAccess>,
  dialogs: DialogsStub,
  pendingPressKeys: PendingPressKeys = createPendingPressKeys(),
) {
  return createFileOperationCommands(
    access,
    dialogs as unknown as Parameters<typeof createFileOperationCommands>[1],
    pendingPressKeys,
  )
}

beforeEach(() => {
  vi.clearAllMocks()
  homeGuardSpy.mockResolvedValue(null)
})

describe('openTransferDialog while the source rows settle', () => {
  it('opens the dialog once the selected rows settle, rather than dropping the press', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    let ready = false
    let settle: (value: boolean) => void = () => {}
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      isRowStateReady: () => ready,
      whenRowStateReady: () =>
        new Promise<boolean>((resolve) => {
          settle = (value) => {
            ready = value
            resolve(value)
          }
        }),
    })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    const opening = create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })
    await Promise.resolve()
    expect(dialogs.showTransfer).not.toHaveBeenCalled()

    settle(true)
    await opening

    expect(buildFromSelectionSpy).toHaveBeenCalledTimes(1)
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('says so with a toast when the rows never settle in time, never a silent no-op', async () => {
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      isRowStateReady: () => false,
      whenRowStateReady: () => Promise.resolve(false),
      unsettledBy: () => ['asyncWork', 'operation'],
    })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(buildFromSelectionSpy).not.toHaveBeenCalled()
    expect(spies.addToast).toHaveBeenCalledWith(
      'The list here is still updating, so nothing started. Try again in a moment.',
      { level: 'info' },
    )
    // ERR-VC6Q7: five refusals with an idle backend, and the log couldn't say what held the rows.
    expect(spies.logInfo).toHaveBeenCalledWith(expect.stringContaining('{heldBy}'), { heldBy: 'asyncWork, operation' })
  })

  // ERR-MESYQ / ERR-PFSCE: two files a side, nothing changing, and the toast said "still updating".
  it('says the folder never got ready, louder, when nothing that changes the list held the rows', async () => {
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      isRowStateReady: () => false,
      whenRowStateReady: () => Promise.resolve(false),
      unsettledBy: () => ['asyncWork'],
    })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('move', { initiator: 'user' })

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(spies.addToast).toHaveBeenCalledWith(
      'This folder’s list didn’t get ready in time, so nothing started. Open the folder again and retry.',
      expect.objectContaining({ level: 'warn', timeoutMs: 15_000 }),
    )
  })

  it('rebuilds from the new rows when they move while the dialog is being prepared', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    // The view generation moves once between reading the selection and showing the dialog.
    const generations = [0, 1]
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      getViewGeneration: () => generations.shift() ?? 1,
    })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    expect(buildFromSelectionSpy).toHaveBeenCalledTimes(2)
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })
})

describe('openTransferDialog: Enter or Escape pressed while the press waits', () => {
  function key(name: string) {
    return new KeyboardEvent('keydown', { key: name, cancelable: true })
  }

  /** A pane whose selected rows settle only when the returned `settle` runs. */
  function waitingPane() {
    let ready = false
    let settle: (value: boolean) => void = () => {}
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      isRowStateReady: () => ready,
      whenRowStateReady: () =>
        new Promise<boolean>((resolve) => {
          settle = (value) => {
            ready = value
            resolve(value)
          }
        }),
    })
    return {
      paneRef,
      settle: (value: boolean) => {
        settle(value)
      },
    }
  }

  it('hands an Enter pressed during the wait to the dialog, once (ERR-MESYQ: it opened the files)', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'move' })
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()

    const opening = create(access, dialogs, keys).openTransferDialog('move', { initiator: 'user' })
    await Promise.resolve()
    expect(keys.hold(key('Enter'))).toBe(true)
    expect(keys.hold(key('Enter'))).toBe(true)
    settle(true)
    await opening

    expect(dialogs.showTransfer).toHaveBeenCalledWith(expect.objectContaining({ queuedKey: 'Enter' }))
    // The press is over, so Enter belongs to the pane again.
    expect(keys.hold(key('Enter'))).toBe(false)
  })

  it.each(['copy', 'move'] as const)('starts no %s on an Escape, even after an Enter', async (operation) => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: operation })
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()

    const opening = create(access, dialogs, keys).openTransferDialog(operation, { initiator: 'user' })
    await Promise.resolve()
    keys.hold(key('Enter'))
    keys.hold(key('Escape'))
    settle(true)
    await opening

    // "Skip confirmation" starts the operation inside `showTransfer`, so not calling it covers both.
    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(spies.addToast).not.toHaveBeenCalled()
  })

  it('says nothing when the rows never settle for a press an Escape called off', async () => {
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const keys = createPendingPressKeys()

    const opening = create(access, buildDialogs(), keys).openTransferDialog('copy', { initiator: 'user' })
    await Promise.resolve()
    keys.hold(key('Escape'))
    settle(false)
    await opening

    expect(spies.addToast).not.toHaveBeenCalled()
  })

  it('opens for an F5 pressed again after the Escape', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const settles: (() => void)[] = []
    let ready = false
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [3, 4],
      isRowStateReady: () => ready,
      whenRowStateReady: () =>
        new Promise<boolean>((resolve) => {
          settles.push(() => {
            resolve(true)
          })
        }),
    })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()
    const commands = create(access, dialogs, keys)

    const first = commands.openTransferDialog('copy', { initiator: 'user' })
    await Promise.resolve()
    keys.hold(key('Escape'))
    const second = commands.openTransferDialog('copy', { initiator: 'user' })
    ready = true
    for (const settle of settles) settle()
    await Promise.all([first, second])

    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
    const [props] = dialogs.showTransfer.mock.calls[0] as [Record<string, unknown>]
    expect(props.queuedKey).toBeUndefined()
  })

  it('opens with no queued key when nothing was pressed', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs, createPendingPressKeys()).openTransferDialog('copy', { initiator: 'user' })

    const [props] = dialogs.showTransfer.mock.calls[0] as [Record<string, unknown>]
    expect(props.queuedKey).toBeUndefined()
  })

  it('drops the held key when the press is refused, and gives the pane its Enter back', async () => {
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()

    const opening = create(access, dialogs, keys).openTransferDialog('move', { initiator: 'user' })
    await Promise.resolve()
    keys.hold(key('Enter'))
    settle(false)
    await opening

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(keys.hold(key('Enter'))).toBe(false)
  })

  it("drops the held key when the home-folder guard refuses, so it can't answer the alert", async () => {
    buildFromCursorSpy.mockResolvedValue({
      operationType: 'move',
      sourcePaths: ['/Users/me'],
      sourceVolumeId: 'root',
      folderCount: 1,
    })
    homeGuardSpy.mockResolvedValue({ type: 'home_folder', path: '/Users/me', relation: 'isHome', action: 'move' })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()

    const opening = create(access, dialogs, keys).openTransferDialog('move', { initiator: 'user' })
    keys.hold(key('Enter'))
    await opening

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(keys.hold(key('Enter'))).toBe(false)
  })

  it('a selection cleared while its rows settle never turns into the cursor row', async () => {
    buildFromSelectionSpy.mockResolvedValue(null)
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    const opening = create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })
    await Promise.resolve()
    paneRef.getSelectedIndices = () => []
    settle(true)
    await opening

    expect(buildFromCursorSpy).not.toHaveBeenCalled()
    expect(dialogs.showTransfer).not.toHaveBeenCalled()
  })

  it('holds no keys for an agent: its press has nobody at the keyboard behind it', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const keys = createPendingPressKeys()

    const opening = create(access, dialogs, keys).openTransferDialog('copy', { initiator: 'agent', mcpRequestId: 'r1' })
    await Promise.resolve()
    expect(keys.hold(key('Enter'))).toBe(false)
    settle(true)
    await opening
    const [props] = dialogs.showTransfer.mock.calls[0] as [Record<string, unknown>]
    expect(props.queuedKey).toBeUndefined()
  })

  it('hands an F6 pressed during the wait to the one dialog, never opening a second', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const { paneRef, settle } = waitingPane()
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const commands = create(access, dialogs)

    const opening = commands.openTransferDialog('copy', { initiator: 'user' })
    await Promise.resolve()
    const second = commands.openTransferDialog('copy', { initiator: 'user' })
    const third = commands.openTransferDialog('move', { initiator: 'user' })
    settle(true)
    await Promise.all([opening, second, third])

    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
    expect(dialogs.showTransfer).toHaveBeenCalledWith(
      expect.objectContaining({ operationType: 'copy', queuedOperations: ['copy', 'move'] }),
    )
  })
})
