/**
 * #2285: ⌘A in a repo folder whose list kept changing said "nothing started", when nobody had
 * asked for anything to start. Selecting says what became of the selection; copying keeps its own words.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const ipc = vi.hoisted(() => ({ findFileIndices: vi.fn(), getFileAt: vi.fn(), getSelectionSnapshot: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', async () => ({
  asListingLookupError: (
    await vi.importActual<typeof import('#lib/tauri-commands/listing-gone.js')>('#lib/tauri-commands/listing-gone.js')
  ).asListingLookupError,
  ...ipc,
}))
const addToast = vi.hoisted(() => vi.fn())
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({ getShowVirtualGitPortal: () => true }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ error: vi.fn(), warn: vi.fn(), info: vi.fn(), debug: vi.fn() }),
}))

import { addToast as putUp, clearAllToasts, getToasts } from '#lib/ui/toast/toast-store.svelte.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { createSelectionState } from '../../selection/selection-state.svelte'
import { createBusyFolder } from './busy-folder.test-fixtures'
import { applyBesideOverlayRows } from './overlay-rows'
import { readCursorRow, readPressedRows, type PressedPane } from './pressed-rows'

const UPDATING = 'The list here is still updating, so your selection didn’t change. Try again in a moment.'
const NEVER_READY =
  'This folder’s list didn’t get ready in time, so your selection didn’t change. Open the folder again and retry.'

beforeEach(() => {
  vi.useFakeTimers()
})
afterEach(() => {
  vi.useRealTimers()
  vi.clearAllMocks()
})

/** A repo folder that changes under every look, its `Browse snapshots` row among the files. */
function busyRepo() {
  const folder = createBusyFolder({ names: ['Browse snapshots', 'config', 'data'], hasParent: true })
  folder.changeDuring('endless')
  ipc.findFileIndices.mockImplementation(folder.findFileIndices)
  ipc.getFileAt.mockResolvedValue({ name: 'Browse snapshots', iconId: 'restic:snapshots' })
  ipc.getSelectionSnapshot.mockImplementation(folder.getSelectionSnapshot)
  const selection = createSelectionState()
  selection.setSelectedIndices([2])
  const total = folder.pane.getEffectiveTotalCount()
  const press = (apply: (skip: Set<number>) => void) =>
    applyBesideOverlayRows(
      folder.rowState,
      {
        listingId: folder.pane.getListingId(),
        includeHidden: true,
        panePath: '/r',
        paneKind: 'local',
        hasParent: true,
      },
      apply,
    )
  return {
    folder,
    selection,
    selectAll: () =>
      press((skip) => {
        selection.selectAll(true, total, skip)
      }),
    invert: () =>
      press((skip) => {
        selection.invertSelection(true, total, skip)
      }),
  }
}

describe.each(['selectAll', 'invert'] as const)('%s in a folder whose rows never settle', (action) => {
  it('says the selection didn’t change, and it didn’t', async () => {
    const repo = busyRepo()
    const done = repo[action]()
    await vi.advanceTimersByTimeAsync(5000)
    await expect(done).resolves.toBe(false)
    expect(repo.selection.getSelectedIndices()).toEqual([2])
    expect(addToast).toHaveBeenCalledExactlyOnceWith(UPDATING, { level: 'info' })
  })

  it('says to open the folder again when nothing was changing and the list never got ready', async () => {
    const repo = busyRepo()
    repo.folder.rowState.beginAsyncWork()
    const done = repo[action]()
    await vi.advanceTimersByTimeAsync(5000)
    await expect(done).resolves.toBe(false)
    expect(addToast).toHaveBeenCalledExactlyOnceWith(
      NEVER_READY,
      expect.objectContaining({ level: 'warn', timeoutMs: 15_000 }),
    )
  })
})

describe('a press on rows that never settle', () => {
  const refused = () => {
    const { folder } = busyRepo()
    const pane = { ...folder.pane, getLastSequence: () => -1 } as PressedPane
    const read = () => folder.getSelectionSnapshot(folder.pane.getListingId(), true, [], -1)
    return { pane, read }
  }

  it('says of a copy, as ever, that nothing started', async () => {
    const { pane, read } = refused()
    const pressed = readPressedRows({ ...pane, getSelectedIndices: () => [2] }, read, { cursorFallback: true })
    await vi.advanceTimersByTimeAsync(5000)
    await expect(pressed).resolves.toEqual({ kind: 'refused' })
    expect(addToast).toHaveBeenCalledExactlyOnceWith(
      'The list here is still updating, so nothing started. Try again in a moment.',
      { level: 'info' },
    )
  })

  it('says of “select all of the same kind” that the selection didn’t change', async () => {
    const { pane, read } = refused()
    const pressed = readCursorRow({ ...pane, getCursorIndex: () => 2 }, read, { announce: 'selection' })
    await vi.advanceTimersByTimeAsync(5000)
    await expect(pressed).resolves.toEqual({ kind: 'refused' })
    expect(addToast).toHaveBeenCalledExactlyOnceWith(UPDATING, { level: 'info' })
  })
})

describe('“open the folder again”, once the rows are ready', () => {
  beforeEach(() => {
    clearAllToasts()
    putUp(NEVER_READY, nextStepToast('rows-never-ready'))
  })

  /** The same folder, holding still. */
  function calmFolder() {
    const folder = createBusyFolder({ names: ['config', 'data'], hasParent: true })
    ipc.findFileIndices.mockImplementation(folder.findFileIndices)
    return folder
  }

  it('goes when a select all works', async () => {
    const folder = calmFolder()
    const where = {
      listingId: folder.pane.getListingId(),
      includeHidden: true,
      panePath: '/r',
      paneKind: 'local' as const,
      hasParent: true,
    }
    await expect(applyBesideOverlayRows(folder.rowState, where, () => {})).resolves.toBe(true)
    expect(getToasts()).toEqual([])
  })

  it('goes when a press reads its rows', async () => {
    const folder = calmFolder()
    const pane = { ...folder.pane, getCursorIndex: () => 1, getLastSequence: () => 0 }
    await expect(readCursorRow(pane, () => Promise.resolve('read'))).resolves.toMatchObject({ kind: 'read' })
    expect(getToasts()).toEqual([])
  })
})
