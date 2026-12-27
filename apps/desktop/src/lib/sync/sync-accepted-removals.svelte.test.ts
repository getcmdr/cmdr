/**
 * "Delete 12 items anyway" on the review step: offered only where the removal limit is all that stands
 * in the way, on for the one plan shown, off again after every change and every new review, sent with
 * Start by that plan's revision, and never in a preset or the last settings.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { GuardRefusal, SyncReview } from '#lib/tauri-commands/sync.js'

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

import { FILTER_DEBOUNCE_MS, createSyncState } from './sync-state.svelte'
import { parseSyncAsk } from './sync-ask'
import { REQUEST, REVIEW, primeIpc } from './sync-a11y-fixtures'
import type { SyncDialogRequest } from './sync-trigger.svelte'

const tooMany = (side: 'left' | 'right', removing: number): GuardRefusal => ({
  type: 'tooManyRemovals',
  side,
  removing,
  total: removing + 2,
  limitPercent: 50,
})
const EMPTY: GuardRefusal = { type: 'emptySideWouldMirror', side: 'left' }

/** A review of plan `planRevision`, refused for `refusals`. */
const reviewOf = (planRevision: number, refusals: GuardRefusal[] = [tooMany('right', 12)]): SyncReview => ({
  ...REVIEW,
  guards: { refusals, warnings: [] },
  planRevision,
})

/** The backend's plan, as its answers carry it: a change below makes it another. */
let plan = 1
let refusals: GuardRefusal[] = []

type Tool = ReturnType<typeof createSyncState>

function make(over: Partial<SyncDialogRequest> = {}): Tool {
  return createSyncState({
    request: { ...REQUEST, ...over },
    includeHiddenDefault: false,
    progressIntervalMs: () => 200,
  })
}

async function settle(): Promise<void> {
  for (let i = 0; i < 12; i++) await Promise.resolve()
}

/** The dialog on its review step with the switch on. */
async function accepted(over: Partial<SyncDialogRequest> = {}): Promise<Tool> {
  const tool = make(over)
  await tool.open()
  await tool.loadPresets()
  await tool.goToReview()
  tool.acceptRemovals(true)
  expect(tool.acceptance.accepted).toBe(true)
  return tool
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.useRealTimers()
  primeIpc(ipc)
  plan = 1
  refusals = [tooMany('right', 12)]
  const counts = {
    leftToRight: 0,
    equal: 2,
    differs: 0,
    rightToLeft: 12,
    duplicates: 2,
    singles: 12,
    contentPending: 0,
  }
  const ready = () =>
    Promise.resolve({
      ok: true,
      value: { generation: 1, totalRows: 5, counts, review: reviewOf(plan, refusals) },
    })
  ipc.syncWaitReady.mockImplementation(ready)
  ipc.syncSetOptions.mockImplementation(() => {
    plan++
    return ready()
  })
  ipc.syncCompareContents.mockImplementation(() => {
    plan++
    return ready()
  })
  ipc.syncSummary.mockImplementation(() => Promise.resolve({ ok: true, value: reviewOf(plan, refusals) }))
  ipc.syncSetFilters.mockImplementation(() => {
    plan++
    return Promise.resolve({ ok: true, value: { totalRows: 5, counts } })
  })
  const picked = () => {
    plan++
    return Promise.resolve({ ok: true, value: { changed: { from: 0, to: 1 }, totalRows: 5 } })
  }
  ipc.syncSetAction.mockImplementation(picked)
  ipc.syncResetAction.mockImplementation(picked)
  ipc.syncStart.mockResolvedValue({
    ok: true,
    value: { operationId: 'op-1', partOperationIds: [], changedSinceComparison: 0, heldBack: 0 },
  })
})

describe('what the switch offers', () => {
  it('is off on open and keeps the start blocked; on, it names the plan shown', async () => {
    const tool = make()
    await tool.open()
    await tool.goToReview()
    expect(tool.acceptance.removals).toBe(12)
    expect(tool.acceptance.accepted).toBe(false)
    expect(tool.acceptance.blocked).toBe(true)

    tool.acceptRemovals(true)
    expect(tool.acceptance.blocked).toBe(false)
    await tool.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('S', 200, false, 1)

    tool.acceptRemovals(false)
    expect(tool.acceptance.blocked).toBe(true)
    await tool.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('S', 200, false, null)
  })

  it('counts both sides in one switch', async () => {
    refusals = [tooMany('left', 12), tooMany('right', 20)]
    const tool = make()
    await tool.open()
    await tool.goToReview()
    expect(tool.acceptance.removals).toBe(32)
  })

  it('isn’t there beside another refusal, nor with nothing refused', async () => {
    refusals = [EMPTY, tooMany('right', 12)]
    const tool = make()
    await tool.open()
    await tool.goToReview()
    expect(tool.acceptance.removals).toBeNull()
    tool.acceptRemovals(true)
    expect(tool.acceptance.accepted).toBe(false)
    expect(tool.acceptance.blocked).toBe(true)

    refusals = []
    await tool.goToReview()
    expect(tool.acceptance.removals).toBeNull()
    expect(tool.acceptance.blocked).toBe(false)
  })
})

