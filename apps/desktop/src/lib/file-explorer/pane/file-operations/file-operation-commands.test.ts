import { describe, it, expect, vi, beforeEach } from 'vitest'
import { emit } from '@tauri-apps/api/event'
import type { TransferOperationType } from '../../types'

// Stubs and fixtures live in `file-operation-commands.test-harness.ts`, shared
// with `file-operation-commands.search-results.test.ts`. Every factory below
// reaches the harness through a lazy `await import`, which is what lets the
// harness stay free of a `vi.hoisted` block.
vi.mock('#lib/tauri-commands/index.js', async () => {
  const { spies } = await import('./file-operation-commands.test-harness')
  const { asListingLookupError } = await vi.importActual<typeof import('#lib/tauri-commands/listing-gone.js')>(
    '#lib/tauri-commands/listing-gone.js',
  )
  return {
    DEFAULT_VOLUME_ID: 'root',
    asListingLookupError,
    getFileAt: spies.getFileAt,
    getDeleteSelection: spies.getDeleteSelection,
    getSelectionEntries: spies.getSelectionEntries,
    trashRoutingForPaths: spies.trashRoutingForPaths,
    checkHomeFolderGuard: spies.checkHomeFolderGuard,
  }
})

vi.mock('#lib/ui/toast/index.js', async () => ({
  addToast: (await import('./file-operation-commands.test-harness')).spies.addToast,
}))

vi.mock('#lib/search/snapshot-store.svelte.js', async () => {
  const { spies, resolveSnapshotEntriesStub } = await import('./file-operation-commands.test-harness')
  return {
    getSnapshot: spies.getSnapshot,
    resolveSnapshotEntries: resolveSnapshotEntriesStub,
    // Pure namespace arithmetic with no store state behind it, so the mock keeps
    // the real shape rather than a spy.
    snapshotIdFromPanePath: (path: string) =>
      path.startsWith('search-results://') ? path.slice('search-results://'.length) : null,
  }
})

// Source/dest routing reads the capability table via `capabilitiesFor`, which
// resolves fsType/category from the volume store for real ids. The 'search-results'
// id short-circuits before the lookup; real ids ('root', …) fall to the listable
// `local` default with an empty store. The read-only alerts read `access.getVolumes()`
// (the test's own `volumes` fixture), NOT the store — those stay per-VolumeInfo.
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

vi.mock('#lib/search/capabilities.js', () => ({
  searchResultsNotAFolderToast: () => 'Search results aren’t a folder. Pick a real destination.',
}))

vi.mock('#lib/file-viewer/open-viewer.js', async () => ({
  openFileViewer: (await import('./file-operation-commands.test-harness')).spies.openFileViewer,
}))

vi.mock('#lib/file-operations/mkdir/new-folder-operations.js', async () => ({
  getInitialFolderName: (await import('./file-operation-commands.test-harness')).spies.getInitialFolderName,
}))

vi.mock('#lib/file-operations/mkfile/new-file-operations.js', async () => ({
  getInitialFileName: (await import('./file-operation-commands.test-harness')).spies.getInitialFileName,
}))

// Keep the pure helpers (`getDestinationVolumeInfo`, `buildTransferPropsFromSnapshot`)
// real so the read-only and snapshot assertions exercise the actual props builders;
// stub only the two listing-id-driven async builders, which would otherwise reach
// into un-mocked tauri-commands. This lets us assert which branch (selection vs
// cursor) ran without standing up a full listing fixture.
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
import { createPendingPressKeys } from './pending-press-keys'
import { readViewerSelection } from '../opening/viewer-selection'
import {
  spies,
  buildAccess,
  buildDialogs,
  buildPaneRef,
  fileEntry,
  deleteSelectionOf,
  volume,
  type DialogsStub,
} from './file-operation-commands.test-harness'

const {
  getFileAt: getFileAtSpy,
  getDeleteSelection: getDeleteSelectionSpy,
  openFileViewer: openFileViewerSpy,
  getInitialFolderName: getInitialFolderNameSpy,
  getInitialFileName: getInitialFileNameSpy,
  buildTransferPropsFromSelection: buildFromSelectionSpy,
  buildTransferPropsFromCursor: buildFromCursorSpy,
  trashRoutingForPaths: trashRoutingSpy,
  checkHomeFolderGuard: homeGuardSpy,
} = spies

function create(access: ReturnType<typeof buildAccess>, dialogs: DialogsStub) {
  return createFileOperationCommands(
    access,
    dialogs as unknown as Parameters<typeof createFileOperationCommands>[1],
    createPendingPressKeys(),
  )
}

beforeEach(() => {
  vi.clearAllMocks()
  // `clearAllMocks` leaves implementations in place, so the routing answer is
  // re-stated here: an unset one would leak across tests in file order.
  trashRoutingSpy.mockResolvedValue({ routing: 'trash', folderMayHoldOnlineOnly: false })
  homeGuardSpy.mockResolvedValue(null)
})

