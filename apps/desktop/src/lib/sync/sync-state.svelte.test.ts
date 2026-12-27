/**
 * Synchronize folders' session state: opening walks then adopts the comparison, options and
 * filters reach the backend, a row key sends each row's action (and words a refusal), Start
 * names who started it and keeps Start blocked on a guard refusal, and closing ends the session.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { SyncActionChanged, SyncReady, SyncReview, SyncRow } from '#lib/tauri-commands/sync.js'

const { ipc } = vi.hoisted(() => ({
  ipc: {
    syncOpen: vi.fn(),
    syncWaitReady: vi.fn(),
    syncCancel: vi.fn(),
    syncClose: vi.fn(),
    syncGetRows: vi.fn(),
    syncSetExpanded: vi.fn(),
    syncSetFilters: vi.fn(),
    syncSetAction: vi.fn(),
    syncResetAction: vi.fn(),
    syncSetOptions: vi.fn(),
    syncCompareContents: vi.fn(),
    syncSummary: vi.fn(),
    syncStart: vi.fn(),
    onSyncWalkProgress: vi.fn(),
    onSyncContentProgress: vi.fn(),
    getSyncPresets: vi.fn(),
    saveSyncPreset: vi.fn(),
    deleteSyncPreset: vi.fn(),
    renameSyncPreset: vi.fn(),
    moveSyncPreset: vi.fn(),
    getSyncLastSettings: vi.fn(),
    saveSyncLastSettings: vi.fn(),
  },
}))
vi.mock('#lib/tauri-commands/sync.js', () => ipc)
const { connectDirectly } = vi.hoisted(() => ({ connectDirectly: vi.fn() }))
vi.mock('#lib/file-explorer/network/direct-connect.js', () => ({ connectDirectly }))

import { FILTER_DEBOUNCE_MS, createSyncState } from './sync-state.svelte'
import { actionFor } from './row-actions'
import { ALL_FILTERS, nextCompareBy } from './sync-options'
import type { SyncDialogRequest } from './sync-trigger.svelte'

const group = { files: 0, folders: 0, bytes: 0 }
const review: SyncReview = {
  summary: {
    olderOverwritesNewer: group,
    overwrites: group,
    copiesToRight: { files: 2, folders: 0, bytes: 10 },
    copiesToLeft: group,
    trashLeft: group,
    trashRight: group,
    permanentLeft: group,
    permanentRight: group,
    undecided: 0,
  },
  guards: { refusals: [], warnings: [] },
  deletes: { left: 'trash', right: 'permanent' },
  planRevision: 1,
}
const counts = { leftToRight: 2, equal: 1, differs: 0, rightToLeft: 0, duplicates: 1, singles: 2, contentPending: 0 }
const ready = (totalRows = 3): { ok: true; value: SyncReady } => ({
  ok: true,
  value: { generation: 4, totalRows, counts, review },
})

function row(itemId: number, patch: Partial<SyncRow> = {}): SyncRow {
  return {
    itemId,
    depth: 0,
    isFolder: false,
    expanded: false,
    hasChildren: false,
    name: `file_${String(itemId)}.txt`,
    left: { name: `file_${String(itemId)}.txt`, size: 5, mtime: 1_700_000_000, kind: 'file', holdsUnlisted: false },
    right: null,
    verdict: 'leftOnly',
    action: 'copyToRight',
    defaultAction: 'copyToRight',
    userChanged: false,
    isUndecided: false,
    choices: [patch.action ?? 'copyToRight', 'skip'],
    undecidedReason: null,
    ...patch,
  }
}

/** `sync_set_action`'s answer. */
function changedAnswer(patch: Partial<SyncActionChanged> = {}): SyncActionChanged {
  return { changed: { from: 0, to: 1 }, totalRows: 3, ...patch }
}

const request: SyncDialogRequest = {
  left: { volumeId: 'root', path: '/tmp/test_left' },
  right: { volumeId: 'root', path: '/tmp/test_right' },
  proposal: null,
  initiator: 'user',
  guard: false,
}

function make(over: Partial<SyncDialogRequest> = {}) {
  return createSyncState({
    request: { ...request, ...over },
    includeHiddenDefault: false,
    progressIntervalMs: () => 200,
  })
}

async function settle(): Promise<void> {
  for (let i = 0; i < 12; i++) await Promise.resolve()
}

