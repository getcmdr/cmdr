/**
 * Tests for the Synchronize folders Tauri command wrappers: each session call forwards its
 * arguments and turns the typed result into `{ ok, value }` / `{ ok, error }`, the presets and
 * last settings are plain pass-throughs, and the progress events hand the payload to the handler.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: {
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
    getSyncPresets: vi.fn(),
    saveSyncPreset: vi.fn(),
    deleteSyncPreset: vi.fn(),
    renameSyncPreset: vi.fn(),
    moveSyncPreset: vi.fn(),
    getSyncLastSettings: vi.fn(),
    saveSyncLastSettings: vi.fn(),
  },
  events: {
    syncWalkProgress: { listen: vi.fn() },
    syncContentProgress: { listen: vi.fn() },
  },
}))

import {
  commands,
  events,
  type CompareOptions,
  type SyncLocation,
  type SyncPreset,
  type SyncShowFilters,
} from '#lib/ipc/bindings.js'
import {
  deleteSyncPreset,
  getSyncLastSettings,
  getSyncPresets,
  moveSyncPreset,
  onSyncContentProgress,
  onSyncWalkProgress,
  renameSyncPreset,
  saveSyncLastSettings,
  saveSyncPreset,
  syncCancel,
  syncClose,
  syncCompareContents,
  syncGetRows,
  syncOpen,
  syncResetAction,
  syncSetAction,
  syncSetExpanded,
  syncSetFilters,
  syncSetOptions,
  syncStart,
  syncSummary,
  syncWaitReady,
} from './sync'

const left: SyncLocation = { volumeId: 'root', path: '/tmp/test_left' }
const right: SyncLocation = { volumeId: 'root', path: '/tmp/test_right' }
const options = { by: 'sizeAndTime' } as unknown as CompareOptions
const filters = { leftToRight: true } as unknown as SyncShowFilters
const presets: SyncPreset[] = [{ id: 'p1', name: 'Test preset', mode: 'mirrorRight' }]

type Mocked = { mockResolvedValueOnce: (value: unknown) => unknown }
const mocked = (fn: unknown): Mocked => fn as Mocked

/** Every session call: the wrapper, the command it reaches, and the arguments it forwards. */
const resultCalls: [string, (...args: never[]) => Promise<unknown>, unknown, unknown[]][] = [
  ['syncOpen', syncOpen, commands.syncOpen, [left, right, 'mirrorRight', options, 'P']],
  ['syncWaitReady', syncWaitReady, commands.syncWaitReady, ['S']],
  ['syncCancel', syncCancel, commands.syncCancel, ['S']],
  ['syncGetRows', syncGetRows, commands.syncGetRows, ['S', 10, 50]],
  ['syncSetExpanded', syncSetExpanded, commands.syncSetExpanded, ['S', 2, 7, true]],
  ['syncSetFilters', syncSetFilters, commands.syncSetFilters, ['S', filters]],
  ['syncSetAction', syncSetAction, commands.syncSetAction, ['S', 2, 7, 'skip']],
  ['syncResetAction', syncResetAction, commands.syncResetAction, ['S', 2, 7]],
  ['syncSetOptions', syncSetOptions, commands.syncSetOptions, ['S', 'bothWays', options]],
  ['syncCompareContents', syncCompareContents, commands.syncCompareContents, ['S']],
  ['syncSummary', syncSummary, commands.syncSummary, ['S']],
  ['syncStart', syncStart, commands.syncStart, ['S', 200, true, 7]],
  ['saveSyncPreset', saveSyncPreset, commands.saveSyncPreset, [presets[0]]],
]

/** Every infallible call: the wrapper, the command it reaches, its arguments, and its answer. */
const forwardCalls: [string, (...args: never[]) => Promise<unknown>, unknown, unknown[], unknown][] = [
  ['syncClose', syncClose, commands.syncClose, ['S'], true],
  ['getSyncPresets', getSyncPresets, commands.getSyncPresets, [], presets],
  ['deleteSyncPreset', deleteSyncPreset, commands.deleteSyncPreset, ['p1'], []],
  ['renameSyncPreset', renameSyncPreset, commands.renameSyncPreset, ['p1', 'Renamed'], presets],
  ['moveSyncPreset', moveSyncPreset, commands.moveSyncPreset, ['p1', 'down'], presets],
  ['getSyncLastSettings', getSyncLastSettings, commands.getSyncLastSettings, [], null],
  [
    'saveSyncLastSettings',
    saveSyncLastSettings,
    commands.saveSyncLastSettings,
    [{ mode: 'compareOnly', options }],
    undefined,
  ],
]

describe('sync wrappers', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it.each(resultCalls)('%s forwards its arguments and answers the value', async (_name, wrapper, command, args) => {
    mocked(command).mockResolvedValueOnce({ status: 'ok', data: { answer: 'value' } })
    expect(await wrapper(...(args as never[]))).toEqual({ ok: true, value: { answer: 'value' } })
    expect(command).toHaveBeenCalledWith(...args)
  })

  it.each(resultCalls)('%s answers the typed error as is', async (_name, wrapper, command, args) => {
    mocked(command).mockResolvedValueOnce({ status: 'error', error: { type: 'busy' } })
    expect(await wrapper(...(args as never[]))).toEqual({ ok: false, error: { type: 'busy' } })
  })

  it('a preset save past the cap answers its refusal', async () => {
    vi.mocked(commands.saveSyncPreset).mockResolvedValueOnce({ status: 'error', error: { type: 'listFull', max: 50 } })
    expect(await saveSyncPreset(presets[0])).toEqual({ ok: false, error: { type: 'listFull', max: 50 } })
  })

  it.each(forwardCalls)(
    '%s forwards its arguments and answers as is',
    async (_name, wrapper, command, args, answer) => {
      mocked(command).mockResolvedValueOnce(answer)
      expect(await wrapper(...(args as never[]))).toEqual(answer)
      expect(command).toHaveBeenCalledWith(...args)
    },
  )

  it('walk progress hands the payload to the handler and gives back the unlisten', async () => {
    const unlisten = vi.fn()
    vi.mocked(events.syncWalkProgress.listen).mockImplementation((cb: unknown) => {
      ;(cb as (event: { payload: unknown }) => void)({
        payload: { sessionId: 'S', side: 'left', folders: 1, files: 2, bytes: 3, unreadable: 0 },
      })
      return Promise.resolve(unlisten)
    })
    const handler = vi.fn()
    const stop = await onSyncWalkProgress(handler)
    expect(handler).toHaveBeenCalledWith({
      sessionId: 'S',
      side: 'left',
      folders: 1,
      files: 2,
      bytes: 3,
      unreadable: 0,
    })
    stop()
    expect(unlisten).toHaveBeenCalledOnce()
  })

  it('content progress hands the payload to the handler and gives back the unlisten', async () => {
    const unlisten = vi.fn()
    vi.mocked(events.syncContentProgress.listen).mockImplementation((cb: unknown) => {
      ;(cb as (event: { payload: unknown }) => void)({
        payload: { sessionId: 'S', settled: 4, total: 9, bytes: 100, done: false },
      })
      return Promise.resolve(unlisten)
    })
    const handler = vi.fn()
    const stop = await onSyncContentProgress(handler)
    expect(handler).toHaveBeenCalledWith({ sessionId: 'S', settled: 4, total: 9, bytes: 100, done: false })
    stop()
    expect(unlisten).toHaveBeenCalledOnce()
  })
})
