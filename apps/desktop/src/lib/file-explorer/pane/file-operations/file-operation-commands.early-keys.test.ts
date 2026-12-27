/**
 * Every file command that waits before its dialog or start (its rows, the home-folder guard, a
 * cloud check, a pre-fill) holds what the person presses meanwhile (`pending-press-keys.ts`):
 * Escape ends it, Enter never reaches the pane, and a second command starts nothing. F5 / F6 /
 * ⌥F5's own rules: `file-operation-commands.rows-settle.test.ts`.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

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

vi.mock('#lib/file-operations/attributes/overview-read.js', () => ({ overviewReadForPress: () => 'the-read' }))

import { _resetOpenDialogsForTesting, markDialogClosed, markDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import { createFileOperationCommands } from './file-operation-commands'
import { createPendingPressKeys } from './pending-press-keys'
import {
  spies,
  buildAccess,
  buildDialogs,
  buildPaneRef,
  fileEntry,
  deleteSelectionOf,
  snapshot,
  snapshotEntry,
  volume,
  type DialogsStub,
} from './file-operation-commands.test-harness'

type Commands = ReturnType<typeof createFileOperationCommands>
interface Case {
  name: string
  press: (commands: Commands) => Promise<void>
  /** What it opens or starts when nothing stops it. */
  lands: keyof DialogsStub
}

const BY_A_PERSON = { initiator: 'user' } as const
const TRASH: Case = {
  name: 'F8',
  press: (commands) => commands.openDeleteDialog({ permanent: false, ...BY_A_PERSON }),
  lands: 'showDeleteConfirmation',
}
const COPY: Case = {
  name: 'F5',
  press: (commands) => commands.openTransferDialog('copy', BY_A_PERSON),
  lands: 'showTransfer',
}
const WAITING: Case[] = [
  TRASH,
  {
    name: '⇧F8',
    press: (commands) => commands.openDeleteDialog({ permanent: true, ...BY_A_PERSON }),
    lands: 'showDeleteConfirmation',
  },
  { name: 'New folder', press: (commands) => commands.openNewFolderDialog(BY_A_PERSON), lands: 'showNewFolder' },
  { name: 'New file', press: (commands) => commands.openNewFileDialog(BY_A_PERSON), lands: 'showNewFile' },
  {
    name: 'Change attributes',
    press: (commands) => commands.openChangeAttributesDialog(BY_A_PERSON),
    lands: 'showChangeAttributes',
  },
  { name: 'Duplicate', press: (commands) => commands.duplicateInPlace(), lands: 'startTransferProgress' },
]

/** Lets every wait below answer. */
let settle: () => void

beforeEach(() => {
  vi.clearAllMocks()
  const gate = new Promise<void>((resolve) => {
    settle = resolve
  })
  const later =
    <T>(value: T) =>
    () =>
      gate.then(() => value)
  spies.getDeleteSelection.mockImplementation(later(deleteSelectionOf([fileEntry()])))
  spies.buildTransferPropsFromCursor.mockImplementation(later({ operationType: 'copy', sourcePaths: ['/a'] }))
  spies.getInitialFolderName.mockImplementation(later('doc'))
  spies.getInitialFileName.mockImplementation(later('doc.txt'))
  spies.trashRoutingForPaths.mockResolvedValue({ routing: 'trash', folderMayHoldOnlineOnly: false })
  spies.checkHomeFolderGuard.mockResolvedValue(null)
})

afterEach(() => {
  _resetOpenDialogsForTesting()
})

function rig(access = buildAccess({ paneRefs: { left: buildPaneRef() }, volumes: [volume()] })) {
  const dialogs = buildDialogs()
  const keys = createPendingPressKeys()
  const commands = createFileOperationCommands(
    access,
    dialogs as unknown as Parameters<typeof createFileOperationCommands>[1],
    keys,
  )
  return { dialogs, keys, commands }
}

const key = (name: string, init: KeyboardEventInit = {}) =>
  new KeyboardEvent('keydown', { key: name, cancelable: true, ...init })