describe('the switch goes off again', () => {
  // Each checked before anything is awaited: a slow answer never leaves it on for the old plan.
  const changes: [string, (tool: Tool) => unknown][] = [
    ['a pick', (tool) => tool.act('skip')],
    [
      'the mode',
      (tool) => {
        tool.setMode('bothWays')
      },
    ],
    ['swapped sides', (tool) => tool.swapSides()],
    [
      'Compare by',
      (tool) => {
        tool.cycleCompareBy()
      },
    ],
    [
      'Subfolders',
      (tool) => {
        tool.setOptions({ subfolders: false })
      },
    ],
    [
      'Hidden files',
      (tool) => {
        tool.setOptions({ includeHidden: true })
      },
    ],
    [
      'the clock offset',
      (tool) => {
        tool.setOptions({ timeOffsetSecs: 3600 })
      },
    ],
    ['a show filter', (tool) => tool.toggleFilter('equal')],
    ['Refresh', (tool) => tool.refresh()],
    ['the content pass', (tool) => tool.compareContents()],
    ['a preset', (tool) => tool.loadPreset('p1')],
    ['a preset with other folders', (tool) => tool.loadPreset('p3')],
    [
      'the way back to the list',
      (tool) => {
        tool.backToGrid()
      },
    ],
    ['the review opened again', (tool) => tool.goToReview()],
  ]

  it.each(changes)('after %s, at once and once it lands', async (_, change) => {
    ipc.getSyncPresets.mockResolvedValue([
      { id: 'p1', name: 'Photos', mode: 'mirrorRight' },
      { id: 'p3', name: 'Elsewhere', mode: 'mirrorRight', left: { volumeId: 'root', path: '/tmp/other_left' } },
    ])
    const tool = await accepted()
    const landing = change(tool)
    expect(tool.acceptance.accepted).toBe(false)
    await landing
    await settle()
    expect(tool.acceptance.accepted).toBe(false)
    expect(tool.acceptance.blocked).toBe(true)
  })

  it('at the filter’s keystroke, not once the field rests', async () => {
    vi.useFakeTimers()
    const tool = await accepted()
    tool.setFilterText('*.jpg')
    expect(tool.acceptance.accepted).toBe(false)
    // Switched on again before the field rests, for the plan still on screen: off when it's sent.
    tool.acceptRemovals(true)
    vi.advanceTimersByTime(FILTER_DEBOUNCE_MS)
    expect(ipc.syncSetOptions).toHaveBeenCalled()
    expect(tool.acceptance.accepted).toBe(false)
    await settle()
    expect(tool.acceptance.accepted).toBe(false)
  })

  it('when Start answers that the review changed, whose count has to be accepted anew', async () => {
    const tool = await accepted()
    ipc.syncStart.mockResolvedValue({
      ok: false,
      error: { type: 'reviewChanged', review: reviewOf(9, [tooMany('right', 13)]) },
    })
    expect(await tool.start()).toBeNull()
    expect(tool.acceptance.removals).toBe(13)
    expect(tool.acceptance.accepted).toBe(false)
    expect(tool.acceptance.blocked).toBe(true)
  })

  it('when Start answers with the guards’ refusal', async () => {
    const tool = await accepted()
    ipc.syncStart.mockResolvedValue({ ok: false, error: { type: 'guardRefused', refusals: [tooMany('right', 12)] } })
    expect(await tool.start()).toBeNull()
    expect(tool.acceptance.accepted).toBe(false)
  })

  it('a show filter on the review step leaves the plan’s new revision to accept', async () => {
    const tool = await accepted()
    await tool.toggleFilter('equal')
    tool.acceptRemovals(true)
    await tool.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('S', 200, false, plan)
  })
})

