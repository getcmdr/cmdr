/** Files on a server or a phone: ⌘C and ⌘X there, and ⌘V of them anywhere in Cmdr. */

import type { MoveDoubt } from '#lib/tauri-commands/index.js'
import { describe, it, expect, beforeEach } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import type { ClipboardFilesError } from '#lib/ipc/bindings.js'
import {
  REMOTE_PANES,
  addToastSpy,
  buildAccess,
  buildDialogs,
  buildPaneRef,
  checkHomeFolderGuardSpy,
  copyPathsToClipboardSpy,
  copyRemotePathsToClipboardSpy,
  createClipboardOperations,
  cutPathsToClipboardSpy,
  cutRemotePathsToClipboardSpy,
  dialogsStub,
  failure,
  getSelectionSnapshotSpy,
  getSnapshotSpy,
  logErrorSpy,
  pasteClipboardContentAsFileSpy,
  readClipboardFilesSpy,
  resolvePathVolumeSpy,
  resolveSnapshotPathsSpy,
  storedSpellingsSpy,
  volumeStore,
} from './test-clipboard-operations-harness'
import { createPendingPressKeys } from './pending-press-keys'
import { skippedTransferConfirmation } from '../dialogs/confirmation-skip'

beforeEach(() => {
  copyRemotePathsToClipboardSpy.mockImplementation((_id, paths) => Promise.resolve(paths.length))
  cutRemotePathsToClipboardSpy.mockImplementation((_id, paths) => Promise.resolve(paths.length))
})

