/** Paste: what the clipboard holds, and where it lands. Into a phone or server pane: `clipboard-operations.paste-remote.test.ts`. */

import { describe, it, expect } from 'vitest'
import type { PaneAccess } from '../pane-access'
import { createPendingPressKeys } from './pending-press-keys'
import {
  addToastSpy,
  buildAccess,
  buildDialogs,
  createClipboardOperations,
  cutPathsToClipboardSpy,
  dialogsStub,
  failure,
  getCommonParentPathSpy,
  getLiveShortcutsSpy,
  getSelectionSnapshotSpy,
  pasteClipboardContentAsFileSpy,
  readClipboardFilesSpy,
  resolvePathVolumeSpy,
  retireNextStepToastSpy,
  storedSpellingsSpy,
} from './test-clipboard-operations-harness'

describe('clipboard refusals a person can act on', () => {
  it('names the clipboard path that names no file for certain, and pastes nothing', async () => {
    readClipboardFilesSpy.mockRejectedValue(await failure({ type: 'unreadablePath', path: 'C:\\x\\a.' }))

    await createClipboardOperations(buildAccess(), buildDialogs()).pasteFromClipboard(false)

    expect(addToastSpy).toHaveBeenCalledWith(
      expect.stringContaining('“C:\\x\\a.”'),
      expect.objectContaining({ level: 'warn', timeoutMs: 15_000 }),
    )
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })
})

describe('the "ready to move" message of a cut', () => {
  async function cutOne() {
    getSelectionSnapshotSpy.mockResolvedValue({ paths: ['/x/a.txt'], fileCount: 1, folderCount: 0 })
    getCommonParentPathSpy.mockReturnValue('/x')
    const operations = createClipboardOperations(buildAccess({ path: '/dest' }), buildDialogs())
    cutPathsToClipboardSpy.mockResolvedValue(1)
    await operations.cutToClipboard()
    return operations
  }

  it.each([
    { what: 'the cut', isCut: true },
    { what: "another app's newer copy", isCut: false },
  ])('goes once $what is pasted', async ({ isCut }) => {
    const operations = await cutOne()
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut })

    await operations.pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(retireNextStepToastSpy).toHaveBeenCalledWith('clipboard-copy')
  })

  it('stays while a paste into its own folder starts nothing', async () => {
    const operations = await cutOne()
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/a.txt'], isCut: true })

    await operations.pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    expect(retireNextStepToastSpy).not.toHaveBeenCalledWith('clipboard-copy')
  })

  it("leaves a later cut's refusal up, which took its place", async () => {
    const operations = await cutOne()
    cutPathsToClipboardSpy.mockRejectedValue(await failure({ type: 'noPlainPath', path: 'C:/x/a.' }))
    await operations.cutToClipboard()
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })

    await operations.pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(retireNextStepToastSpy).not.toHaveBeenCalledWith('clipboard-copy')
  })
})