describe('startRename', () => {
  it('refuses on a read-only volume with the exact alert and never starts rename', () => {
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename })
    const access = buildAccess({ paneRefs: { left: paneRef }, volumes: [volume({ mountIsReadOnly: true })] })
    const dialogs = buildDialogs()

    create(access, dialogs).startRename()

    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only volume',
      'This is a read-only volume. Renaming isn’t possible here.',
    )
    expect(startRename).not.toHaveBeenCalled()
  })

  it('starts rename on the focused pane for a writable volume', () => {
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename })
    const access = buildAccess({ paneRefs: { left: paneRef }, volumes: [volume()] })

    create(access, buildDialogs()).startRename()

    expect(startRename).toHaveBeenCalledTimes(1)
  })

  it('starts rename inside a zip (writable archive, no refusal)', () => {
    // A zip is writable: renaming an entry inside it runs the real managed
    // archive-edit flow, so no refusal alert fires even though the path crosses a
    // `.zip`. The parent drive isn't read-only, so nothing blocks it.
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename })
    const access = buildAccess({
      paneRefs: { left: paneRef },
      volumes: [volume()],
      paths: { left: '/left/foo.zip/inner' },
    })
    const dialogs = buildDialogs()

    create(access, dialogs).startRename()

    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(startRename).toHaveBeenCalledTimes(1)
  })

  it("refuses a .git listing's worktrees row with the portal alert, though the pane is writable (#529)", () => {
    // The row stands in for git's REAL `.git/worktrees/` folder at the same path.
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename, pathUnderCursor: '/left/repo/.git/worktrees' })
    const access = buildAccess({ paneRefs: { left: paneRef }, volumes: [volume()], paths: { left: '/left/repo/.git' } })
    const dialogs = buildDialogs()

    create(access, dialogs).startRename()

    expect(dialogs.showAlert.mock.calls[0]?.[0]).toBe('Read-only git portal')
    expect(startRename).not.toHaveBeenCalled()
  })

  it('starts rename on a real entry under .git', () => {
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename, pathUnderCursor: '/left/repo/.git/description' })
    const access = buildAccess({ paneRefs: { left: paneRef }, volumes: [volume()], paths: { left: '/left/repo/.git' } })

    create(access, buildDialogs()).startRename()

    expect(startRename).toHaveBeenCalledTimes(1)
  })

  it('still refuses rename inside a zip that lives on a read-only volume', () => {
    // A writable-archive path doesn't override a read-only parent VolumeInfo: the
    // zip can't be rewritten in place on a read-only mount, so the volume refusal
    // still fires.
    const startRename = vi.fn()
    const paneRef = buildPaneRef({ startRename })
    const access = buildAccess({
      paneRefs: { left: paneRef },
      volumes: [volume({ mountIsReadOnly: true })],
      paths: { left: '/left/foo.zip/inner' },
    })
    const dialogs = buildDialogs()

    create(access, dialogs).startRename()

    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only volume',
      'This is a read-only volume. Renaming isn’t possible here.',
    )
    expect(startRename).not.toHaveBeenCalled()
  })
})

describe('the read-only archive alert, worded by why the archive is read-only', () => {
  const NESTED_ALERT = [
    'Archive inside an archive',
    'Cmdr can’t edit an archive that’s inside another archive. To change it, copy it out to a folder, edit it there, and copy it back.',
  ]
  const FORMAT_ALERT = [
    'Read-only archive',
    'Cmdr browses and extracts tar and 7z archives, but only zip archives can be edited.',
  ]

  // Every write action that asks `readOnlyRefusal`: F2, F7, ⇧F4, F8.
  const actions = {
    rename: (commands: ReturnType<typeof create>) => {
      commands.startRename()
    },
    'new folder': (commands: ReturnType<typeof create>) => commands.openNewFolderDialog({ initiator: 'user' }),
    'new file': (commands: ReturnType<typeof create>) => commands.openNewFileDialog({ initiator: 'user' }),
    delete: (commands: ReturnType<typeof create>) => commands.openDeleteDialog({ permanent: false, initiator: 'user' }),
  }

  async function alertFor(action: keyof typeof actions, path: string): Promise<[string, string] | undefined> {
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1', cursorIndex: 1 }) },
      volumes: [volume()],
      paths: { left: path },
    })
    const dialogs = buildDialogs()
    await actions[action](create(access, dialogs))
    return dialogs.showAlert.mock.calls[0] as [string, string] | undefined
  }

  it.each(Object.keys(actions) as (keyof typeof actions)[])(
    '%s in a zip inside a zip names the nesting, not the format',
    async (action) => {
      expect(await alertFor(action, '/left/outer.zip/inner.zip')).toEqual(NESTED_ALERT)
      expect(await alertFor(action, '/left/outer.zip/inner.zip/docs')).toEqual(NESTED_ALERT)
    },
  )

  it.each(Object.keys(actions) as (keyof typeof actions)[])('%s in a tar names the format', async (action) => {
    expect(await alertFor(action, '/left/backup.tar/inner')).toEqual(FORMAT_ALERT)
  })
})