describe.each(WAITING)('$name while it waits', ({ press, lands }) => {
  it('ends on an Escape: nothing opens and nothing starts', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = press(commands)
    expect(keys.hold(key('Escape'))).toBe(true)
    settle()
    await pressing
    expect(dialogs[lands]).not.toHaveBeenCalled()
    expect(spies.addToast).not.toHaveBeenCalled()
  })

  it('keeps an Enter from the pane, and still lands once', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = press(commands)
    expect(keys.hold(key('Enter'))).toBe(true)
    settle()
    await pressing
    expect(dialogs[lands]).toHaveBeenCalledTimes(1)
    expect(keys.hold(key('Enter'))).toBe(false)
  })

  it('drops the same command pressed again, and an F5, F8, or F2 on top', async () => {
    const paneStartRename = vi.fn()
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ startRename: paneStartRename }) },
      volumes: [volume()],
    })
    const { dialogs, commands } = rig(access)
    const pressing = [press(commands), press(commands), COPY.press(commands), TRASH.press(commands)]
    commands.startRename()
    settle()
    await Promise.all(pressing)
    const landed = (['showTransfer', ...WAITING.map((waiting) => waiting.lands)] as const).filter(
      (name, at, all) => all.indexOf(name) === at && dialogs[name].mock.calls.length > 0,
    )
    expect(landed).toEqual([lands])
    expect(dialogs[lands]).toHaveBeenCalledTimes(1)
    expect(paneStartRename).not.toHaveBeenCalled()
  })

  it('never stacks over a dialog something else opened meanwhile', async () => {
    const { dialogs, commands } = rig()
    const pressing = press(commands)
    markDialogOpen('search')
    settle()
    await pressing
    expect(dialogs[lands]).not.toHaveBeenCalled()
  })
})

describe('F5 with another command on top', () => {
  it.each(WAITING)('drops $name', async ({ press, lands }) => {
    const { dialogs, commands } = rig()
    const pressing = [COPY.press(commands), press(commands)]
    settle()
    await Promise.all(pressing)
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
    expect(dialogs[lands]).not.toHaveBeenCalled()
    expect((dialogs.showTransfer.mock.calls[0] as [object])[0]).not.toHaveProperty('queuedOperations')
  })
})

describe.each(['copy', 'move', 'compress'] as const)('F2 while a %s waits', (operation) => {
  it('goes to the dialog with the operations before it', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = [commands.openTransferDialog(operation, BY_A_PERSON), commands.openMoveDialog(BY_A_PERSON)]
    expect(keys.hold(key('F2'))).toBe(true)
    pressing.push(commands.openCopyDialog(BY_A_PERSON))
    settle()
    await Promise.all(pressing)
    expect(dialogs.showTransfer).toHaveBeenCalledTimes(1)
    expect(dialogs.showTransfer).toHaveBeenCalledWith(
      expect.objectContaining({ queuedKey: 'F2', queuedOperations: ['move'] }),
    )
  })
})

describe.each([
  { name: 'New folder', open: 'openNewFolderDialog', lands: 'showNewFolder', preFill: 'doc' },
  { name: 'New file', open: 'openNewFileDialog', lands: 'showNewFile', preFill: 'doc.txt' },
] as const)('$name', ({ open, lands, preFill }) => {
  it('hands its dialog the name typed meanwhile', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = commands[open](BY_A_PERSON)
    for (const char of ['a', ' ', 'b']) expect(keys.hold(key(char))).toBe(true)
    settle()
    await pressing
    expect(dialogs[lands]).toHaveBeenCalledWith(expect.objectContaining({ typedName: 'a b', initialName: preFill }))
  })

  it('hands it none when nothing was typed', async () => {
    const { dialogs, commands } = rig()
    const pressing = commands[open](BY_A_PERSON)
    settle()
    await pressing
    expect((dialogs[lands].mock.calls[0] as [object])[0]).not.toHaveProperty('typedName')
  })

  it.each([
    { initiator: 'agent', mcpRequestId: 'r1' },
    { initiator: 'user', guard: true },
  ] as const)('holds no letters for a start by %o', async (args) => {
    const { dialogs, keys, commands } = rig()
    const pressing = commands[open](args)
    expect(keys.hold(key('a'))).toBe(false)
    settle()
    await pressing
    expect((dialogs[lands].mock.calls[0] as [object])[0]).not.toHaveProperty('typedName')
  })
})