describe('pasteFromClipboard', () => {
  // Only such a paste goes on from what a stopped one of the same cut brought (`clipboard/cut_paste.rs`).
  it.each([
    { what: 'a cut', isCut: true, forceMove: false, pastesCut: true },
    { what: 'a copy', isCut: false, forceMove: false, pastesCut: false },
    { what: 'a copy with "move here"', isCut: false, forceMove: true, pastesCut: false },
  ])('says whether it pastes a cut: $what', async ({ isCut, forceMove, pastesCut }) => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut })
    getCommonParentPathSpy.mockReturnValue('/x')

    await createClipboardOperations(buildAccess({ path: '/dest' }), buildDialogs()).pasteFromClipboard(forceMove)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ pastesCut })
  })

  it('allows pasting into a zip destination and starts a transfer', async () => {
    // A zip is a writable destination now: ⌘V into it passes the shared guard and
    // starts a transfer (the backend routes it into the archive-edit flow).
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root', path: '/x/foo.zip/inner' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.showAlert).not.toHaveBeenCalled()
    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      operationType: 'copy',
      sourcePaths: ['/x/a.txt'],
      destinationPath: '/x/foo.zip/inner',
      initiator: 'user',
    })
  })

  it('refuses pasting into a read-only destination with the shared "Read-only device" alert', async () => {
    const access = buildAccess({
      volumeId: 'ext-ro',
      volumes: [{ id: 'ext-ro', name: 'Backup', mountIsReadOnly: true }],
    })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.showAlert).toHaveBeenCalledWith(
      'Read-only device',
      '“Backup” is read-only. You can copy files from it, but not to it.',
    )
    // The shared guard fires before reading the clipboard or queueing anything.
    expect(readClipboardFilesSpy).not.toHaveBeenCalled()
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('routes a no-file-URL clipboard to the content-paste fallback with the pane destination', async () => {
    // Empty file-URL result no longer warns directly: it hands off to the
    // paste-content fallback (gated by the setting). The fallback's
    // `onNothingCreated` closure is what replicates today's warn toast.
    readClipboardFilesSpy.mockResolvedValue({ paths: [], isCut: false })
    pasteClipboardContentAsFileSpy.mockResolvedValue(undefined)
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(pasteClipboardContentAsFileSpy).toHaveBeenCalledTimes(1)
    expect(pasteClipboardContentAsFileSpy.mock.calls[0][0]).toMatchObject({ volumeId: 'root', directory: '/dest' })
    // The wired onNothingCreated warns, naming the live copy key.
    getLiveShortcutsSpy.mockImplementation((commandId) => (commandId === 'edit.copy' ? ['Ctrl+C'] : []))
    pasteClipboardContentAsFileSpy.mock.calls[0][0].onNothingCreated()
    expect(addToastSpy).toHaveBeenCalledWith('No files on the clipboard. Copy files first with Ctrl+C.', {
      level: 'warn',
      id: 'clipboard-paste-refused',
    })
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('says the empty-clipboard warning without a key once no key copies files', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: [], isCut: false })
    pasteClipboardContentAsFileSpy.mockResolvedValue(undefined)
    getLiveShortcutsSpy.mockReturnValue([])

    await createClipboardOperations(
      buildAccess({ volumeId: 'root', path: '/dest' }),
      buildDialogs(),
    ).pasteFromClipboard(false)
    pasteClipboardContentAsFileSpy.mock.calls[0][0].onNothingCreated()
    expect(addToastSpy).toHaveBeenCalledWith('No files on the clipboard. Copy files first.', {
      level: 'warn',
      id: 'clipboard-paste-refused',
    })
  })

  it('does NOT run the content fallback when file URLs are present (transfer path owns it)', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(pasteClipboardContentAsFileSpy).not.toHaveBeenCalled()
    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
  })

  it('routes pasteAsMove (forceMove) with no file URLs to the SAME fallback (not a dead key)', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: [], isCut: false })
    pasteClipboardContentAsFileSpy.mockResolvedValue(undefined)
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(true)

    expect(pasteClipboardContentAsFileSpy).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('starts a copy transfer for non-cut clipboard contents without forceMove', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ focusedPane: 'left', volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      operationType: 'copy',
      sourcePaths: ['/x/a.txt'],
      destinationPath: '/dest',
      direction: 'left',
      sourcePaneSide: 'right',
      // Paste is one of the two gestures that end a single-item duplicate in the
      // rename editor. The Duplicate command and drag dispatch the same copy and
      // must answer `nothing` at their own call sites.
      duplicateFollowUp: 'openRenameEditor',
    })
  })

  it('starts a move transfer for cut clipboard contents', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: true })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ focusedPane: 'right', volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      operationType: 'move',
      direction: 'right',
      sourcePaneSide: 'left',
    })
  })

  it('does nothing at all when a move-paste names only items already in the destination', async () => {
    // They are where the move was asked to put them. No dialog, no transfer, no
    // "Moved 0 files" toast, and the clipboard survives so the next paste
    // somewhere that matters still works.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/a.txt', '/dest/sub'], isCut: true })
    getCommonParentPathSpy.mockReturnValue('/dest')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    expect(addToastSpy).not.toHaveBeenCalled()
  })

  it('still dispatches a move-paste when only SOME sources are already in the destination', async () => {
    // The backend leaves the one already there alone and moves the other.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/a.txt', '/x/b.txt'], isCut: true })
    getCommonParentPathSpy.mockReturnValue('/')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ operationType: 'move' })
  })

  it('still dispatches a COPY-paste of items already in the destination, which duplicates them', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/dest')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      operationType: 'copy',
      sourcePaths: ['/dest/a.txt'],
      destinationPath: '/dest',
    })
  })

  it('does nothing for a forceMove paste of items already in the destination either', async () => {
    // ⌘⌥V takes the same fast path: the operation type decides, not how it was asked for.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/dest')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(true)

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('does not mistake a nested source for one already in the destination', async () => {
    // `/dest/sub/a.txt` lives a level down, so the move is real work.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/dest/sub/a.txt'], isCut: true })
    getCommonParentPathSpy.mockReturnValue('/dest/sub')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
  })

  it('forces a move when forceMove is set even for a non-cut clipboard', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(true)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ operationType: 'move' })
  })

  it('threads the file/folder split when every clipboard kind flag is known', async () => {
    readClipboardFilesSpy.mockResolvedValue({
      paths: ['/x/a.txt', '/x/dir1', '/x/dir2'],
      isCut: false,
      isDirectory: [false, true, true],
    })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      fileCount: 1,
      folderCount: 2,
    })
  })

  it('omits the split (composer falls back) when any clipboard kind flag is unknown', async () => {
    readClipboardFilesSpy.mockResolvedValue({
      paths: ['/x/a.txt', '/x/mystery'],
      isCut: false,
      isDirectory: [false, null],
    })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    const props = dialogsStub.startTransferProgress.mock.calls[0][0]
    expect(props.fileCount).toBeUndefined()
    expect(props.folderCount).toBeUndefined()
  })

  it('names the volume the pasted sources really sit on, so Eject stays blocked while the paste reads', async () => {
    // A paste that claims `root` as its source leaves the stick out of the busy
    // set (`compute_busy_volume_ids`), so Eject stays enabled mid-copy, the
    // operation takes root's lane, and the log records the wrong source.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/Volumes/Stick/a.txt', '/Volumes/Stick/b.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/Volumes/Stick')
    const access = buildAccess({
      volumeId: 'root',
      path: '/dest',
      volumes: [
        { id: 'root', name: 'Macintosh HD', path: '/' },
        { id: 'stick', name: 'Stick', path: '/Volumes/Stick' },
      ],
    })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ sourceVolumeId: 'stick' })
    expect(resolvePathVolumeSpy).not.toHaveBeenCalled()
  })

  it('pastes files copied in Finder under the source volume’s own spelling', async () => {
    // Finder spells an accented name the way the macOS kernel mount does
    // (decomposed); a direct SMB connection stores it composed and would miss.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/Volumes/Stick/foto\u0301k.jpg'], isCut: false })
    storedSpellingsSpy.mockResolvedValue(['/Volumes/Stick/fot\u00f3k.jpg'])
    getCommonParentPathSpy.mockReturnValue('/Volumes/Stick')
    const access = buildAccess({
      volumeId: 'root',
      path: '/dest',
      volumes: [
        { id: 'root', name: 'Macintosh HD', path: '/' },
        { id: 'stick', name: 'Stick', path: '/Volumes/Stick' },
      ],
    })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(storedSpellingsSpy).toHaveBeenCalledWith('stick', ['/Volumes/Stick/foto\u0301k.jpg'])
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({
      sourcePaths: ['/Volumes/Stick/fot\u00f3k.jpg'],
    })
  })

  it('asks the backend for the source volume when no registered root matches the clipboard paths', async () => {
    // Clipboard paths can come from any app, so unlike a snapshot pane's rows
    // they carry no guarantee of sitting under a known volume root.
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/mnt/elsewhere/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/mnt/elsewhere')
    resolvePathVolumeSpy.mockResolvedValue({ volume: { id: 'share-7' } })
    const access = buildAccess({ volumeId: 'root', path: '/dest', volumes: [{ id: 'root', name: 'Macintosh HD' }] })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(resolvePathVolumeSpy).toHaveBeenCalledWith('/mnt/elsewhere')
    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ sourceVolumeId: 'share-7' })
  })

  it('starts nothing when asking where the sources are breaks down, ❌ never on a guessed volume', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/mnt/elsewhere/a.txt'], isCut: true })
    getCommonParentPathSpy.mockReturnValue('/mnt/elsewhere')
    resolvePathVolumeSpy.mockRejectedValue(new Error('the bridge is gone'))
    const access = buildAccess({ volumeId: 'root', path: '/dest', volumes: [{ id: 'root', name: 'Macintosh HD' }] })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
  })

  it('falls back to root when the pasted sources span volumes (the honest unknown)', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/Volumes/Stick/a.txt', '/Users/x/b.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/')
    const access = buildAccess({
      volumeId: 'root',
      path: '/dest',
      volumes: [
        { id: 'root', name: 'Macintosh HD', path: '/' },
        { id: 'stick', name: 'Stick', path: '/Volumes/Stick' },
      ],
    })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    expect(dialogsStub.startTransferProgress.mock.calls[0][0]).toMatchObject({ sourceVolumeId: 'root' })
  })

  it('omits the split when the clipboard carries no kind flags (legacy shape)', async () => {
    readClipboardFilesSpy.mockResolvedValue({ paths: ['/x/a.txt'], isCut: false })
    getCommonParentPathSpy.mockReturnValue('/x')
    const access = buildAccess({ volumeId: 'root', path: '/dest' })

    await createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)

    const props = dialogsStub.startTransferProgress.mock.calls[0][0]
    expect(props.fileCount).toBeUndefined()
    expect(props.folderCount).toBeUndefined()
  })
})