describe('refuseMultiRename', () => {
  function refusal(path: string, readOnlyMount = false) {
    const access = buildAccess({
      paneRefs: { left: buildPaneRef() },
      volumes: [volume({ mountIsReadOnly: readOnlyMount })],
      paths: { left: path },
    })
    const dialogs = buildDialogs()
    const refused = create(access, dialogs).refuseMultiRename()
    return { refused, alert: dialogs.showAlert.mock.calls[0] as [string, string] | undefined }
  }

  it('lets a writable folder through without an alert', () => {
    expect(refusal('/left/photos')).toEqual({ refused: false, alert: undefined })
  })

  it('refuses inside a read-only archive with the archive alert', () => {
    const { refused, alert } = refusal('/left/backup.tar/inner')
    expect(refused).toBe(true)
    expect(alert?.[0]).toBe('Read-only archive')
  })

  it('refuses inside a zip too: F2 edits a zip, but Multi-rename only renames on a drive', () => {
    const { refused, alert } = refusal('/left/foo.zip/inner')
    expect(refused).toBe(true)
    expect(alert).toEqual([
      'Multi-rename doesn’t work inside archives',
      'To rename files in this zip, rename them one at a time.',
    ])
  })

  it('refuses inside the .git portal with the portal alert', () => {
    const { refused, alert } = refusal('/left/repo/.git/branches/main')
    expect(refused).toBe(true)
    expect(alert?.[0]).toBe('Read-only git portal')
  })

  it("refuses inside a restic repo's snapshot view with the backup alert", () => {
    const { refused, alert } = refusal('/left/backup/Browse snapshots/latest/Users')
    expect(refused).toBe(true)
    expect(alert?.[0]).toBe('Read-only backup')
  })

  it('refuses on a read-only volume with the rename alert', () => {
    const { refused, alert } = refusal('/left/photos', true)
    expect(refused).toBe(true)
    expect(alert).toEqual(['Read-only volume', 'This is a read-only volume. Renaming isn’t possible here.'])
  })
})

describe('cancelRename', () => {
  it('cancels rename on both panes', () => {
    const cancelLeft = vi.fn()
    const cancelRight = vi.fn()
    const access = buildAccess({
      paneRefs: {
        left: buildPaneRef({ cancelRename: cancelLeft }),
        right: buildPaneRef({ cancelRename: cancelRight }),
      },
    })

    create(access, buildDialogs()).cancelRename()

    expect(cancelLeft).toHaveBeenCalledTimes(1)
    expect(cancelRight).toHaveBeenCalledTimes(1)
  })
})

describe('isRenaming', () => {
  it('returns true when either pane is renaming', () => {
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ isRenaming: () => false }), right: buildPaneRef({ isRenaming: () => true }) },
    })

    expect(create(access, buildDialogs()).isRenaming()).toBe(true)
  })

  it('returns false when neither pane is renaming', () => {
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ isRenaming: () => false }), right: buildPaneRef({ isRenaming: () => false }) },
    })

    expect(create(access, buildDialogs()).isRenaming()).toBe(false)
  })
})