describe('F8', () => {
  it('hands its dialog the Enter', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = TRASH.press(commands)
    keys.hold(key('Enter'))
    settle()
    await pressing
    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledWith(expect.objectContaining({ queuedKey: 'Enter' }))
  })

  it('hands its dialog the F2', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = TRASH.press(commands)
    expect(keys.hold(key('F2'))).toBe(true)
    settle()
    await pressing
    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledWith(expect.objectContaining({ queuedKey: 'F2' }))
  })

  it('swallows an Enter under a Shift still down from ⇧F8, and ends on such an Escape', async () => {
    const { dialogs, keys, commands } = rig()
    const pressing = TRASH.press(commands)
    expect(keys.hold(key('Enter', { shiftKey: true }))).toBe(true)
    settle()
    await pressing
    expect((dialogs.showDeleteConfirmation.mock.calls[0] as [object])[0]).not.toHaveProperty('queuedKey')

    const again = TRASH.press(commands)
    keys.hold(key('Escape', { shiftKey: true }))
    await again
    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledTimes(1)
  })

  it('ends on an Escape from a search-results pane too', async () => {
    spies.getSnapshot.mockReturnValue(snapshot([snapshotEntry()]))
    const access = buildAccess({
      paneRefs: { left: buildPaneRef({ currentPath: 'search-results://sr-1' }) },
      volumeIds: { left: 'search-results' },
      paths: { left: 'search-results://sr-1' },
      volumes: [volume()],
    })
    const { dialogs, keys, commands } = rig(access)
    const pressing = TRASH.press(commands)
    keys.hold(key('Escape'))
    await pressing
    expect(dialogs.showDeleteConfirmation).not.toHaveBeenCalled()
  })

  it("holds nothing for an agent's delete", async () => {
    const selected = buildPaneRef({ selectedIndices: [0] })
    const { dialogs, keys, commands } = rig(buildAccess({ paneRefs: { left: selected }, volumes: [volume()] }))
    const pressing = commands.openDeleteDialog({ permanent: false, initiator: 'agent', mcpRequestId: 'r1' })
    expect(keys.hold(key('Escape'))).toBe(false)
    settle()
    await pressing
    expect(dialogs.showDeleteConfirmation).toHaveBeenCalledTimes(1)
  })
})

describe('F2 on a folder, while the home-folder guard answers', () => {
  const FOLDER = { path: '/Users/x/dir/sub', volumeId: 'root' }

  it('ends on an Escape, so no editor opens, and keeps an Enter from opening the folder', async () => {
    const { keys, commands } = rig()
    const asking = commands.passesRenameHomeFolderGuard({ ...FOLDER, initiator: 'user' })
    expect(keys.hold(key('Enter'))).toBe(true)
    expect(keys.hold(key('Escape'))).toBe(true)
    expect(await asking).toBe(false)
    expect(await commands.passesRenameHomeFolderGuard({ ...FOLDER, initiator: 'user' })).toBe(true)
  })

  it("holds nothing for an agent's rename", async () => {
    const { keys, commands } = rig()
    const asking = commands.passesRenameHomeFolderGuard({ ...FOLDER, initiator: 'agent' })
    expect(keys.hold(key('Escape'))).toBe(false)
    expect(await asking).toBe(true)
  })

  it("opens the next folder's editor in a chained rename, whose last editor still counts as open", async () => {
    const { commands } = rig()
    markDialogOpen('rename')
    try {
      expect(await commands.passesRenameHomeFolderGuard({ ...FOLDER, initiator: 'user' })).toBe(true)
    } finally {
      markDialogClosed('rename')
    }
  })
})