describe.each(REMOTE_PANES)('a $kind pane', ({ kind, id, root, category }) => {
  const paths = [`${root}/inbox/a.jpg`, `${root}/inbox/b`]

  function paneThere() {
    volumeStore.list = [{ id, name: 'photos', path: root, fsType: kind, category } as unknown as VolumeInfo]
    return buildAccess({ volumeId: id, path: `${root}/inbox` })
  }

  it('puts a copy and a cut on the clipboard by volume, and says they paste within Cmdr', async () => {
    getSelectionSnapshotSpy.mockResolvedValue({ paths, fileCount: 1, folderCount: 1 })
    const ops = createClipboardOperations(paneThere(), buildDialogs())

    await ops.copyToClipboard()
    await ops.cutToClipboard()

    expect(copyRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith(id, paths)
    expect(cutRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith(id, paths)
    // ❌ Never the local commands, which would put a file URL to nowhere there.
    expect(copyPathsToClipboardSpy).not.toHaveBeenCalled()
    expect(cutPathsToClipboardSpy).not.toHaveBeenCalled()
    expect(addToastSpy.mock.calls).toEqual([
      ['Copied 2 items. You can paste them within Cmdr only.', { level: 'info', id: 'clipboard-copy' }],
      ['2 items ready to move. Paste within Cmdr to complete.', { level: 'info', id: 'clipboard-copy' }],
    ])
  })

  function onClipboard({ isCut, moveDoubt = null }: { isCut: boolean; moveDoubt?: MoveDoubt | null }) {
    readClipboardFilesSpy.mockResolvedValue({
      paths,
      isCut,
      isDirectory: [null, null],
      remoteSource: { volumeId: id, moveDoubt },
    })
  }

  function pasteLocally(forceMove = false) {
    const access = buildAccess({ focusedPane: 'left', volumeId: 'root', path: '/Users/test_user_1/Downloads' })
    return createClipboardOperations(access, buildDialogs()).pasteFromClipboard(forceMove)
  }

  it.each([
    { what: 'a copy', isCut: false, forceMove: false, moveDoubt: null, operationType: 'copy' },
    {
      what: 'a copy of an earlier run',
      isCut: false,
      forceMove: false,
      moveDoubt: 'earlierRun' as const,
      operationType: 'copy',
    },
    { what: 'a cut', isCut: true, forceMove: false, moveDoubt: null, operationType: 'move' },
    { what: 'a copy with "move here"', isCut: false, forceMove: true, moveDoubt: null, operationType: 'move' },
  ])('pastes $what as F5 and F6 transfer it', async ({ isCut, forceMove, moveDoubt, operationType }) => {
    onClipboard({ isCut, moveDoubt })

    await pasteLocally(forceMove)

    expect(dialogsStub.showTransfer).not.toHaveBeenCalled()
    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    const props = dialogsStub.startTransferProgress.mock.calls[0][0]
    expect(props).toMatchObject({
      operationType,
      sourcePaths: paths,
      sourceVolumeId: id,
      destinationPath: '/Users/test_user_1/Downloads',
      destVolumeId: 'root',
      initiator: 'user',
    })
    // No policy of its own, so each clash asks, as F5's "Ask for each" does.
    expect(props.conflictResolution).toBeUndefined()
    // The volume came with the entry: nothing guesses it, and its paths are its own spelling already.
    expect(resolvePathVolumeSpy).not.toHaveBeenCalled()
    expect(storedSpellingsSpy).not.toHaveBeenCalled()
  })

  it.each([
    { what: 'a cut', isCut: true, forceMove: false, moveDoubt: 'earlierRun' as const },
    { what: 'a cut a move stopped halfway', isCut: true, forceMove: false, moveDoubt: 'lastMoveUnclear' as const },
    { what: 'a copy with "move here"', isCut: false, forceMove: true, moveDoubt: 'notLatest' as const },
  ])('asks before moving $what, and says why', async ({ isCut, forceMove, moveDoubt }) => {
    onClipboard({ isCut, moveDoubt })

    await pasteLocally(forceMove)

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    expect(dialogsStub.showTransfer).toHaveBeenCalledTimes(1)
    const props = dialogsStub.showTransfer.mock.calls[0][0]
    expect(props).toMatchObject({
      operationType: 'move',
      sourcePaths: paths,
      sourceFolderPath: `${root}/inbox`,
      sourceVolumeId: id,
      destinationPath: '/Users/test_user_1/Downloads',
      destVolumeId: 'root',
      currentVolumeId: 'root',
      direction: 'left',
      doubt: moveDoubt,
      // Nobody asked the server which of them are folders, so nothing counts them as files.
      fileCount: 0,
      folderCount: 0,
    })
    // With confirmations skipped too: nobody has seen what this moves.
    expect(skippedTransferConfirmation(props, [])).toBeNull()
  })
})

describe('where a move that asks says the files are', () => {
  /** What the dialog's "From" says for a cut of `file` on `kind`'s volume, or in its root. */
  async function saysFrom(kind: string, folder: string, name = 'photos'): Promise<string | undefined> {
    const pane = REMOTE_PANES.find((one) => one.kind === kind)
    if (!pane) throw new Error(`no ${kind}`)
    const volume = { id: pane.id, name, path: pane.root, fsType: kind, category: pane.category }
    readClipboardFilesSpy.mockResolvedValue({
      paths: [`${pane.root}${folder}/a.jpg`],
      isCut: true,
      remoteSource: { volumeId: pane.id, moveDoubt: 'earlierRun' },
    })
    await createClipboardOperations(buildAccess({ volumes: [volume] }), buildDialogs()).pasteFromClipboard(false)
    const props = dialogsStub.showTransfer.mock.calls[0][0]
    // What the move works with stays the real path.
    expect(props.sourceFolderPath).toBe(`${pane.root}${folder}`)
    return props.sourceDisplay
  }

  it.each(REMOTE_PANES)('names the $kind volume as the app does, then the folder', async ({ kind }) => {
    expect(await saysFrom(kind, '/DCIM/Cut', 'Virtual Pixel 9')).toBe('Virtual Pixel 9, DCIM/Cut')
  })

  it.each(REMOTE_PANES)('names the $kind volume alone at its root', async ({ kind }) => {
    expect(await saysFrom(kind, '', 'Virtual Pixel 9')).toBe('Virtual Pixel 9')
  })
})

describe('a move this run did not write', () => {
  const cut = {
    paths: ['sftp://test_user_1@testnas.local:22/a.jpg'],
    isCut: true,
    remoteSource: { volumeId: 'sftp-nas-22-test_user_1', moveDoubt: 'earlierRun' as const },
  }

  it('is not confirmed by an Enter pressed before its dialog was there', async () => {
    const keys = createPendingPressKeys()
    readClipboardFilesSpy.mockImplementation(() => {
      keys.hold(new KeyboardEvent('keydown', { key: 'Enter' }))
      return Promise.resolve(cut)
    })

    await createClipboardOperations(buildAccess(), buildDialogs(), keys).pasteFromClipboard(false)

    expect(dialogsStub.showTransfer).toHaveBeenCalledTimes(1)
    expect(dialogsStub.showTransfer.mock.calls[0][0]).not.toHaveProperty('queuedKey')
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('does nothing into the folder the files are already in', async () => {
    readClipboardFilesSpy.mockResolvedValue(cut)
    const access = buildAccess({ volumeId: cut.remoteSource.volumeId, path: 'sftp://test_user_1@testnas.local:22' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(checkHomeFolderGuardSpy).not.toHaveBeenCalled()
    expect(dialogsStub.showTransfer).not.toHaveBeenCalled()
  })
})

describe('a phone over MTP, whose rows read like local paths', () => {
  const phone = REMOTE_PANES.find((pane) => pane.kind === 'mtp') ?? REMOTE_PANES[0]
  const paneAt = (path: string) => {
    volumeStore.list = [
      {
        id: phone.id,
        name: 'Pixel',
        path: phone.root,
        fsType: 'mtp',
        category: phone.category,
      } as unknown as VolumeInfo,
    ]
    return buildAccess({ volumeId: phone.id, path })
  }

  it('never puts this computer’s `/Documents` on the clipboard for the phone’s', async () => {
    const paths = ['/Documents', '/DCIM/a.jpg']
    getSelectionSnapshotSpy.mockResolvedValue({ paths, fileCount: 1, folderCount: 1 })
    const ops = createClipboardOperations(paneAt(phone.root), buildDialogs())

    await ops.copyToClipboard()
    await ops.cutToClipboard()

    expect(copyRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith(phone.id, paths)
    expect(cutRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith(phone.id, paths)
    expect(copyPathsToClipboardSpy).not.toHaveBeenCalled()
    expect(cutPathsToClipboardSpy).not.toHaveBeenCalled()
  })

  it.each([
    { what: 'a folder Enter landed on', path: '/Documents', file: '/Documents/a.txt', starts: false },
    { what: 'the storage itself', path: phone.root, file: '/a.txt', starts: false },
    { what: 'another folder', path: '/Music', file: '/Documents/a.txt', starts: true },
  ])('a cut pasted into $what', async ({ path, file, starts }) => {
    readClipboardFilesSpy.mockResolvedValue({
      paths: [`${phone.root}${file}`],
      isCut: true,
      remoteSource: { volumeId: phone.id, moveDoubt: null },
    })

    await createClipboardOperations(paneAt(path), buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(starts ? 1 : 0)
  })

  it('moves a cut into this computer’s folder of the same name', async () => {
    readClipboardFilesSpy.mockResolvedValue({
      paths: [`${phone.root}/Documents/a.txt`],
      isCut: true,
      remoteSource: { volumeId: phone.id, moveDoubt: null },
    })

    await createClipboardOperations(buildAccess({ path: '/Documents' }), buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
  })
})

it('puts files of a share kept inside Cmdr there too, told apart by their path', async () => {
  // `network.smbInAppOnly`: an ordinary `smb` volume with no macOS mount behind it.
  const id = 'smb-testnas-share'
  volumeStore.list = [{ id, fsType: 'smbfs', category: 'network' } as unknown as VolumeInfo]
  const paths = ['smb-in-app://testnas.local:445/share/a.txt']
  getSelectionSnapshotSpy.mockResolvedValue({ paths, fileCount: 1, folderCount: 0 })
  const access = buildAccess({ volumeId: id, path: 'smb-in-app://testnas.local:445/share' })

  await createClipboardOperations(access, buildDialogs()).copyToClipboard()

  expect(copyRemotePathsToClipboardSpy).toHaveBeenCalledWith(id, paths)
  expect(addToastSpy).toHaveBeenCalledWith('Copied 1 item. You can paste it within Cmdr only.', expect.anything())
})

describe('search results on a server or a phone', () => {
  const access = () =>
    buildAccess({ paneRef: buildPaneRef({ currentPath: 'search-results://sr-1' }), volumeId: 'search-results' })

  it('go on the clipboard by the volume their search covered', async () => {
    const paths = ['mtp://0-5/65537/DCIM/a.jpg']
    resolveSnapshotPathsSpy.mockReturnValue(paths)
    getSnapshotSpy.mockReturnValue({ volumeId: 'mtp-0-5:65537' })
    const ops = createClipboardOperations(access(), buildDialogs())

    await ops.copyToClipboard()
    await ops.cutToClipboard()

    expect(copyRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith('mtp-0-5:65537', paths)
    expect(cutRemotePathsToClipboardSpy).toHaveBeenCalledExactlyOnceWith('mtp-0-5:65537', paths)
  })

  it('say the phone is gone once it was unplugged under them', async () => {
    resolveSnapshotPathsSpy.mockReturnValue(['mtp://0-5/65537/DCIM/a.jpg'])
    getSnapshotSpy.mockReturnValue({ volumeId: 'mtp-0-5:65537' })
    copyRemotePathsToClipboardSpy.mockRejectedValue(await failure({ type: 'sourceNotConnected', name: null }))

    await createClipboardOperations(access(), buildDialogs()).copyToClipboard()

    expect(addToastSpy).toHaveBeenCalledExactlyOnceWith(
      'The server or device these files are on isn’t connected. Connect it, then try again.',
      expect.objectContaining({ level: 'warn' }),
    )
  })

  it('never put one scheme path among local ones on the clipboard as files', async () => {
    resolveSnapshotPathsSpy.mockReturnValue(['/Users/test_user_1/a.txt', 'adb://serial/sdcard/b.jpg'])

    await createClipboardOperations(access(), buildDialogs()).copyToClipboard()

    expect(copyPathsToClipboardSpy).not.toHaveBeenCalled()
  })
})

describe('a paste that can’t be done says why, and starts nothing', () => {
  const REFUSALS: { error: ClipboardFilesError; words: string }[] = [
    {
      error: { type: 'sourceNotConnected', name: 'photos' },
      words: '“photos” isn’t connected. Open it in a pane, then try again.',
    },
    {
      error: { type: 'sourceNotConnected', name: null },
      words: 'The server or device these files are on isn’t connected. Connect it, then try again.',
    },
    {
      error: { type: 'unreadableEntry' },
      words: 'Cmdr can’t read the files on the clipboard, so nothing was pasted. Copy them again, then paste.',
    },
    {
      error: { type: 'tooMany' },
      words: 'That’s too many items for the clipboard. Take fewer at a time, or the folder they’re in.',
    },
  ]

  it.each(REFUSALS)('$error.type ($error.name)', async ({ error, words }) => {
    readClipboardFilesSpy.mockRejectedValue(await failure(error))

    await createClipboardOperations(buildAccess(), buildDialogs()).pasteFromClipboard(false)

    expect(addToastSpy).toHaveBeenCalledExactlyOnceWith(words, expect.objectContaining({ level: 'warn' }))
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    expect(dialogsStub.showTransfer).not.toHaveBeenCalled()
    // ❌ Nor a file made of the names beside the entry.
    expect(pasteClipboardContentAsFileSpy).not.toHaveBeenCalled()
    expect(logErrorSpy).not.toHaveBeenCalled()
  })
})