describe('openNewFolderDialog', () => {
  it('refuses on a read-only volume with the exact alert', async () => {
    const access = buildAccess({ volumes: [volume({ mountIsReadOnly: true })] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFolderDialog({ initiator: 'user' })

    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only volume',
      'This is a read-only volume. Creating folders isn’t possible here.',
    )
    expect(dialogs.showNewFolder).not.toHaveBeenCalled()
  })

  it('opens the new-folder dialog inside a zip (writable archive)', async () => {
    getInitialFolderNameSpy.mockResolvedValue('seed')
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1' }) },
      volumes: [volume()],
      paths: { left: '/left/foo.zip' },
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFolderDialog({ initiator: 'user' })

    // No refusal: creating a folder inside a zip runs the real managed
    // archive-edit flow, so the dialog opens like any writable destination.
    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(dialogs.showNewFolder).toHaveBeenCalledWith({
      pane: 'left',
      currentPath: '/left/foo.zip',
      listingId: 'lst-1',
      showHiddenFiles: true,
      initialName: 'seed',
      volumeId: 'root',
      initiator: 'user',
    })
  })

  it('bails when the focused pane has no listing id', async () => {
    const access = buildAccess({ paneRefs: { left: buildPaneRef({ listingId: null }) }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFolderDialog({ initiator: 'user' })

    expect(dialogs.showNewFolder).not.toHaveBeenCalled()
  })

  it('opens the new folder dialog with the cursor-derived initial name', async () => {
    getInitialFolderNameSpy.mockResolvedValue('seed')
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1' }) },
      volumes: [volume()],
      paths: { left: '/left/dir' },
      showHiddenFiles: false,
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFolderDialog({ initiator: 'user' })

    expect(dialogs.showNewFolder).toHaveBeenCalledWith({
      pane: 'left',
      currentPath: '/left/dir',
      listingId: 'lst-1',
      showHiddenFiles: false,
      initialName: 'seed',
      volumeId: 'root',
      initiator: 'user',
    })
  })
})

describe('openNewFileDialog', () => {
  it('refuses on a read-only volume with the exact alert', async () => {
    const access = buildAccess({ volumes: [volume({ mountIsReadOnly: true })] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFileDialog({ initiator: 'user' })

    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only volume',
      'This is a read-only volume. Creating files isn’t possible here.',
    )
    expect(dialogs.showNewFile).not.toHaveBeenCalled()
  })

  it('opens the new-file dialog inside a zip (writable archive)', async () => {
    getInitialFileNameSpy.mockResolvedValue('seed')
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1' }) },
      volumes: [volume()],
      paths: { left: '/left/foo.zip' },
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFileDialog({ initiator: 'user' })

    // No refusal: creating a file inside a zip runs the managed archive-edit flow.
    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(dialogs.showNewFile).toHaveBeenCalledWith({
      pane: 'left',
      currentPath: '/left/foo.zip',
      listingId: 'lst-1',
      showHiddenFiles: true,
      initialName: 'seed',
      volumeId: 'root',
      initiator: 'user',
    })
  })

  it('bails when the focused pane has no listing id', async () => {
    const access = buildAccess({ paneRefs: { left: buildPaneRef({ listingId: null }) }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFileDialog({ initiator: 'user' })

    expect(dialogs.showNewFile).not.toHaveBeenCalled()
  })

  it('opens the new file dialog with the cursor-derived initial name', async () => {
    getInitialFileNameSpy.mockResolvedValue('seed.txt')
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1' }) },
      volumes: [volume()],
      paths: { left: '/left/dir' },
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openNewFileDialog({ initiator: 'user' })

    expect(dialogs.showNewFile).toHaveBeenCalledWith({
      pane: 'left',
      currentPath: '/left/dir',
      listingId: 'lst-1',
      showHiddenFiles: true,
      initialName: 'seed.txt',
      volumeId: 'root',
      initiator: 'user',
    })
  })
})

describe('confirmation dialog passthroughs', () => {
  it('forwards closeConfirmationDialog', () => {
    const dialogs = buildDialogs()
    create(buildAccess(), dialogs).closeConfirmationDialog()
    expect(dialogs.closeConfirmationDialog).toHaveBeenCalledTimes(1)
  })

  it('forwards isConfirmationDialogOpen result', () => {
    const dialogs = buildDialogs()
    dialogs.isConfirmationDialogOpen.mockReturnValue(true)
    expect(create(buildAccess(), dialogs).isConfirmationDialogOpen()).toBe(true)
  })
})

describe('openViewerForCursor', () => {
  it('bails when there is no listing id', async () => {
    const access = buildAccess({ paneRefs: { left: buildPaneRef({ listingId: null }) } })

    await create(access, buildDialogs()).openViewerForCursor()

    expect(getFileAtSpy).not.toHaveBeenCalled()
    expect(openFileViewerSpy).not.toHaveBeenCalled()
  })

  it('does not open the viewer for a directory, the parent entry, or rows that never settled', async () => {
    for (const cursorEntry of [fileEntry({ isDirectory: true }), fileEntry({ name: '..' }), null]) {
      const access = buildAccess({ paneRefs: { left: buildPaneRef({ listingId: 'lst-1', cursorEntry }) } })

      await create(access, buildDialogs()).openViewerForCursor()
    }

    expect(openFileViewerSpy).not.toHaveBeenCalled()
  })

  // The pane's real selection read (`viewer-selection.ts`) over a folder's rows: only the backend is a stub.
  describe('with a selection', () => {
    const photo = (name: string) => fileEntry({ name, path: `/photos/${name}` })
    const folder = (name: string) => fileEntry({ name, path: `/photos/${name}`, isDirectory: true })
    const rows = [folder('..'), folder('raw'), photo('a.jpg'), photo('b.txt'), photo('c.jpg'), photo('d.jpg')]
    const rowOf = (name: string) => rows.findIndex((row) => row.name === name)

    beforeEach(() => {
      spies.getSelectionEntries.mockReset()
      // Backend rows leave the parent row out.
      spies.getSelectionEntries.mockImplementation((_listing, _hidden, backendRows) =>
        Promise.resolve(backendRows.map((row) => rows[row + 1])),
      )
    })

    async function pressF3(cursor: string, selected: string[]) {
      const left = buildPaneRef({
        listingId: 'lst-1',
        hasParent: true,
        cursorIndex: rowOf(cursor),
        cursorEntry: rows[rowOf(cursor)],
        selectedIndices: selected.map(rowOf),
        readViewerSelection: () =>
          readViewerSelection({ ...left, getIncludeHidden: () => true, getSearchResults: () => null }),
      })
      await create(buildAccess({ paneRefs: { left } }), buildDialogs()).openViewerForCursor()
    }

    it('opens the cursor’s file and steps through the selected ones when it is one of them', async () => {
      await pressF3('c.jpg', ['d.jpg', 'a.jpg', 'raw', 'c.jpg'])
      expect(openFileViewerSpy).toHaveBeenCalledExactlyOnceWith('/photos/c.jpg', 'root', {
        stepOrigin: { listingId: 'lst-1', name: 'c.jpg', among: ['a.jpg', 'c.jpg', 'd.jpg'] },
      })
    })

    it('opens the cursor’s file and steps through the whole folder when it isn’t, loading no selected row', async () => {
      await pressF3('b.txt', ['a.jpg', 'c.jpg', 'd.jpg'])
      expect(openFileViewerSpy).toHaveBeenCalledExactlyOnceWith('/photos/b.txt', 'root', {
        stepOrigin: { listingId: 'lst-1', name: 'b.txt' },
      })
      expect(spies.getSelectionEntries).not.toHaveBeenCalled()
    })

    it.each([
      ['alone', ['a.jpg']],
      ['with folders only', ['raw', 'a.jpg']],
    ])('steps through the whole folder with the cursor’s file selected %s', async (_what, selected) => {
      await pressF3('a.jpg', selected)
      expect(openFileViewerSpy).toHaveBeenCalledExactlyOnceWith('/photos/a.jpg', 'root', {
        stepOrigin: { listingId: 'lst-1', name: 'a.jpg' },
      })
    })

    it.each([
      ['a selected folder', 'raw', ['raw', 'a.jpg', 'c.jpg']],
      ['another folder', 'raw', ['a.jpg', 'c.jpg']],
      ['the parent row', '..', ['a.jpg', 'c.jpg']],
    ])('opens nothing with the cursor on %s', async (_what, cursor, selected) => {
      await pressF3(cursor, selected)
      expect(openFileViewerSpy).not.toHaveBeenCalled()
    })

    it('opens nothing when the selected rows never settled', async () => {
      const left = buildPaneRef({
        listingId: 'lst-1',
        cursorEntry: photo('c.jpg'),
        readViewerSelection: () => Promise.resolve({ kind: 'unsettled' }),
      })
      await create(buildAccess({ paneRefs: { left } }), buildDialogs()).openViewerForCursor()
      expect(openFileViewerSpy).not.toHaveBeenCalled()
    })
  })

  it('opens the file the checked cursor read names, never an unchecked row lookup', async () => {
    // What an unchecked read would see right after a watcher insert: the neighbor.
    getFileAtSpy.mockResolvedValue(fileEntry({ path: '/Users/x/dir/neighbor.md' }))
    const access = buildAccess({
      paneRefs: {
        left: buildPaneRef({
          listingId: 'lst-1',
          cursorEntry: fileEntry({ name: 'note.md', path: '/Users/x/dir/note.md' }),
        }),
      },
    })

    await create(access, buildDialogs()).openViewerForCursor()

    expect(openFileViewerSpy).toHaveBeenCalledWith('/Users/x/dir/note.md', 'root', {
      stepOrigin: { listingId: 'lst-1', name: 'note.md' },
    })
  })

  it('threads a non-root pane volume id so a remote-hosted archive previews through it', async () => {
    const access = buildAccess({
      paneRefs: {
        left: buildPaneRef({
          listingId: 'lst-1',
          volumeId: 'smb-1',
          cursorEntry: fileEntry({ name: 'inner.txt', path: '/share/bundle.zip/inner.txt' }),
        }),
      },
    })

    await create(access, buildDialogs()).openViewerForCursor()

    expect(openFileViewerSpy).toHaveBeenCalledWith('/share/bundle.zip/inner.txt', 'smb-1', {
      stepOrigin: { listingId: 'lst-1', name: 'inner.txt' },
    })
  })
})

describe('openTransferDialog', () => {
  it('refuses a read-only destination with the device-specific alert', async () => {
    const access = buildAccess({
      focusedPane: 'left',
      volumeIds: { left: 'root', right: 'mtp-1' },
      volumes: [volume({ id: 'mtp-1', name: 'Pixel SD card', mountIsReadOnly: true })],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only device',
      '“Pixel SD card” is read-only. You can copy files from it, but not to it.',
    )
    expect(dialogs.showTransfer).not.toHaveBeenCalled()
  })

  it.each([
    ['/left/app.dmg/Test', 'Read-only disk image'],
    ['/left/old.tar/inner', 'Read-only archive'],
  ])('refuses to move out of %s before any dialog, and still copies from it', async (left, title) => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const access = buildAccess({
      focusedPane: 'left',
      volumeIds: { left: 'root', right: 'root' },
      paths: { left, right: '/right' },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('move', { initiator: 'user' })
    expect(dialogs.showAlert).toHaveBeenCalledWith(title, expect.any(String))
    expect(dialogs.showTransfer).not.toHaveBeenCalled()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('refuses to move out of a mounted read-only disk, and moves out of a zip', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'move' })
    const access = buildAccess({
      focusedPane: 'left',
      volumeIds: { left: 'image', right: 'root' },
      volumes: [volume({ id: 'image', name: 'Test image', mountIsReadOnly: true }), volume()],
    })
    const dialogs = buildDialogs()
    await create(access, dialogs).openTransferDialog('move', { initiator: 'user' })
    expect(dialogs.showAlert).toHaveBeenCalledWith(
      'Read-only device',
      '“Test image” is read-only. You can copy files from it, but not to it.',
    )
    expect(dialogs.showTransfer).not.toHaveBeenCalled()

    const zip = buildAccess({
      focusedPane: 'left',
      volumeIds: { left: 'root', right: 'root' },
      paths: { left: '/left/a.zip/inner', right: '/right' },
      volumes: [volume()],
    })
    await create(zip, dialogs).openTransferDialog('move', { initiator: 'user' })
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('allows a zip destination (opposite pane inside a zip) and opens the transfer dialog', async () => {
    // Both panes are on the writable root drive; the opposite pane's PATH crosses a
    // zip. A zip is a writable destination now, so no refusal fires and the
    // transfer dialog opens (the backend routes it into the archive-edit flow).
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const access = buildAccess({
      focusedPane: 'left',
      volumeIds: { left: 'root', right: 'root' },
      paths: { left: '/left/dir', right: '/right/foo.zip/inner' },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(dialogs.showTransfer).toHaveBeenCalledWith(expect.objectContaining({ operationType: 'copy' }))
  })

  it('builds transfer props from the selection when items are selected', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [3, 4], hasParent: true })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    // Selection branch builds from the selected indices; the cursor branch is untouched.
    expect(buildFromSelectionSpy).toHaveBeenCalled()
    expect(buildFromCursorSpy).not.toHaveBeenCalled()
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('builds transfer props from the cursor when nothing is selected', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })

    expect(buildFromSelectionSpy).not.toHaveBeenCalled()
    expect(buildFromCursorSpy).toHaveBeenCalled()
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('F5 asks for the rename editor on a single-item duplicate; an MCP copy does not', async () => {
    // The whole trigger split rests on this field. F5 is a person at the keyboard
    // who may want to name the copy; anyone else's must not pull focus into a text
    // field in front of whoever is watching, where the next keystroke edits a name.
    // The Duplicate command and drag answer for themselves at their own call sites.
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const commands = create(access, dialogs)

    await commands.openTransferDialog('copy', { initiator: 'user' })
    expect(dialogs.showTransfer).toHaveBeenLastCalledWith(
      expect.objectContaining({ duplicateFollowUp: 'openRenameEditor' }),
    )

    for (const initiator of ['agent', 'agentEdited', 'aiClient'] as const) {
      await commands.openTransferDialog('copy', { onConflict: 'overwrite_all', initiator })
      expect(dialogs.showTransfer).toHaveBeenLastCalledWith(
        expect.objectContaining({ duplicateFollowUp: 'nothing', presetOnConflict: 'overwrite_all' }),
      )
    }
  })

  it('takes its source from the pane an MCP caller named, whichever one has focus', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const left = buildPaneRef({ listingId: 'lst-left', selectedIndices: [], cursorIndex: 1 })
    const right = buildPaneRef({ listingId: 'lst-right', selectedIndices: [], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left, right }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('copy', { pane: 'right', initiator: 'aiClient' })

    expect(buildFromCursorSpy.mock.calls[0]?.[1]).toBe(right)
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('tells an MCP caller the dialog opened, and why when it did not', async () => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [1], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const commands = create(access, buildDialogs())

    await commands.openTransferDialog('copy', { mcpRequestId: 'opened', initiator: 'aiClient' })
    expect(emit).toHaveBeenLastCalledWith('mcp-response', { requestId: 'opened', ok: true })

    buildFromSelectionSpy.mockResolvedValue(null)
    await commands.openTransferDialog('copy', { mcpRequestId: 'nothing', initiator: 'aiClient' })
    expect(emit).toHaveBeenLastCalledWith(
      'mcp-response',
      expect.objectContaining({ requestId: 'nothing', ok: false, refusal: 'nothingOpened' }),
    )
  })

  it('answers no round trip for a person, and asks them nothing new', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })

    await create(access, buildDialogs()).openTransferDialog('copy', { initiator: 'user' })

    expect(emit).not.toHaveBeenCalledWith('mcp-response', expect.anything())
  })

  it('an MCP delete acts on the pane it named, and remembers it past the dialog', async () => {
    const left = buildPaneRef({ listingId: 'lst-left', selectedIndices: [], cursorIndex: 1 })
    const right = buildPaneRef({ listingId: 'lst-right', selectedIndices: [1], cursorIndex: 1 })
    spies.getDeleteSelection.mockResolvedValue(deleteSelectionOf([fileEntry({ name: 'a.txt', path: '/right/a.txt' })]))
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left, right }, volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openDeleteDialog({
      pane: 'right',
      permanent: false,
      mcpRequestId: 'req-delete',
      initiator: 'aiClient',
    })

    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledWith(expect.objectContaining({ sourcePaneSide: 'right' }))
    expect(emit).toHaveBeenLastCalledWith('mcp-response', { requestId: 'req-delete', ok: true })
  })

  // The tool checked the selection before it asked, and a click can clear it in between (#2369).
  it('takes no file under the cursor for an MCP caller whose selection is gone', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
    spies.getDeleteSelection.mockResolvedValue(deleteSelectionOf([fileEntry({ name: 'a.txt', path: '/left/a.txt' })]))
    const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [], cursorIndex: 1 })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    const commands = create(access, dialogs)

    for (const operation of ['copy', 'move', 'compress'] as const) {
      await commands.openTransferDialog(operation, { mcpRequestId: operation, initiator: 'agent' })
      expect(emit).toHaveBeenLastCalledWith(
        'mcp-response',
        expect.objectContaining({ requestId: operation, ok: false, refusal: 'nothingOpened' }),
      )
    }
    await commands.openDeleteDialog({ permanent: false, mcpRequestId: 'delete', initiator: 'agent' })

    expect(emit).toHaveBeenLastCalledWith(
      'mcp-response',
      expect.objectContaining({ requestId: 'delete', ok: false, refusal: 'nothingOpened' }),
    )
    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(dialogs.showDeleteConfirmation).not.toHaveBeenCalled()
  })

  it('refuses an MCP caller typed on a read-only pane, with no alert over what the person is doing', async () => {
    const paneRef = buildPaneRef({
      listingId: 'lst-1',
      selectedIndices: [],
      cursorIndex: 1,
      currentPath: '/r/.git/worktrees',
    })
    const access = buildAccess({
      focusedPane: 'left',
      paneRefs: { left: paneRef },
      paths: { left: '/r/.git/worktrees' },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openDeleteDialog({ permanent: false, mcpRequestId: 'req-ro', initiator: 'aiClient' })

    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(emit).toHaveBeenCalledWith(
      'mcp-response',
      expect.objectContaining({ requestId: 'req-ro', ok: false, refusal: 'readOnly' }),
    )
  })

  it.each(['user', 'agent', 'agentEdited', 'aiClient'] as const)(
    'stamps %s onto the dialog props',
    async (initiator) => {
      buildFromCursorSpy.mockResolvedValue({ operationType: 'copy' })
      const paneRef = buildPaneRef({ listingId: 'lst-1', selectedIndices: [], cursorIndex: 1 })
      const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
      const dialogs = buildDialogs()

      await create(access, dialogs).openTransferDialog('copy', { initiator })

      expect(dialogs.showTransfer).toHaveBeenCalledWith(expect.objectContaining({ initiator }))
    },
  )

  it('bails on a non-snapshot pane without a listing id', async () => {
    const access = buildAccess({
      focusedPane: 'left',
      paneRefs: { left: buildPaneRef({ listingId: null }) },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openTransferDialog('move', { initiator: 'user' })

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
  })
})

// F5 / F6 pressed while the pane's rows are still settling (a listing reload, a resort, a
// watcher diff) used to return silently: the key did nothing. It was the top Linux E2E flake
// (12 of 17 retry-rescued flakes in 109 CI runs, #557), and for a user it's a dead key.
describe('openCopyDialog / openMoveDialog', () => {
  it('openCopyDialog delegates with copy semantics', async () => {
    buildFromCursorSpy.mockImplementation((...args: unknown[]) =>
      Promise.resolve({ operationType: args[0] as TransferOperationType }),
    )
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openCopyDialog({ initiator: 'user' })

    expect(buildFromCursorSpy.mock.calls[0]?.[0]).toBe('copy')
    expect(dialogs.showTransfer.mock.calls[0]?.[0]).toMatchObject({ operationType: 'copy' })
  })

  it('openMoveDialog delegates with move semantics', async () => {
    buildFromCursorSpy.mockImplementation((...args: unknown[]) =>
      Promise.resolve({ operationType: args[0] as TransferOperationType }),
    )
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openMoveDialog({ initiator: 'user' })

    expect(buildFromCursorSpy.mock.calls[0]?.[0]).toBe('move')
    expect(dialogs.showTransfer.mock.calls[0]?.[0]).toMatchObject({ operationType: 'move' })
  })
})

describe('openExtractDialog', () => {
  const archive = { path: '/left/dir/a.zip', name: 'a.zip' }

  it('opens in Extract mode when an archive is picked', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'extract', extractable: { archives: [archive], skipped: 0 } })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openExtractDialog()

    expect(buildFromCursorSpy.mock.calls[0]?.[0]).toBe('extract')
    expect(dialogs.showTransfer.mock.calls[0]?.[0]).toMatchObject({ operationType: 'extract', initiator: 'user' })
    expect(spies.addToast).not.toHaveBeenCalled()
  })

  it.each([
    ['the row isn’t one', buildPaneRef()],
    ['the cursor is on the parent row', buildPaneRef({ hasParent: true, cursorIndex: 0 })],
  ])('says there’s no archive, in one toast and no dialog, when %s', async (_case, left) => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'extract' })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()], paneRefs: { left } })
    const dialogs = buildDialogs()

    await create(access, dialogs).openExtractDialog()

    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(spies.addToast).toHaveBeenCalledExactlyOnceWith(
      'No archive selected. Put the cursor on one, or select a few, to extract.',
      { level: 'info' },
    )
  })

  it('answers an agent instead of toasting', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'extract' })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })

    await create(access, buildDialogs()).openExtractDialog({ initiator: 'user', mcpRequestId: 'r-1' })

    expect(spies.addToast).not.toHaveBeenCalled()
    expect(emit).toHaveBeenCalledWith('mcp-response', expect.objectContaining({ requestId: 'r-1', ok: false }))
  })
})