describe('the review', () => {
  // Regression: a filter typed right before the review waited out its rest, so the review (and a quick
  // Start) was of the plan without it, deletes of files the filter leaves out included.
  it('is of the plan with the filter typed a moment ago', async () => {
    vi.useFakeTimers()
    const tool = make()
    await tool.open()
    tool.setFilterText('*.jpg')
    await tool.goToReview()
    expect(ipc.syncSetOptions).toHaveBeenCalledOnce()
    expect(ipc.syncSetOptions.mock.lastCall?.[2]).toMatchObject({ filter: { include: ['*.jpg'], exclude: [] } })
    expect(tool.step).toBe('review')
    expect(tool.review?.planRevision).toBe(plan)

    tool.acceptRemovals(true)
    vi.advanceTimersByTime(FILTER_DEBOUNCE_MS)
    expect(ipc.syncSetOptions).toHaveBeenCalledOnce()
    expect(tool.acceptance.accepted).toBe(true)
  })

  it('doesn’t open when that filter can’t be compared', async () => {
    vi.useFakeTimers()
    const tool = make()
    await tool.open()
    tool.setFilterText('*.jpg')
    ipc.syncSetOptions.mockResolvedValue({ ok: false, error: { type: 'sessionNotFound' } })
    await tool.goToReview()
    expect(tool.step).toBe('grid')
    expect(tool.notice).not.toBeNull()
  })
})

describe('a re-compare that didn’t land', () => {
  it.each(['cancelled', 'internal'] as const)('(%s) is made again before the review', async (type) => {
    const tool = make()
    await tool.open()
    ipc.syncSetOptions.mockResolvedValueOnce({ ok: false, error: { type, detail: '' } })
    tool.setOptions({ subfolders: false })
    await settle()
    await tool.goToReview()
    expect(ipc.syncSetOptions).toHaveBeenCalledTimes(2)
    expect(ipc.syncSetOptions.mock.lastCall?.[2]).toMatchObject({ subfolders: false })
    expect(tool.step).toBe('review')
  })

  // Regression: a change made while the folders were still being opened left the dialog opening for good.
  it('a change while the folders open compares with it', async () => {
    let answer: (value: unknown) => void = () => {}
    ipc.syncOpen.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)))
    const tool = make()
    const opening = tool.open()
    await settle()
    tool.setMode('updateRight')
    answer({ ok: true, value: { sessionId: 'first' } })
    await opening
    await settle()
    expect(tool.phase).toBe('ready')
    expect(ipc.syncOpen.mock.lastCall?.[2]).toBe('updateRight')
    expect(ipc.syncClose).toHaveBeenCalledWith('first')
  })
})

describe('what the switch never reaches', () => {
  it('a preset saved while it’s on, and the last settings', async () => {
    const tool = await accepted()
    ipc.saveSyncPreset.mockImplementation((preset: unknown) => Promise.resolve({ ok: true, value: [preset] }))
    await tool.savePreset('Everything')
    const [saved] = ipc.saveSyncPreset.mock.lastCall as [Record<string, unknown>]
    expect(Object.keys(saved).sort()).toEqual(['id', 'left', 'mode', 'name', 'options', 'right'])
    expect(Object.keys(saved.options as object).sort()).toEqual(Object.keys(tool.options).sort())
    expect(JSON.stringify(saved)).not.toMatch(/accept|removal|revision/i)

    // Loaded again, it opens with the switch off.
    tool.acceptRemovals(true)
    await tool.loadPreset(saved.id as string)
    expect(tool.acceptance.accepted).toBe(false)

    tool.dispose()
    const [last] = ipc.saveSyncLastSettings.mock.lastCall as [Record<string, unknown>]
    expect(Object.keys(last).sort()).toEqual(['filters', 'mode', 'options'])
  })

  it('an agent’s proposal: it opens off and refused, whatever its payload claims', async () => {
    const asked = parseSyncAsk({
      left: REQUEST.left,
      right: REQUEST.right,
      mode: 'mirrorRight',
      proposal: 'prop-1',
      options: { by: 'sizeOnly', acceptRemovals: true, acceptedRemovalsPlan: 1 },
      acceptRemovals: true,
      acceptedRemovalsPlan: 1,
      removalsAccepted: true,
    })
    expect(JSON.stringify(asked)).not.toMatch(/accept/i)
    const tool = make({ ...asked, proposal: asked.proposal ?? null, initiator: 'agent', guard: true })
    await tool.open()
    await tool.goToReview()
    expect(tool.acceptance.removals).toBe(12)
    expect(tool.acceptance.accepted).toBe(false)
    expect(tool.acceptance.blocked).toBe(true)
    await tool.start()
    expect(ipc.syncStart).toHaveBeenLastCalledWith('S', 200, false, null)
  })
})
