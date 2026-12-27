/** Paste INTO a phone or server pane: the same transfer F5 and F6 start, per volume kind. */

import { describe, it, expect, beforeEach } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import {
  addToastSpy,
  buildAccess,
  buildDialogs,
  clearClipboardCutStateSpy,
  createClipboardOperations,
  dialogsStub,
  getCommonParentPathSpy,
  pasteClipboardContentAsFileSpy,
  readClipboardFilesSpy,
  storedSpellingsSpy,
  volumeStore,
} from './test-clipboard-operations-harness'

const ROOT = { id: 'root', name: 'Macintosh HD', path: '/' }

const DESTINATIONS = [
  { kind: 'mtp', id: 'mtp-0-1:65537', root: 'mtp://mtp-0-1/65537', category: 'mobile_device' },
  { kind: 'adb', id: 'adb-12345678', root: 'adb://12345678', category: 'mobile_device' },
  { kind: 'sftp', id: 'sftp-nas-22-test_user_1', root: 'sftp://test_user_1@testnas.local:22', category: 'network' },
  { kind: 'webdav', id: 'webdav-nc-test_user_1', root: 'webdav://test_user_1@testnas.local', category: 'network' },
  { kind: 's3', id: 's3-r2-photos-1a2b', root: 's3://r2-photos-1a2b/bucket', category: 'network' },
  { kind: 'nfs', id: 'nfs-testnas-export', root: 'nfs://testnas.local/export', category: 'network' },
]

describe.each(DESTINATIONS)('pasting into a $kind pane', ({ kind, id, root, category }) => {
  const folder = `${root}/inbox`

  /** The pane on `folder`, with its volume in the list as the backend reports it. */
  function paneThere({ mountIsReadOnly = false } = {}) {
    const volume = { id, name: 'photos', path: root, mountIsReadOnly }
    volumeStore.list = [{ ...volume, fsType: kind, category } as unknown as VolumeInfo]
    return buildAccess({ focusedPane: 'right', volumeId: id, path: folder, volumes: [ROOT, volume] })
  }

  function paste(forceMove: boolean, options?: { mountIsReadOnly?: boolean }) {
    return createClipboardOperations(paneThere(options), buildDialogs()).pasteFromClipboard(forceMove)
  }

  function filesOnClipboard({ isCut }: { isCut: boolean }) {
    readClipboardFilesSpy.mockResolvedValue({
      paths: ['/x/a.txt', '/x/sub'],
      isCut,
      isDirectory: [false, true],
    })
  }

  beforeEach(() => {
    getCommonParentPathSpy.mockReturnValue('/x')
  })

  it.each([
    { what: 'a copy', isCut: false, forceMove: false, operationType: 'copy' },
    { what: 'a cut', isCut: true, forceMove: false, operationType: 'move' },
    { what: 'a copy with "move here"', isCut: false, forceMove: true, operationType: 'move' },
  ])('starts the ordinary transfer for $what', async ({ isCut, forceMove, operationType }) => {
    filesOnClipboard({ isCut })

    await paste(forceMove)

    expect(addToastSpy).not.toHaveBeenCalled()
    expect(dialogsStub.showAlert).not.toHaveBeenCalled()
    expect(storedSpellingsSpy).toHaveBeenCalledWith('root', ['/x/a.txt', '/x/sub'])
    expect(dialogsStub.startTransferProgress).toHaveBeenCalledTimes(1)
    const props = dialogsStub.startTransferProgress.mock.calls[0][0]
    expect(props).toMatchObject({
      operationType,
      sourcePaths: ['/x/a.txt', '/x/sub'],
      sourceVolumeId: 'root',
      destinationPath: folder,
      destVolumeId: id,
      direction: 'right',
      fileCount: 1,
      folderCount: 1,
      initiator: 'user',
    })
    // No policy of its own: the dispatch then asks on each clash, as "Ask for each" in F5's dialog does.
    expect(props.conflictResolution).toBeUndefined()
    expect(clearClipboardCutStateSpy).toHaveBeenCalledTimes(isCut ? 1 : 0)
  })

  it.each([{ forceMove: false }, { forceMove: true }])(
    'makes a file from the content when the clipboard holds no files (forceMove: $forceMove)',
    async ({ forceMove }) => {
      readClipboardFilesSpy.mockResolvedValue({ paths: [], isCut: false })

      await paste(forceMove)

      expect(pasteClipboardContentAsFileSpy).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({ volumeId: id, directory: folder, originPane: 'right' }),
      )
      expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
    },
  )

  it.each([{ isCut: false }, { isCut: true }])(
    'refuses a read-only one with the shared alert, and leaves the clipboard alone (isCut: $isCut)',
    async ({ isCut }) => {
      filesOnClipboard({ isCut })

      await paste(false, { mountIsReadOnly: true })

      expect(dialogsStub.showAlert).toHaveBeenCalledExactlyOnceWith(
        'Read-only device',
        '“photos” is read-only. You can copy files from it, but not to it.',
      )
      expect(readClipboardFilesSpy).not.toHaveBeenCalled()
      expect(dialogsStub.startTransferProgress).not.toHaveBeenCalled()
      expect(clearClipboardCutStateSpy).not.toHaveBeenCalled()
    },
  )
})