describe('createSyncState', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.useRealTimers()
    ipc.onSyncWalkProgress.mockResolvedValue(() => {})
    ipc.onSyncContentProgress.mockResolvedValue(() => {})
    ipc.syncOpen.mockResolvedValue({ ok: true, value: { sessionId: 's1' } })
    ipc.syncWaitReady.mockResolvedValue(ready())
    ipc.syncGetRows.mockResolvedValue({
      ok: true,
      value: { generation: 4, totalRows: 3, rows: [row(0), row(1), row(2)] },
    })
    ipc.syncSummary.mockResolvedValue({ ok: true, value: review })
    ipc.syncCancel.mockResolvedValue({ ok: true, value: false })
    ipc.syncClose.mockResolvedValue(true)
    ipc.getSyncPresets.mockResolvedValue([])
    ipc.getSyncLastSettings.mockResolvedValue(null)
    ipc.saveSyncLastSettings.mockResolvedValue(undefined)
  })

  it('opens compare-only on the two folders with the default options, then adopts the comparison', async () => {
    const tool = make()
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(
      request.left,
      request.right,
      'compareOnly',
      {
        by: 'dateAndSize',
        toleranceSecs: 2,
        ignoreHourShift: false,
        timeOffsetSecs: 0,
        subfolders: true,
        includeHidden: false,
        filter: { include: [], exclude: [] },
      },
      null,
    )
    expect(tool.phase).toBe('ready')
    expect(tool.counts).toEqual(counts)
    expect(tool.grid.count).toBe(3)
    expect(tool.review).toEqual(review)
  })

  it('merges a tool’s partial options over the defaults', async () => {
    const tool = make({ mode: 'mirrorRight', options: { by: 'sizeOnly', filter: { include: ['*.txt'] } } })
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(
      request.left,
      request.right,
      'mirrorRight',
      expect.objectContaining({ by: 'sizeOnly', subfolders: true, filter: { include: ['*.txt'], exclude: [] } }),
      null,
    )
    expect(tool.filterText).toBe('*.txt')
  })

  it('shows a side it can’t read in the list’s place', async () => {
    ipc.syncWaitReady.mockResolvedValue({
      ok: false,
      error: { type: 'rootUnreadable', side: 'right', error: { type: 'notFound' } },
    })
    const tool = make()
    await tool.open()
    expect(tool.phase).toBe('failed')
    expect(tool.failure?.type).toBe('rootUnreadable')
  })

  it('sends a changed option at once, and the filter field after it rests', async () => {
    vi.useFakeTimers()
    ipc.syncSetOptions.mockResolvedValue(ready())
    const tool = make()
    await tool.open()
    tool.setOptions({ by: 'sizeOnly' })
    await settle()
    expect(ipc.syncSetOptions).toHaveBeenLastCalledWith(
      's1',
      'compareOnly',
      expect.objectContaining({ by: 'sizeOnly' }),
    )
    tool.setFilterText('*.jpg, !*.tmp')
    expect(ipc.syncSetOptions).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(FILTER_DEBOUNCE_MS)
    await settle()
    expect(ipc.syncSetOptions).toHaveBeenLastCalledWith(
      's1',
      'compareOnly',
      expect.objectContaining({ filter: { include: ['*.jpg'], exclude: ['*.tmp'] } }),
    )
  })

  it('⌘B steps Compare by through the dropdown’s order and wraps', async () => {
    expect(nextCompareBy('dateAndSize')).toBe('sizeOnly')
    expect(nextCompareBy('sizeOnly')).toBe('content')
    expect(nextCompareBy('content')).toBe('dateAndSize')
    ipc.syncSetOptions.mockResolvedValue(ready())
    const tool = make()
    await tool.open()
    tool.cycleCompareBy()
    await settle()
    expect(tool.options.by).toBe('sizeOnly')
    expect(ipc.syncSetOptions).toHaveBeenLastCalledWith(
      's1',
      'compareOnly',
      expect.objectContaining({ by: 'sizeOnly' }),
    )
  })

  it('runs the content pass by itself when comparing by content', async () => {
    ipc.syncWaitReady.mockResolvedValue({
      ok: true,
      value: { totalRows: 3, counts: { ...counts, contentPending: 4 }, review },
    })
    ipc.syncCompareContents.mockResolvedValue(ready())
    const tool = make({ options: { by: 'content' } })
    await tool.open()
    expect(ipc.syncCompareContents).toHaveBeenCalledWith('s1')
    expect(tool.phase).toBe('ready')
  })

  it('toggles a show filter through the backend, which answers the new size', async () => {
    ipc.syncSetFilters.mockResolvedValue({ ok: true, value: { totalRows: 1, counts } })
    const tool = make()
    await tool.open()
    await tool.toggleFilter('equal')
    expect(ipc.syncSetFilters).toHaveBeenCalledWith('s1', expect.objectContaining({ equal: false, leftToRight: true }))
    expect(tool.grid.count).toBe(1)
  })

  it('sets a row key’s action on every selected row and refreshes the review', async () => {
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    const tool = make({ mode: 'bothWays' })
    await tool.open()
    tool.grid.setCursor(0)
    tool.grid.extend(1)
    const outcome = await tool.act('skip')
    expect(ipc.syncSetAction.mock.calls).toEqual([
      ['s1', 4, 0, 'skip'],
      ['s1', 4, 1, 'skip'],
    ])
    expect(outcome).toEqual({ applied: 2, action: 'skip', refusal: null })
    expect(ipc.syncSummary).toHaveBeenCalled()
  })

  it('cycles the cursor row to its next choice, and the selection with a clicked row', async () => {
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    const tool = make({ mode: 'bothWays' })
    await tool.open()
    tool.grid.setCursor(1)
    expect(await tool.act('cycle')).toEqual({ applied: 1, action: 'skip', refusal: null })
    expect(ipc.syncSetAction.mock.calls).toEqual([['s1', 4, 1, 'skip']])

    ipc.syncSetAction.mockClear()
    tool.grid.setCursor(0)
    tool.grid.extend(1)
    tool.grid.extend(1)
    // A click on row 2's arrow: every selected row takes row 2's next choice.
    await tool.act('cycle', 2)
    expect(ipc.syncSetAction.mock.calls).toEqual([
      ['s1', 4, 0, 'skip'],
      ['s1', 4, 1, 'skip'],
      ['s1', 4, 2, 'skip'],
    ])
  })

  it('cycles back to the plan as a reset', async () => {
    ipc.syncGetRows.mockResolvedValue({
      ok: true,
      value: {
        generation: 4,
        totalRows: 1,
        rows: [row(0, { action: 'skip', userChanged: true, choices: ['skip', 'copyToRight'] })],
      },
    })
    ipc.syncResetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    const tool = make({ mode: 'bothWays' })
    await tool.open()
    const outcome = await tool.act('cycle')
    expect(ipc.syncResetAction).toHaveBeenCalledWith('s1', 4, 0)
    expect(ipc.syncSetAction).not.toHaveBeenCalled()
    expect(outcome.action).toBeNull()
  })

  it('sends every pick under the rows’ generation and keeps the mode', async () => {
    ipc.syncGetRows.mockResolvedValue({
      ok: true,
      value: {
        generation: 4,
        totalRows: 2,
        rows: [0, 1].map((id) =>
          row(id, {
            left: null,
            right: row(0).left,
            action: 'nothing',
            defaultAction: 'nothing',
            choices: ['nothing', 'deleteRight'],
          }),
        ),
      },
    })
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    ipc.syncWaitReady.mockResolvedValue(ready(2))
    const tool = make({ mode: 'updateRight' })
    await tool.open()
    tool.grid.selectAll()
    const outcome = await tool.act('delete')
    expect(ipc.syncSetAction.mock.calls).toEqual([
      ['s1', 4, 0, 'deleteRight'],
      ['s1', 4, 1, 'deleteRight'],
    ])
    expect(outcome.applied).toBe(2)
    expect(tool.mode).toBe('updateRight')
    expect(ipc.syncSetOptions).not.toHaveBeenCalled()
  })

  it('reads the mode’s deviation off the review', async () => {
    const tool = make({ mode: 'updateRight' })
    await tool.open()
    expect(tool.modeDeviation).toBeNull()
    const deviation = { mode: 'updateRight', removes: 2, copiesToLeft: 0, unmirrored: 0 } as const
    ipc.syncSummary.mockResolvedValue({
      ok: true,
      value: { ...review, guards: { refusals: [], warnings: [{ type: 'modeDeviation', ...deviation }] } },
    })
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    await tool.act('delete')
    expect(tool.modeDeviation).toEqual({ type: 'modeDeviation', ...deviation })
  })

  it('words a refused action for the dialog to show in place, keeping the row and the status slot', async () => {
    ipc.syncSetAction.mockResolvedValue({
      ok: false,
      error: { type: 'actionRefused', refusal: { type: 'noEntry', side: 'right' } },
    })
    const tool = make({ mode: 'mirrorRight' })
    await tool.open()
    const outcome = await tool.act('copyToLeft')
    expect(outcome.applied).toBe(0)
    expect(outcome.refusal).toBe('There’s nothing on the right to act on.')
    // A refusal is about the last press, not a lasting state: the dialog shows it as a transient
    // tooltip on the row, never in the status slot.
    expect(tool.notice).toBeNull()
  })

  it('answers a folder that won’t open for the dialog to show in place, leaving the status slot alone', async () => {
    const tool = make({ mode: 'bothWays' })
    await tool.open()
    const held = await tool.grid.ensureRow(0)
    const folder: SyncRow = { ...(held as SyncRow), isFolder: true, hasChildren: true, expanded: false }
    ipc.syncSetExpanded.mockResolvedValue({ ok: false, error: { type: 'internal', detail: '' } })
    const problem = await tool.setExpanded(folder, true)
    expect(problem).not.toBeNull()
    expect(tool.notice).toBeNull()
  })

  it('stops a change to several rows on a stale answer, rereads the rows, and says why', async () => {
    ipc.syncSetAction.mockResolvedValue({ ok: false, error: { type: 'staleRows' } })
    ipc.syncSetFilters.mockResolvedValue({ ok: true, value: { totalRows: 3, counts } })
    const tool = make({ mode: 'bothWays' })
    await tool.open()
    tool.grid.setCursor(0)
    tool.grid.extend(1)
    tool.grid.extend(1)
    const outcome = await tool.act('skip')
    expect(ipc.syncSetAction.mock.calls).toEqual([['s1', 4, 0, 'skip']])
    expect(outcome.applied).toBe(0)
    expect(outcome.refusal).toBe(
      'The list changed while that was being applied, so Cmdr stopped there. Check the rows and try again.',
    )
    expect(tool.notice).toBeNull()
    expect(ipc.syncSetFilters).toHaveBeenCalled()
    expect(ipc.syncSummary).toHaveBeenCalled()
  })

  it('shows the new review instead of starting when it changed since it was shown', async () => {
    const changed: SyncReview = { ...review, deletes: { left: 'trash', right: 'keepInDatedFolder' } }
    ipc.syncStart.mockResolvedValue({ ok: false, error: { type: 'reviewChanged', review: changed } })
    const tool = make({ mode: 'mirrorRight' })
    await tool.open()
    await tool.goToReview()
    expect(await tool.start()).toBeNull()
    expect(tool.step).toBe('review')
    expect(tool.review).toEqual(changed)
    expect(tool.notice).toContain('Something changed since you opened this review')
  })

  it('deletes on the side that has the entry, and on the right where both do', () => {
    expect(actionFor('delete', row(0))).toBe('deleteLeft')
    expect(actionFor('delete', row(0, { left: null, right: row(0).left }))).toBe('deleteRight')
    expect(actionFor('delete', row(0, { right: row(0).left }))).toBe('deleteRight')
    expect(actionFor('reverse', row(0))).toBe('copyToLeft')
    expect(actionFor('reverse', row(0, { action: 'deleteRight' }))).toBe('copyToLeft')
    expect(actionFor('reverse', row(0, { action: 'nothing' }))).toBeNull()
  })

  it('opens the review only outside compare-only', async () => {
    const compareOnly = make()
    await compareOnly.open()
    await compareOnly.goToReview()
    expect(compareOnly.step).toBe('grid')
    const mirror = make({ mode: 'mirrorRight' })
    await mirror.open()
    await mirror.goToReview()
    expect(mirror.step).toBe('review')
  })

  it('keeps Start refused with the guards’ reasons', async () => {
    ipc.syncStart.mockResolvedValue({
      ok: false,
      error: { type: 'guardRefused', refusals: [{ type: 'emptySideWouldMirror', side: 'left' }] },
    })
    const tool = make({ mode: 'mirrorRight' })
    await tool.open()
    await tool.goToReview()
    expect(await tool.start()).toBeNull()
    expect(tool.review?.guards.refusals).toEqual([{ type: 'emptySideWouldMirror', side: 'left' }])
    expect(tool.notice).toContain('is empty')
  })

  it('goes on past hidden links only once the person says so, and compares again once connected', async () => {
    const doubt = {
      type: 'folders_may_be_links' as const,
      path: '/mnt/share/album',
      volumeId: 'smb-1',
      share: 'share',
      why: 'notReachable' as const,
    }
    ipc.syncStart.mockResolvedValue({ ok: false, error: { type: 'couldntStart', error: doubt } })
    const tool = make({ mode: 'mirrorRight' })
    await tool.open()
    await tool.goToReview()

    expect(await tool.start()).toBeNull()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('s1', 200, false, null)
    expect(tool.hiddenLinks).toEqual(doubt)
    expect(tool.notice).toContain('shows links to other folders as ordinary folders')

    // The press connects, and only a connection reads the folders again.
    const opened = ipc.syncOpen.mock.calls.length
    tool.connectAndReviewAgain()
    expect(connectDirectly).toHaveBeenCalledWith(expect.objectContaining({ volumeId: 'smb-1', shareName: 'share' }))
    expect(ipc.syncOpen).toHaveBeenCalledTimes(opened)
    const { onConnected } = connectDirectly.mock.lastCall?.[0] as { onConnected: () => void }
    onConnected()
    await vi.waitFor(() => {
      expect(ipc.syncOpen).toHaveBeenCalledTimes(opened + 1)
      expect(tool.step).toBe('review')
    })
    expect(tool.hiddenLinks).toBeNull()

    await tool.start(true)
    expect(ipc.syncStart).toHaveBeenLastCalledWith('s1', 200, true, null)
  })

  it('starts without naming who started it: the backend session decides', async () => {
    const started = { operationId: 'op-1', partOperationIds: [], changedSinceComparison: 0, heldBack: 0 }
    ipc.syncStart.mockResolvedValue({ ok: true, value: started })
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: changedAnswer() })
    const agent = make({ mode: 'mirrorRight', initiator: 'agent', guard: true })
    await agent.open()
    expect(ipc.syncOpen).toHaveBeenLastCalledWith(request.left, request.right, 'mirrorRight', expect.anything(), null)
    await agent.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('s1', 200, false, null)
    await agent.act('skip')
    await agent.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('s1', 200, false, null)
  })

  it('ends the session on close, cancelling first', async () => {
    const tool = make()
    await tool.open()
    tool.dispose()
    await settle()
    expect(ipc.syncCancel).toHaveBeenCalledWith('s1')
    expect(ipc.syncClose).toHaveBeenCalledWith('s1')
  })

  it('closes a session that lands after the dialog closed', async () => {
    let answer: (value: unknown) => void = () => {}
    ipc.syncOpen.mockReturnValue(new Promise((resolve) => (answer = resolve)))
    const tool = make()
    const opening = tool.open()
    await settle()
    expect(ipc.syncOpen).toHaveBeenCalled()
    tool.dispose()
    answer({ ok: true, value: { sessionId: 'late' } })
    await opening
    expect(ipc.syncClose).toHaveBeenCalledWith('late')
    expect(ipc.syncWaitReady).not.toHaveBeenCalled()
  })

  it('makes an updated preset the loaded one, as Multi-rename does', async () => {
    const saved = { id: 'p1', name: 'Documents to NAS', mode: 'mirrorRight' as const }
    ipc.getSyncPresets.mockResolvedValue([saved])
    ipc.saveSyncPreset.mockResolvedValue({ ok: true, value: [saved] })
    const tool = make()
    await tool.open()
    await tool.loadPresets()
    expect(tool.loadedPresetId).toBeNull()
    await tool.updatePreset('p1')
    expect(tool.loadedPresetId).toBe('p1')
  })

  it('builds a row’s path from the folders above it, per side', async () => {
    ipc.syncGetRows.mockResolvedValue({
      ok: true,
      value: {
        generation: 4,
        totalRows: 3,
        rows: [
          row(0, {
            isFolder: true,
            name: 'docs',
            left: { name: 'docs', size: null, mtime: null, kind: 'dir', holdsUnlisted: false },
            right: { name: 'Docs', size: null, mtime: null, kind: 'dir', holdsUnlisted: false },
          }),
          row(1, {
            depth: 1,
            name: 'a.txt',
            left: { name: 'a.txt', size: 1, mtime: 1, kind: 'file', holdsUnlisted: false },
            right: { name: 'A.txt', size: 1, mtime: 1, kind: 'file', holdsUnlisted: false },
          }),
          row(2, { depth: 0 }),
        ],
      },
    })
    const tool = make()
    await tool.open()
    expect(await tool.pathOf(1, 'left')).toBe('/tmp/test_left/docs/a.txt')
    expect(await tool.pathOf(1, 'right')).toBe('/tmp/test_right/Docs/A.txt')
    expect(await tool.pathOf(0, 'left')).toBeNull()
    expect(await tool.pathOf(2, 'right')).toBeNull()
  })

  it('hands Compare by content a file pair’s two paths, each with its own side’s volume and spelling', async () => {
    ipc.syncGetRows.mockResolvedValue({
      ok: true,
      value: {
        generation: 4,
        totalRows: 3,
        rows: [
          row(0, {
            isFolder: true,
            name: 'docs',
            left: { name: 'docs', size: null, mtime: null, kind: 'dir', holdsUnlisted: false },
            right: { name: 'Docs', size: null, mtime: null, kind: 'dir', holdsUnlisted: false },
          }),
          row(1, {
            depth: 1,
            name: 'a.txt',
            left: { name: 'a.txt', size: 1, mtime: 1, kind: 'file', holdsUnlisted: false },
            right: { name: 'A.txt', size: 2, mtime: 1, kind: 'file', holdsUnlisted: false },
          }),
          row(2, { depth: 0 }),
        ],
      },
    })
    const tool = make({ right: { volumeId: 'smb-testnas.local', path: '/backup' } })
    await tool.open()
    expect(await tool.compareInputsOf(1)).toEqual({
      left: { path: '/tmp/test_left/docs/a.txt', volumeId: 'root' },
      right: { path: '/backup/Docs/A.txt', volumeId: 'smb-testnas.local' },
    })
    // A folder pair, and a file on one side only, have nothing to compare.
    expect(await tool.compareInputsOf(0)).toBeNull()
    expect(await tool.compareInputsOf(2)).toBeNull()
  })
})