describe('a paste while it reads the clipboard', () => {
  const key = (name: string) => new KeyboardEvent('keydown', { key: name, cancelable: true })

  function slowClipboard(paths: string[]) {
    let answer: () => void = () => {}
    readClipboardFilesSpy.mockReturnValue(
      new Promise((resolve) => {
        answer = () => {
          resolve({ paths, isCut: false })
        }
      }),
    )
    return () => {
      answer()
    }
  }

  it.each([
    { holding: 'files', paths: ['/a.txt'] },
    { holding: 'content', paths: [] },
  ])('ends on an Escape with $holding on the clipboard', async ({ paths }) => {
    const answer = slowClipboard(paths)
    const keys = createPendingPressKeys()
    const pasting = createClipboardOperations(buildAccess(), buildDialogs(), keys).pasteFromClipboard(false)
    expect(keys.hold(key('Escape'))).toBe(true)
    answer()
    await pasting

    expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    expect(pasteClipboardContentAsFileSpy).not.toHaveBeenCalled()
  })

  it('keeps an Enter from the pane, and starts once for two presses', async () => {
    const answer = slowClipboard(['/a.txt'])
    const keys = createPendingPressKeys()
    const operations = createClipboardOperations(buildAccess(), buildDialogs(), keys)
    const pasting = [operations.pasteFromClipboard(false), operations.pasteFromClipboard(true)]
    expect(keys.hold(key('Enter'))).toBe(true)
    answer()
    await Promise.all(pasting)

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    expect(dialogsStub.startTransferProgress.mock.calls[0][0].operationType).toBe('copy')
  })

  it.each([{ paths: ['/a.txt'] }, { paths: [] }])(
    'lands in the pane it was pressed in when focus moves meanwhile ($paths)',
    async ({ paths }) => {
      const answer = slowClipboard(paths)
      let focused: 'left' | 'right' = 'left'
      const access: PaneAccess = {
        ...buildAccess(),
        getFocusedPane: () => focused,
        getPanePath: (pane) => `/${pane}/dir`,
        getPaneVolumeId: (pane) => (pane === 'left' ? 'root' : 'ext'),
      }
      const pasting = createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)
      focused = 'right'
      answer()
      await pasting

      if (paths.length > 0) {
        expect(dialogsStub.startTransferProgress).toHaveBeenCalledWith(
          expect.objectContaining({ destinationPath: '/left/dir', destVolumeId: 'root', direction: 'left' }),
        )
      } else {
        expect(pasteClipboardContentAsFileSpy).toHaveBeenCalledWith(
          expect.objectContaining({ directory: '/left/dir', volumeId: 'root', originPane: 'left' }),
        )
      }
    },
  )

  it('keeps the folder and the volume it was pressed on when the pane goes elsewhere meanwhile', async () => {
    const answer = slowClipboard(['/a.txt'])
    let volumeId = 'root'
    const access: PaneAccess = {
      ...buildAccess(),
      getPanePath: () => (volumeId === 'root' ? '/here' : '/Volumes/ext'),
      getPaneVolumeId: () => volumeId,
    }
    const pasting = createClipboardOperations(access, buildDialogs()).pasteFromClipboard(false)
    volumeId = 'ext'
    answer()
    await pasting

    expect(dialogsStub.startTransferProgress).toHaveBeenCalledWith(
      expect.objectContaining({ destinationPath: '/here', destVolumeId: 'root' }),
    )
  })
})