describe('the home-folder guard, asked before any confirm UI', () => {
  const homeRefusal = (action: string) => ({ type: 'home_folder', path: '/Users/me', relation: 'isHome', action })

  it('refuses a delete of the home folder in place of its dialog', async () => {
    homeGuardSpy.mockResolvedValue(homeRefusal('delete'))
    getDeleteSelectionSpy.mockResolvedValue(
      deleteSelectionOf([fileEntry({ name: 'me', path: '/Users/me', isDirectory: true })]),
    )
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1', selectedIndices: [0] }) },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openDeleteDialog({ permanent: false, initiator: 'user' })

    expect(homeGuardSpy).toHaveBeenCalledWith(['/Users/me'], 'root', 'delete')
    expect(dialogs.showDeleteConfirmation).not.toHaveBeenCalled()
    expect(dialogs.showHomeFolderRefusal).toHaveBeenCalledWith('delete', homeRefusal('delete'))
  })

  it('answers an MCP delete with a typed refusal and opens nothing', async () => {
    homeGuardSpy.mockResolvedValue(homeRefusal('delete'))
    getDeleteSelectionSpy.mockResolvedValue(
      deleteSelectionOf([fileEntry({ name: 'me', path: '/Users/me', isDirectory: true })]),
    )
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1', selectedIndices: [0] }) },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openDeleteDialog({ permanent: false, initiator: 'user', mcpRequestId: 'r-1' })

    expect(dialogs.showDeleteConfirmation).not.toHaveBeenCalled()
    expect(dialogs.showHomeFolderRefusal).not.toHaveBeenCalled()
    expect(emit).toHaveBeenCalledWith(
      'mcp-response',
      expect.objectContaining({ requestId: 'r-1', refusal: 'homeFolder' }),
    )
  })

  it('refuses a move of the home folder in place of its dialog', async () => {
    homeGuardSpy.mockResolvedValue(homeRefusal('move'))
    buildFromCursorSpy.mockResolvedValue({
      operationType: 'move',
      sourcePaths: ['/Users/me'],
      sourceVolumeId: 'root',
      fileCount: 0,
      folderCount: 1,
    })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openMoveDialog({ initiator: 'user' })

    expect(homeGuardSpy).toHaveBeenCalledWith(['/Users/me'], 'root', 'move')
    expect(dialogs.showTransfer).not.toHaveBeenCalled()
    expect(dialogs.showHomeFolderRefusal).toHaveBeenCalledWith('move', homeRefusal('move'))
  })

  /** #1948: a file is never the home folder, and 200,000 of them cost seconds to ask about. */
  it('never asks about a move of files alone', async () => {
    buildFromCursorSpy.mockResolvedValue({
      operationType: 'move',
      sourcePaths: ['/Users/me/a.txt'],
      sourceVolumeId: 'root',
      fileCount: 1,
      folderCount: 0,
    })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openMoveDialog({ initiator: 'user' })

    expect(homeGuardSpy).not.toHaveBeenCalled()
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('never asks about a delete of files alone', async () => {
    getDeleteSelectionSpy.mockResolvedValue(deleteSelectionOf([fileEntry({ name: 'a.txt', path: '/Users/me/a.txt' })]))
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ listingId: 'lst-1', selectedIndices: [0] }) },
      volumes: [volume()],
    })
    const dialogs = buildDialogs()

    await create(access, dialogs).openDeleteDialog({ permanent: false, initiator: 'user' })

    expect(homeGuardSpy).not.toHaveBeenCalled()
    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledTimes(1)
  })

  it('never asks about a copy, which leaves the home folder where it is', async () => {
    buildFromCursorSpy.mockResolvedValue({ operationType: 'copy', sourcePaths: ['/Users/me'], sourceVolumeId: 'root' })
    const access = buildAccess({ focusedPane: 'left', volumes: [volume()] })
    const dialogs = buildDialogs()

    await create(access, dialogs).openCopyDialog({ initiator: 'user' })

    expect(homeGuardSpy).not.toHaveBeenCalled()
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
  })

  it('asks for a rename editor through the rename action', async () => {
    homeGuardSpy.mockResolvedValue(homeRefusal('rename'))
    const dialogs = buildDialogs()

    const passes = await create(buildAccess(), dialogs).passesRenameHomeFolderGuard({
      path: '/Users/me',
      volumeId: 'root',
      initiator: 'user',
    })

    expect(passes).toBe(false)
    expect(homeGuardSpy).toHaveBeenCalledWith(['/Users/me'], 'root', 'rename')
    expect(dialogs.showHomeFolderRefusal).toHaveBeenCalledWith('move', homeRefusal('rename'))
  })
})

describe('whether a transfer takes the whole folder', () => {
  it.each([
    { selectedIndices: [0, 1], allSelected: true, quickFilterActive: false, expected: true },
    { selectedIndices: [0], allSelected: false, quickFilterActive: false, expected: undefined },
    // Every row a filter left is still only part of the folder.
    { selectedIndices: [0, 1], allSelected: true, quickFilterActive: true, expected: undefined },
  ])('says $expected for $selectedIndices, all: $allSelected, filter: $quickFilterActive', async (pick) => {
    buildFromSelectionSpy.mockResolvedValue({ operationType: 'copy' })
    const paneRef = buildPaneRef({ listingId: 'lst-1', ...pick })
    const access = buildAccess({ focusedPane: 'left', paneRefs: { left: paneRef }, volumes: [volume()] })
    const dialogs = buildDialogs()
    await create(access, dialogs).openTransferDialog('copy', { initiator: 'user' })
    const [props] = dialogs.showTransfer.mock.calls[0] as [{ isWholeFolder?: boolean }]
    expect(props.isWholeFolder).toBe(pick.expected)
  })
})
