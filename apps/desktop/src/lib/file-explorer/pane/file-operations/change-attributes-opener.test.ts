/**
 * The Change attributes opener: it reads the press's paths once for the confirm, hands the dialog
 * a read over the same press, and answers the one pane with no listing to read in an alert.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const mocks = vi.hoisted(() => ({
  blocked: false,
  answers: [] as { requestId: string | undefined; opened: boolean }[],
  refusals: [] as string[],
  hasBackendListing: true,
  pressed: null as unknown,
  cursorRow: {
    kind: 'read',
    value: { paths: ['/d/a.txt'], fileCount: 1, folderCount: 0 },
    onSelection: false,
  },
  overviewScopes: [] as string[],
  /** Whether each selection read would have taken the cursor row with nothing selected. */
  cursorFallbacks: [] as boolean[],
}))
vi.mock('./operation-start-gate', () => ({
  operationStartIsBlocked: () => mocks.blocked,
  answeringDialogOpen: async (requestId: string | undefined, open: () => Promise<boolean>) => {
    mocks.answers.push({ requestId, opened: await open() })
  },
  refuseOpening: (requestId: string | undefined, refusal: { kind: string }, tellPerson: () => void) => {
    if (requestId === undefined) tellPerson()
    else mocks.refusals.push(refusal.kind)
  },
}))
vi.mock('../volume/volume-capabilities', () => ({
  capabilitiesForPane: () => ({ hasBackendListing: mocks.hasBackendListing }),
}))
vi.mock('../listing/pressed-rows', () => ({
  readPressedRows: (_pane: unknown, _read: unknown, options: { cursorFallback: boolean }) => {
    mocks.cursorFallbacks.push(options.cursorFallback)
    return Promise.resolve(mocks.pressed)
  },
  readCursorRow: () => Promise.resolve(mocks.cursorRow),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ getDeleteSelection: vi.fn() }))
vi.mock('#lib/file-operations/attributes/overview-read.js', () => ({
  overviewReadForPress: (_pane: unknown, _volumeId: string, _hidden: boolean, scope: string) => {
    mocks.overviewScopes.push(scope)
    return 'the-read'
  },
}))

import { openChangeAttributesDialog } from './change-attributes-opener'
import { createPendingPressKeys } from './pending-press-keys'
import type { PaneAccess } from '../pane-access'

function rig() {
  const dialogs = { showAlert: vi.fn(), showChangeAttributes: vi.fn() }
  const access = {
    getFocusedPane: () => 'left',
    getPaneRef: () => ({ getListingId: () => 'listing-1' }),
    getPaneVolumeId: () => 'root',
    getPanePath: () => '/d',
    getShowHiddenFiles: () => false,
  } as unknown as PaneAccess
  return { dialogs, access }
}

const BY_A_PERSON = { initiator: 'user' } as const

beforeEach(() => {
  mocks.blocked = false
  mocks.answers = []
  mocks.refusals = []
  mocks.hasBackendListing = true
  mocks.overviewScopes = []
  mocks.cursorFallbacks = []
  mocks.pressed = {
    kind: 'read',
    value: { paths: ['/d/a.txt', '/d/sub'], fileCount: 1, folderCount: 1 },
    onSelection: true,
  }
  mocks.cursorRow = {
    kind: 'read',
    value: { paths: ['/d/a.txt'], fileCount: 1, folderCount: 0 },
    onSelection: false,
  }
})

describe('openChangeAttributesDialog', () => {
  it('opens on the press’s paths and counts, with a read over the same press', async () => {
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), BY_A_PERSON)

    expect(dialogs.showChangeAttributes).toHaveBeenCalledExactlyOnceWith({
      sourcePaneSide: 'left',
      read: 'the-read',
      sourcePaths: ['/d/a.txt', '/d/sub'],
      sourceFolderPath: '/d',
      sourceVolumeId: 'root',
      fileCount: 1,
      folderCount: 1,
      initiator: 'user',
    })
  })

  it('has the dialog describe what the change goes to: the selection it read, else the cursor row', async () => {
    const { dialogs, access } = rig()
    const keys = createPendingPressKeys()

    await openChangeAttributesDialog(access, dialogs as never, keys, BY_A_PERSON)
    mocks.pressed = mocks.cursorRow
    await openChangeAttributesDialog(access, dialogs as never, keys, BY_A_PERSON)

    expect(mocks.overviewScopes).toEqual(['selection', 'cursor'])
  })

  it('says why in an alert on a pane with no listing to read (the search results)', async () => {
    mocks.hasBackendListing = false
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), BY_A_PERSON)

    expect(dialogs.showAlert).toHaveBeenCalledOnce()
    expect(dialogs.showChangeAttributes).not.toHaveBeenCalled()
  })

  it('opens nothing while another operation dialog blocks a start', async () => {
    mocks.blocked = true
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), BY_A_PERSON)

    expect(dialogs.showChangeAttributes).not.toHaveBeenCalled()
  })

  it('opens on the tool’s pane with its prefill, armed, and answers the round trip', async () => {
    const { dialogs, access } = rig()
    const prefill = {
      modeOn: 0o100,
      modeOff: 0,
      flagsOn: [],
      flagsOff: [],
      dosOn: [],
      dosOff: [],
      smartExecute: false,
      inside: null,
    }

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), {
      pane: 'right',
      prefill,
      mcpRequestId: 'req-1',
      initiator: 'agent',
      guard: true,
    })

    expect(dialogs.showChangeAttributes).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ sourcePaneSide: 'right', prefill, initiator: 'agent', guard: true }),
    )
    expect(mocks.answers).toEqual([{ requestId: 'req-1', opened: true }])
  })

  it('takes the cursor row for a person with nothing selected, and never for a tool (#2369)', async () => {
    const { dialogs, access } = rig()
    const keys = createPendingPressKeys()

    await openChangeAttributesDialog(access, dialogs as never, keys, BY_A_PERSON)
    await openChangeAttributesDialog(access, dialogs as never, keys, { mcpRequestId: 'req-3', initiator: 'agent' })

    expect(mocks.cursorFallbacks).toEqual([true, false])
  })

  it('refuses the tool, with no alert, on a pane with no listing to read', async () => {
    mocks.hasBackendListing = false
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), {
      mcpRequestId: 'req-2',
      initiator: 'agent',
    })

    expect(dialogs.showAlert).not.toHaveBeenCalled()
    expect(mocks.refusals).toEqual(['source'])
    expect(mocks.answers).toEqual([{ requestId: 'req-2', opened: false }])
  })

  it('opens on the cursor row alone, whatever is selected, for a press about one item', async () => {
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), {
      ...BY_A_PERSON,
      cursorPath: '/d/a.txt',
    })

    expect(dialogs.showChangeAttributes).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ sourcePaths: ['/d/a.txt'], fileCount: 1, folderCount: 0 }),
    )
    expect(mocks.overviewScopes).toEqual(['cursor'])
  })

  it('opens nothing once the cursor left the item the press named', async () => {
    mocks.cursorRow = { kind: 'read', value: { paths: ['/d/b.txt'], fileCount: 1, folderCount: 0 }, onSelection: false }
    const { dialogs, access } = rig()

    await openChangeAttributesDialog(access, dialogs as never, createPendingPressKeys(), {
      ...BY_A_PERSON,
      cursorPath: '/d/a.txt',
    })

    expect(dialogs.showChangeAttributes).not.toHaveBeenCalled()
  })
})