describe('the last settings', () => {
  const remembered = {
    mode: 'bothWays' as const,
    options: {
      by: 'sizeOnly' as const,
      toleranceSecs: 2,
      ignoreHourShift: true,
      timeOffsetSecs: 3600,
      subfolders: false,
      includeHidden: false,
      filter: { include: ['*.jpg'], exclude: ['*.tmp'] },
    },
    filters: {
      leftToRight: true,
      equal: false,
      differs: true,
      rightToLeft: true,
      duplicates: true,
      singles: true,
    },
  }

  function makeWith(over: Partial<SyncDialogRequest> = {}, includeHiddenDefault = true) {
    return createSyncState({ request: { ...request, ...over }, includeHiddenDefault, progressIntervalMs: () => 200 })
  }

  beforeEach(() => {
    vi.clearAllMocks()
    vi.useRealTimers()
    ipc.onSyncWalkProgress.mockResolvedValue(() => {})
    ipc.onSyncContentProgress.mockResolvedValue(() => {})
    ipc.syncOpen.mockResolvedValue({ ok: true, value: { sessionId: 's1' } })
    ipc.syncWaitReady.mockResolvedValue(ready())
    ipc.syncSetFilters.mockResolvedValue({ ok: true, value: { totalRows: 3, counts } })
    ipc.syncSetOptions.mockResolvedValue(ready())
    ipc.syncCancel.mockResolvedValue({ ok: true, value: false })
    ipc.syncClose.mockResolvedValue(true)
    ipc.getSyncLastSettings.mockResolvedValue(remembered)
    ipc.saveSyncLastSettings.mockResolvedValue(undefined)
  })

  it('a request that names its show filters lists every row, whatever the last sync left out', async () => {
    ipc.getSyncLastSettings.mockResolvedValue({ ...remembered, filters: { ...ALL_FILTERS, singles: false } })
    const tool = make({ mode: 'mirrorRight', filters: ALL_FILTERS })
    await tool.open()
    expect(tool.filters).toEqual(ALL_FILTERS)
    expect(ipc.syncSetFilters).not.toHaveBeenCalled()
  })

  it('opens with the remembered mode, options, and show filters, over the pane’s hidden files', async () => {
    const tool = makeWith()
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(request.left, request.right, 'bothWays', remembered.options, null)
    expect(tool.mode).toBe('bothWays')
    expect(tool.filterText).toBe('*.jpg, !*.tmp')
    expect(tool.filters).toEqual(remembered.filters)
    expect(ipc.syncSetFilters).toHaveBeenCalledWith('s1', remembered.filters)
  })

  it('starts Hidden files from the pane while nothing is remembered', async () => {
    ipc.getSyncLastSettings.mockResolvedValue(null)
    const tool = makeWith()
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(
      request.left,
      request.right,
      'compareOnly',
      expect.objectContaining({ includeHidden: true, subfolders: true }),
      null,
    )
  })

  it('merges a tool’s mode and options over the remembered settings', async () => {
    const tool = makeWith({ initiator: 'agent', mode: 'mirrorRight', options: { by: 'content' } })
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(
      request.left,
      request.right,
      'mirrorRight',
      { ...remembered.options, by: 'content' },
      null,
    )
    expect(tool.filters).toEqual(remembered.filters)
  })

  it('doesn’t save a proposal nobody changed, nor a dialog left as it opened', async () => {
    const agent = makeWith({ initiator: 'agent', mode: 'mirrorRight' })
    await agent.open()
    agent.dispose()
    const person = makeWith()
    await person.open()
    person.dispose()
    expect(ipc.saveSyncLastSettings).not.toHaveBeenCalled()
  })

  it('saves every knob on close once the person changed one', async () => {
    const tool = makeWith({ initiator: 'agent', mode: 'mirrorRight' })
    await tool.open()
    await tool.toggleFilter('singles')
    tool.dispose()
    expect(ipc.saveSyncLastSettings).toHaveBeenCalledWith({
      mode: 'mirrorRight',
      options: remembered.options,
      filters: { ...remembered.filters, singles: false },
    })
  })

  it('saves a changed mode and option', async () => {
    const tool = makeWith()
    await tool.open()
    tool.setMode('updateRight')
    tool.setOptions({ subfolders: true })
    tool.dispose()
    expect(ipc.saveSyncLastSettings).toHaveBeenCalledWith(
      expect.objectContaining({ mode: 'updateRight', options: { ...remembered.options, subfolders: true } }),
    )
  })

  it('keeps Filter text typed just before closing', async () => {
    const tool = makeWith()
    await tool.open()
    tool.setFilterText('*.png')
    tool.dispose()
    expect(ipc.saveSyncLastSettings).toHaveBeenCalledWith(
      expect.objectContaining({ options: { ...remembered.options, filter: { include: ['*.png'], exclude: [] } } }),
    )
  })

  it('counts a loaded preset’s settings as the latest', async () => {
    ipc.getSyncPresets.mockResolvedValue([
      { id: 'p1', name: 'Docs', mode: 'mirrorRight', options: { by: 'dateAndSize', subfolders: true } },
    ])
    const tool = makeWith()
    await tool.open()
    await tool.loadPresets()
    await tool.loadPreset('p1')
    tool.dispose()
    expect(ipc.saveSyncLastSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: 'mirrorRight',
        options: expect.objectContaining({ by: 'dateAndSize', subfolders: true }) as unknown,
      }),
    )
  })

  it('opens with the defaults when the last settings can’t be read', async () => {
    ipc.getSyncLastSettings.mockRejectedValue(new Error('test'))
    const tool = makeWith({}, false)
    await tool.open()
    expect(ipc.syncOpen).toHaveBeenCalledWith(
      request.left,
      request.right,
      'compareOnly',
      expect.objectContaining({ by: 'dateAndSize', includeHidden: false }),
      null,
    )
  })

  it('points every open at the proposal the request carries, a preset’s re-open included', async () => {
    ipc.getSyncPresets.mockResolvedValue([
      {
        id: 'p1',
        name: 'Elsewhere',
        mode: 'mirrorRight',
        left: { volumeId: 'root', path: '/tmp/other_left' },
        options: { by: 'dateAndSize', subfolders: true },
      },
    ])
    const tool = makeWith({ initiator: 'agent', mode: 'mirrorRight', proposal: 'prop-1' })
    await tool.open()
    await tool.loadPresets()
    await tool.loadPreset('p1')
    expect(ipc.syncOpen.mock.calls.map((call: unknown[]) => call[4])).toEqual(['prop-1', 'prop-1'])
  })
})
